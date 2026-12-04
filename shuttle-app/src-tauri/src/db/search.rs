use super::*;

const LIMIT: usize = 50;

struct NameQuery {
    normalized: String,
    chars: Vec<char>,
}

impl NameQuery {
    fn new(query: &str) -> Self {
        let normalized = normalize_name(query);
        let chars = normalized.chars().collect();
        Self { normalized, chars }
    }

    fn rank(&self, name: &str) -> Option<u8> {
        let query = &self.normalized;
        if query.is_empty() {
            return None;
        }
        let name = normalize_name(name);
        if name == *query {
            return Some(0);
        }
        if name.starts_with(query) {
            return Some(1);
        }
        if name
            .match_indices(query)
            .any(|(i, _)| name[..i].ends_with(' '))
        {
            return Some(2);
        }
        if self.chars.len() >= 3 && name.contains(query) {
            return Some(3);
        }
        // Only compare whole words (or the whole name) for typo matches. Short queries
        // would otherwise match large parts of the address book with a single edit.
        if self.chars.len() >= 4
            && (one_edit(&self.chars, &name)
                || (!query.contains(' ')
                    && name
                        .split_whitespace()
                        .any(|word| one_edit(&self.chars, word))))
        {
            return Some(4);
        }
        None
    }
}

fn normalize_name(value: &str) -> String {
    value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn one_edit(query: &[char], candidate: &str) -> bool {
    let candidate: Vec<_> = candidate.chars().take(query.len() + 2).collect();
    if query.len().abs_diff(candidate.len()) > 1 {
        return false;
    }
    let shared = query
        .iter()
        .zip(&candidate)
        .take_while(|(a, b)| a == b)
        .count();
    let a = &query[shared..];
    let b = &candidate[shared..];
    match (a, b) {
        ([a0, a1, tail_a @ ..], [b0, b1, tail_b @ ..])
            if a0 == b1 && a1 == b0 && tail_a == tail_b =>
        {
            true
        }
        (_, [_, rest @ ..]) if a == rest => true,
        ([_, rest @ ..], _) if rest == b => true,
        ([_, rest_a @ ..], [_, rest_b @ ..]) => rest_a == rest_b,
        _ => false,
    }
}

impl Database {
    pub fn search_messages(
        &self,
        query: &str,
        scope: SearchScope,
        account_id: Option<&str>,
        conversation_id: Option<&str>,
    ) -> Result<SearchResults, DbError> {
        let query = query.trim();
        if query.is_empty() {
            return Ok(SearchResults::default());
        }
        let mut names = Vec::new();
        let name_query = NameQuery::new(query);
        let text_query = query.to_lowercase();
        let mut search = |inbox: &Conn, cid: Option<&str>| {
            let conn = inbox.conn.lock();
            if cid.is_none() {
                names.extend(search_names(&conn, &name_query)?);
            }
            search_content(&conn, &text_query, cid)
        };
        let mut messages = match scope {
            SearchScope::Global => self.for_each_inbox(|_, inbox| search(inbox, None))?,
            SearchScope::Account => {
                // “This network” can also be selected before an account is chosen.
                let Some(aid) = account_id else {
                    return Ok(SearchResults::default());
                };
                search(self.inbox(aid)?.as_ref(), None)?
            }
            SearchScope::Conversation => {
                let cid = conversation_id
                    .ok_or_else(|| DbError::InvalidInput("conversation_id required".into()))?;
                let aid = self.conversation_account(cid)?;
                search(self.inbox(&aid)?.as_ref(), Some(cid))?
            }
        };
        names.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
        messages.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| b.1.message.timestamp.cmp(&a.1.message.timestamp))
                .then_with(|| b.1.message.id.cmp(&a.1.message.id))
        });
        Ok(SearchResults {
            names: names
                .into_iter()
                .take(LIMIT)
                .map(|(_, _, hit)| hit)
                .collect(),
            messages: messages
                .into_iter()
                .take(LIMIT)
                .map(|(_, hit)| hit)
                .collect(),
        })
    }
}

fn search_names(
    conn: &Connection,
    query: &NameQuery,
) -> Result<Vec<(u8, String, SearchNameHit)>, DbError> {
    // Score only the name columns, then load complete rows for the best candidates.
    let mut stmt = conn.prepare(
        "SELECT c.id, c.title, COALESCE(linked.display_name, k.display_name), 0
         FROM conversations c
         LEFT JOIN contacts linked ON linked.id = c.contact_id
         LEFT JOIN contacts k ON k.account_id = c.account_id AND k.remote_id = c.remote_id
                               AND c.conversation_type = 'direct'
         WHERE c.remote_id NOT LIKE 'status@%'
         UNION ALL
         SELECT k.id, k.display_name, NULL, 1 FROM contacts k
         WHERE k.remote_id NOT LIKE 'status@%' AND json_extract(k.metadata, '$.saved') IS NOT 0
           AND NOT EXISTS (
             SELECT 1 FROM conversations c WHERE c.account_id = k.account_id
                  AND c.remote_id = k.remote_id AND c.conversation_type = 'direct'
           )
           AND k.id NOT IN (SELECT contact_id FROM conversations WHERE contact_id IS NOT NULL)",
    )?;
    let mut rows = stmt.query([])?;
    let mut ranked = Vec::new();
    while let Some(row) = rows.next()? {
        let title: String = row.get(1)?;
        let linked: Option<String> = row.get(2)?;
        let rank = query
            .rank(&title)
            .into_iter()
            .chain(linked.as_deref().and_then(|name| query.rank(name)))
            .min();
        if let Some(rank) = rank {
            ranked.push((
                rank,
                title.to_lowercase(),
                row.get::<_, String>(0)?,
                row.get::<_, bool>(3)?,
            ));
        }
    }
    ranked.sort_unstable();
    ranked.into_iter().take(LIMIT).map(|(rank, title, id, contact)| {
        let hit = if contact {
            SearchNameHit::Contact(conn.query_row(
                "SELECT id, account_id, remote_id, display_name, avatar_url, metadata FROM contacts WHERE id = ?1",
                [&id],
                map_contact_row,
            )?)
        } else {
            SearchNameHit::Conversation(get_conversation_locked(conn, &id)?)
        };
        Ok((rank, title, hit))
    }).collect()
}

fn search_content(
    conn: &Connection,
    query: &str,
    cid: Option<&str>,
) -> Result<Vec<(i64, SearchMessageHit)>, DbError> {
    let scope = if cid.is_some() {
        "AND m.conversation_id = ?3"
    } else {
        ""
    };
    let sql = format!(
        "WITH content AS (
             SELECT m.*, json_extract(m.metadata, '$.filename') AS filename
             FROM messages m JOIN conversations c ON c.id = m.conversation_id
             WHERE c.remote_id NOT LIKE 'status@%' {scope}
         ), ranked AS (
             SELECT *, CASE
                 WHEN instr(lower(body), ?1) > 0
                      AND (filename IS NULL OR trim(ltrim(body, '📎 ')) != filename)
                      THEN CASE WHEN lower(body) = ?1 THEN 0 WHEN instr(lower(body), ?1) = 1 THEN 1 ELSE 2 END
                 WHEN instr(lower(filename), ?1) > 0 THEN 3
             END AS rank
             FROM content
         )
         SELECT id, conversation_id, remote_id, sender_id, sender_name, direction, body, timestamp,
                status, metadata, starred, pinned, rank, CASE WHEN rank = 3 THEN filename END
         FROM ranked WHERE rank IS NOT NULL
         ORDER BY rank, unixepoch(timestamp, 'subsec') DESC, id DESC LIMIT ?2"
    );
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = match cid {
        Some(cid) => stmt.query(params![query, LIMIT as i64, cid])?,
        None => stmt.query(params![query, LIMIT as i64])?,
    };
    let mut conversations = HashMap::new();
    let mut hits = Vec::new();
    while let Some(row) = rows.next()? {
        let message = map_message_row(row)?;
        let conversation = match conversations.entry(message.conversation_id.clone()) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(get_conversation_locked(conn, &message.conversation_id)?)
            }
        };
        hits.push((
            row.get(12)?,
            SearchMessageHit {
                message,
                conversation: conversation.clone(),
                matched_filename: row.get(13)?,
            },
        ));
    }
    Ok(hits)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranks_name_matches_and_rejects_unrelated_names() {
        let query = NameQuery::new("  SARAH ");
        assert_eq!(query.rank("Sarah"), Some(0));
        assert_eq!(query.rank("Sarah Chen"), Some(1));
        assert_eq!(query.rank("Dr Sarah Chen"), Some(2));
        for typo in ["Sraah", "Srah", "Saraah", "Saruh"] {
            assert_eq!(query.rank(typo), Some(4));
        }
        assert_eq!(query.rank("Samantha"), None);
        assert_eq!(NameQuery::new("Jo").rank("Mo"), None);
    }
}
