use super::*;

const LIMIT: usize = 50;
/// Message hits one inbox search shows, and how many of them may be near-miss spellings.
const HITS: usize = 100;
const TYPO_HITS: usize = 20;
/// Messages read before the inbox is released and the next results are handed over.
const PAGE: usize = 1000;
/// Near-miss spellings are only looked for in the start of a long message, such as a mail.
const TYPO_CHARS: usize = 4000;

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

/// What a message must contain: every word of the query, in any order.
struct TextQuery {
    phrase: String,
    words: Vec<(String, Vec<char>)>,
}

enum TextMatch {
    Exact,
    Typo,
}

impl TextQuery {
    fn new(query: &str) -> Self {
        let phrase = query.trim().to_lowercase();
        let words = phrase
            .split_whitespace()
            .map(|word| (word.to_string(), word.chars().collect()))
            .collect();
        Self { phrase, words }
    }

    fn matches(&self, text: &str) -> Option<TextMatch> {
        if text.is_empty() {
            return None;
        }
        let text = text.to_lowercase();
        if text.contains(&self.phrase) {
            return Some(TextMatch::Exact);
        }
        let mut found = TextMatch::Exact;
        for (word, chars) in &self.words {
            if text.contains(word.as_str()) {
                continue;
            }
            // Same rule as names: a short word is one edit away from far too much.
            if chars.len() < 4 || !has_near_word(&text, chars) {
                return None;
            }
            found = TextMatch::Typo;
        }
        Some(found)
    }
}

fn has_near_word(text: &str, word: &[char]) -> bool {
    let end = text.char_indices().nth(TYPO_CHARS).map_or(text.len(), |(i, _)| i);
    text[..end]
        .split(|c: char| !c.is_alphanumeric())
        // A character is at most four bytes, so other lengths cannot be one edit away.
        .filter(|w| w.len() + 1 >= word.len() && w.len() <= (word.len() + 1) * 4)
        .any(|w| one_edit(word, w))
}

/// Time and id of a message: where a page of results starts.
type Position = (f64, String);

/// How far one inbox has been read, newest first.
struct Reader {
    inbox: Arc<Conn>,
    /// The last message read. `None` before the first page.
    at: Option<Position>,
}

impl Database {
    /// Search inside one chat, best match first.
    pub fn search_chat(&self, query: &str, cid: &str) -> Result<Vec<SearchMessageHit>, DbError> {
        let query = query.trim().to_lowercase();
        if query.is_empty() {
            return Ok(Vec::new());
        }
        let inbox = self.inbox(&self.conversation_account(cid)?)?;
        let conn = inbox.conn.lock();
        search_content(&conn, &query, cid)
    }

    /// Search several inboxes (all when `accounts` is `None`) and hand results over as they are
    /// found: names first, then messages, newest first across the inboxes. `emit` returns false
    /// once nobody wants the rest. An inbox is locked for one page at a time, so a long search
    /// does not hold up the chats.
    pub fn search_inboxes(
        &self,
        query: &str,
        accounts: Option<&[String]>,
        emit: &mut dyn FnMut(SearchResults) -> bool,
    ) -> Result<(), DbError> {
        if query.trim().is_empty() {
            return Ok(());
        }
        let mut readers = Vec::new();
        for account in self.list_accounts()? {
            if accounts.is_none_or(|ids| ids.contains(&account.id)) {
                readers.push(Reader {
                    inbox: self.inbox(&account.id)?,
                    at: None,
                });
            }
        }

        let name_query = NameQuery::new(query);
        let mut names = Vec::new();
        for reader in &readers {
            names.extend(search_names(&reader.inbox.conn.lock(), &name_query)?);
        }
        names.sort_by(|a, b| a.0.cmp(&b.0));
        let names = names.into_iter().take(LIMIT).map(|(_, hit)| hit).collect();
        if !emit(SearchResults { names, messages: Vec::new() }) {
            return Ok(());
        }

        let text_query = TextQuery::new(query);
        let mut exact: Vec<f64> = Vec::new();
        let mut typos = 0;
        // Always read on in the inbox that has the newest unread message.
        while let Some(next) = (0..readers.len()).max_by(|a, b| {
            let at = |i: usize| readers[i].at.as_ref().map_or(f64::INFINITY, |(t, _)| *t);
            at(*a).total_cmp(&at(*b)).then(b.cmp(a))
        }) {
            let reader = &mut readers[next];
            if let Some((at, _)) = &reader.at {
                // Everything still unread is older than what is already shown.
                if exact.iter().filter(|t| *t >= at).count() >= HITS {
                    return Ok(());
                }
            }
            let (mut messages, at) = search_page(&reader.inbox.conn.lock(), &text_query, reader.at.as_ref())?;
            let mut kept = 0;
            messages.retain(|hit| {
                if !hit.typo {
                    exact.push(hit.message.timestamp.timestamp_millis() as f64 / 1000.0);
                    kept += 1;
                    return kept <= HITS;
                }
                typos += 1;
                typos <= TYPO_HITS
            });
            match at {
                Some(at) => reader.at = Some(at),
                None => {
                    readers.swap_remove(next);
                }
            }
            if !emit(SearchResults { names: Vec::new(), messages }) {
                return Ok(());
            }
        }
        Ok(())
    }
}

/// One page of messages older than `after`, and where to go on (`None` at the end).
fn search_page(
    conn: &Connection,
    query: &TextQuery,
    after: Option<&Position>,
) -> Result<(Vec<SearchMessageHit>, Option<Position>), DbError> {
    let from = if after.is_some() {
        "AND (unixepoch(m.timestamp, 'subsec'), m.id) < (?2, ?3)"
    } else {
        ""
    };
    // The bound on the time is what lets SQLite walk `idx_messages_epoch` instead of sorting.
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT m.id, unixepoch(m.timestamp, 'subsec'), m.body,
                CASE WHEN instr(m.metadata, '\"filename\"') AND json_valid(m.metadata)
                     THEN json_extract(m.metadata, '$.filename') END,
                m.conversation_id
         FROM messages m
         WHERE unixepoch(m.timestamp, 'subsec') IS NOT NULL {from}
         ORDER BY unixepoch(m.timestamp, 'subsec') DESC, m.id DESC LIMIT ?1"
    ))?;
    let mut rows = match after {
        Some((at, id)) => stmt.query(params![PAGE as i64, at, id])?,
        None => stmt.query(params![PAGE as i64])?,
    };
    let mut read = 0;
    let mut last = None;
    let mut found = Vec::new();
    while let Some(row) = rows.next()? {
        read += 1;
        let id: String = row.get(0)?;
        let body = row.get_ref(2)?.as_str().unwrap_or_default();
        let filename: Option<String> = row.get(3)?;
        // A file's stored text is often just its name; that is a match on the file.
        let text = match filename.as_deref() {
            Some(name) if body.trim_start_matches(['📎', ' ']).trim() == name => None,
            _ => query.matches(body),
        };
        let hit = match (text, filename) {
            (Some(TextMatch::Exact), _) => Some((None, false)),
            (text, Some(name)) => match (query.matches(&name), text) {
                (Some(TextMatch::Exact), _) => Some((Some(name), false)),
                (_, Some(_)) => Some((None, true)),
                (Some(TextMatch::Typo), None) => Some((Some(name), true)),
                (None, None) => None,
            },
            (Some(TextMatch::Typo), None) => Some((None, true)),
            (None, None) => None,
        };
        if let Some((matched_filename, typo)) = hit {
            found.push((id.clone(), row.get::<_, String>(4)?, matched_filename, typo));
        }
        last = Some((row.get(1)?, id));
    }
    let mut conversations: HashMap<String, Conversation> = HashMap::new();
    let mut hits = Vec::new();
    for (id, cid, matched_filename, typo) in found {
        if !conversations.contains_key(&cid) {
            conversations.insert(cid.clone(), get_conversation_locked(conn, &cid)?);
        }
        let conversation = conversations[&cid].clone();
        if conversation.remote_id.to_lowercase().starts_with("status@") {
            continue;
        }
        hits.push(SearchMessageHit {
            message: conn
                .prepare_cached(
                    "SELECT id, conversation_id, remote_id, sender_id, sender_name, direction, body,
                            timestamp, status, metadata, starred, pinned FROM messages WHERE id = ?1",
                )?
                .query_row([&id], map_message_row)?,
            conversation,
            matched_filename,
            typo,
        });
    }
    Ok((hits, last.filter(|_| read == PAGE)))
}

/// Best match first, then the chat used most recently, then by name.
type NameOrder = (u8, std::cmp::Reverse<Option<String>>, String);

fn search_names(
    conn: &Connection,
    query: &NameQuery,
) -> Result<Vec<(NameOrder, SearchNameHit)>, DbError> {
    // Score only the name columns, then load complete rows for the best candidates.
    let mut stmt = conn.prepare(
        "SELECT c.id, c.title, COALESCE(linked.display_name, k.display_name), 0,
                c.last_message_at, c.nickname
         FROM conversations c
         LEFT JOIN contacts linked ON linked.id = c.contact_id
         LEFT JOIN contacts k ON k.account_id = c.account_id AND k.remote_id = c.remote_id
                               AND c.conversation_type = 'direct'
         WHERE c.remote_id NOT LIKE 'status@%'
         UNION ALL
         SELECT k.id, k.display_name, NULL, 1, NULL, NULL FROM contacts k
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
        let nickname: Option<String> = row.get(5)?;
        let rank = query
            .rank(&title)
            .into_iter()
            .chain(linked.as_deref().and_then(|name| query.rank(name)))
            .chain(nickname.as_deref().and_then(|name| query.rank(name)))
            .min();
        if let Some(rank) = rank {
            ranked.push((
                (rank, std::cmp::Reverse(row.get(4)?), title.to_lowercase()),
                row.get::<_, String>(0)?,
                row.get::<_, bool>(3)?,
            ));
        }
    }
    ranked.sort_unstable();
    ranked.into_iter().take(LIMIT).map(|(order, id, contact)| {
        let hit = if contact {
            SearchNameHit::Contact(conn.query_row(
                "SELECT id, account_id, remote_id, display_name, avatar_url, metadata FROM contacts WHERE id = ?1",
                [&id],
                map_contact_row,
            )?)
        } else {
            SearchNameHit::Conversation(get_conversation_locked(conn, &id)?)
        };
        Ok((order, hit))
    }).collect()
}

fn search_content(
    conn: &Connection,
    query: &str,
    cid: &str,
) -> Result<Vec<SearchMessageHit>, DbError> {
    let mut stmt = conn.prepare(
        "WITH content AS (
             SELECT m.*, json_extract(m.metadata, '$.filename') AS filename
             FROM messages m WHERE m.conversation_id = ?3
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
         ORDER BY rank, unixepoch(timestamp, 'subsec') DESC, id DESC LIMIT ?2",
    )?;
    let mut rows = stmt.query(params![query, LIMIT as i64, cid])?;
    let conversation = get_conversation_locked(conn, cid)?;
    let mut hits = Vec::new();
    while let Some(row) = rows.next()? {
        hits.push(SearchMessageHit {
            message: map_message_row(row)?,
            conversation: conversation.clone(),
            matched_filename: row.get(13)?,
            typo: false,
        });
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

    #[test]
    fn text_matches_every_word_in_any_order_and_allows_one_slip_in_long_words() {
        let kind = |query: &str, text: &str| {
            TextQuery::new(query).matches(text).map(|m| matches!(m, TextMatch::Typo))
        };
        assert_eq!(kind("rent riyadh", "Riyadh flat for RENT"), Some(false));
        assert_eq!(kind("rent jeddah", "Riyadh flat for rent"), None);
        assert_eq!(kind("aparment", "New apartment, 2BK"), Some(true));
        assert_eq!(kind("flt", "New flat"), None);
        assert_eq!(kind("ÉCOLE", "l'école"), Some(false));
        assert_eq!(kind("%", "Riyadh"), None);
    }
}
