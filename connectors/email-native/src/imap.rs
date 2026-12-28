use crate::provider::{
    count_folders, folder_id, folder_record, push_folder_once, MailActionOutcome, Pulse,
};
use crate::mime::{self, Node};
use crate::{active, Entry, Mailbox};
use anyhow::{bail, ensure, Context, Result};
use io_imap::{
    client::{ImapClient, ImapClientStd},
    send::ImapOutput,
    types::{
        body::{BodyStructure, SpecificFields},
        command::FetchModifier,
        core::{IString, NString},
        fetch::{Part, Section},
        status::{StatusDataItem, StatusDataItemName},
    },
    rfc3501::{
        append::ImapMessageAppendOptions, copy::ImapMessageCopyOptions,
        select::{ImapMailboxSelectData, ImapMailboxSelectOptions},
        fetch::ImapMessageFetchOptions, search::ImapMessageSearchOptions,
        store::ImapMessageStoreOptions,
    },
    types::{
        fetch::{
            MacroOrMessageDataItemNames as Fields, MessageDataItem as Item,
            MessageDataItemName as Field,
        },
        flag::{Flag, FlagFetch, FlagNameAttribute, StoreType},
        mailbox::Mailbox as ImapMailbox,
        response::Capability,
        search::SearchKey,
        sequence::SequenceSet,
    },
};
use mail_parser::MessageParser;
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    num::{NonZeroU32, NonZeroU64},
    ops::{Deref, DerefMut},
};

/// An IMAP session and the capabilities the server announced after login.
pub struct Imap {
    pub client: ImapClientStd,
    pub caps: Vec<Capability<'static>>,
    /// The folder the connection has open.
    pub selected: Option<ImapMailbox<'static>>,
}

impl Imap {
    #[cfg(test)]
    pub fn new(client: ImapClientStd) -> Self {
        Self {
            client,
            caps: Vec::new(),
            selected: None,
        }
    }
    pub fn has(&self, capability: Capability<'static>) -> bool {
        self.caps.contains(&capability)
    }
}

impl Deref for Imap {
    type Target = ImapClientStd;
    fn deref(&self) -> &Self::Target {
        &self.client
    }
}
impl DerefMut for Imap {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.client
    }
}

struct Def {
    path: String,
    name: String,
    role: String,
    selectable: bool,
    parent: Option<String>,
}

fn special_use_role(attrs: &[FlagNameAttribute<'_>]) -> Option<&'static str> {
    attrs.iter().find_map(|attr| {
        let raw = format!("{attr}").to_lowercase();
        Some(match raw.trim_start_matches('\\').trim() {
            "sent" => "sent",
            "drafts" => "drafts",
            "trash" => "trash",
            "junk" => "spam",
            "archive" => "archive",
            "all" => "all",
            "flagged" => "starred",
            "important" => "important",
            _ => return None,
        })
    })
}

/// Common folder names, for servers that do not mark a role with SPECIAL-USE.
fn localized_role(name: &str) -> Option<&'static str> {
    const TABLE: &[(&str, &[&str])] = &[
        ("sent", &["sent", "sent items", "sent mail", "sent messages", "gesendet", "gesendete elemente", "gesendete objekte", "envoyés", "éléments envoyés", "messages envoyés", "enviados", "elementos enviados", "itens enviados", "inviati", "posta inviata", "elementi inviati", "verzonden", "verzonden items", "отправленные", "wysłane", "skickat", "sendt", "已发送", "送信済みメール", "العناصر المرسلة", "المرسلة"]),
        ("drafts", &["drafts", "draft", "entwürfe", "brouillons", "borradores", "rascunhos", "bozze", "concepten", "черновики", "robocze", "wersje robocze", "utkast", "kladder", "taslaklar", "草稿", "草稿箱", "下書き", "المسودات"]),
        ("trash", &["trash", "deleted items", "deleted messages", "bin", "papierkorb", "gelöschte elemente", "gelöschte objekte", "corbeille", "éléments supprimés", "papelera", "elementos eliminados", "lixeira", "itens excluídos", "cestino", "posta eliminata", "prullenbak", "verwijderde items", "корзина", "удаленные", "kosz", "papperskorgen", "已删除", "ゴミ箱", "العناصر المحذوفة", "المحذوفة"]),
        ("spam", &["spam", "junk", "junk email", "junk e-mail", "junk-e-mail", "bulk mail", "courrier indésirable", "indésirables", "correo no deseado", "lixo eletrônico", "posta indesiderata", "ongewenste e-mail", "спам", "нежелательная почта", "skräppost", "垃圾邮件", "迷惑メール", "البريد العشوائي", "البريد غير الهام"]),
        ("archive", &["archive", "archives", "archiv", "archivo", "arquivo", "archivio", "archief", "архив", "archiwum", "arkiv", "存档", "アーカイブ", "الأرشيف"]),
        ("all", &["all mail", "all"]),
        ("outbox", &["outbox", "postausgang"]),
        ("starred", &["starred", "flagged"]),
        ("important", &["important"]),
    ];
    let lower = name.trim().to_lowercase();
    TABLE
        .iter()
        .find(|(_, names)| names.contains(&lower.as_str()))
        .map(|(role, _)| *role)
}

fn imap_defs(i: &mut Imap) -> Result<Vec<Def>> {
    let listing = i.list("".try_into()?, "*".try_into()?)?.data;
    let mut paths = HashSet::new();
    let mut raw_defs = Vec::new();
    for (mailbox, delim, attrs) in listing {
        let path = match &mailbox {
            ImapMailbox::Inbox => "INBOX".to_string(),
            ImapMailbox::Other(other) => String::from_utf8(other.as_ref().to_vec())?,
        };
        paths.insert(path.clone());
        raw_defs.push((path, delim.map(|q| q.inner()), attrs));
    }
    raw_defs.sort_by(|a, b| {
        (a.0 != "INBOX")
            .cmp(&(b.0 != "INBOX"))
            .then_with(|| a.0.cmp(&b.0))
    });
    let mut claimed: HashSet<&'static str> = raw_defs
        .iter()
        .filter_map(|(_, _, attrs)| special_use_role(attrs))
        .collect();
    let mut defs = Vec::new();
    for (path, delim, attrs) in raw_defs {
        let delim = delim.unwrap_or('/');
        let split = path.rsplit_once(delim);
        let parent = split.and_then(|(p, _)| paths.contains(p).then(|| p.to_string()));
        let name = split.map_or(path.as_str(), |(_, leaf)| leaf).to_string();
        let top = split.is_none_or(|(p, _)| {
            p.eq_ignore_ascii_case("INBOX") || p == "[Gmail]" || p == "[Google Mail]"
        });
        let role = if let Some(role) = special_use_role(&attrs) {
            role
        } else if path.eq_ignore_ascii_case("INBOX") {
            "inbox"
        } else {
            match localized_role(&name).filter(|role| top && !claimed.contains(role)) {
                Some(role) => {
                    claimed.insert(role);
                    role
                }
                None => "folder",
            }
        };
        let selectable = !attrs
            .iter()
            .any(|a| matches!(a, FlagNameAttribute::Noselect));
        defs.push(Def {
            name,
            role: role.to_string(),
            selectable,
            parent,
            path,
        });
    }
    Ok(defs)
}

fn all_mail_id(defs: &[Def]) -> String {
    defs.iter()
        .find(|d| d.role == "all")
        .map(|d| d.path.clone())
        .unwrap_or_else(|| "__all__".to_string())
}

/// What STATUS reported when a folder was last listed.
#[derive(Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct FolderState {
    pub gen: u32,
    pub uidnext: u32,
    pub messages: u32,
    pub unseen: u32,
    pub modseq: u64,
    /// Unix seconds of the last listing of this folder.
    pub checked: i64,
}

/// Without CONDSTORE, STATUS does not see a star or a swapped pair of read flags.
const RECHECK_SECONDS: i64 = 600;

fn unchanged(old: &FolderState, new: &FolderState) -> bool {
    old.gen == new.gen
        && old.uidnext == new.uidnext
        && old.messages == new.messages
        && old.unseen == new.unseen
        && old.modseq == new.modseq
        && (new.modseq > 0 || new.checked - old.checked < RECHECK_SECONDS)
}

/// SELECT, remembering which folder the connection is in.
fn open(
    i: &mut Imap,
    mailbox: ImapMailbox<'static>,
    opts: ImapMailboxSelectOptions,
) -> std::result::Result<ImapOutput<ImapMailboxSelectData>, io_imap::client::ImapClientError> {
    // A refused SELECT leaves no folder selected.
    i.selected = None;
    let selected = i.client.select(mailbox.clone(), opts)?;
    i.selected = Some(mailbox);
    Ok(selected)
}

/// RFC 3501 says not to STATUS the selected folder, and some servers answer with stale counts.
/// Failing to open another one deselects without expunging anything.
fn leave(i: &mut Imap, mailbox: &ImapMailbox<'static>) -> Result<()> {
    if i.selected.as_ref() != Some(mailbox) {
        return Ok(());
    }
    if let Err(error) = i.client.examine("shuttle-no-such-folder".try_into()?, Default::default()) {
        if lost(&error) {
            return Err(error.into());
        }
    }
    i.selected = None;
    Ok(())
}

/// `None` when the server refuses, which leaves the folder to SELECT.
fn folder_status(i: &mut Imap, mailbox: ImapMailbox<'static>) -> Result<Option<FolderState>> {
    let mut items = vec![
        StatusDataItemName::UidValidity,
        StatusDataItemName::UidNext,
        StatusDataItemName::Messages,
        StatusDataItemName::Unseen,
    ];
    if i.has(Capability::CondStore) {
        items.push(StatusDataItemName::HighestModSeq);
    }
    let data = match i.status(mailbox, items.into()) {
        Ok(out) => out.data,
        Err(error) if !lost(&error) => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let mut state = FolderState {
        checked: chrono::Utc::now().timestamp(),
        ..Default::default()
    };
    for item in data {
        match item {
            StatusDataItem::UidValidity(v) => state.gen = v.get(),
            StatusDataItem::UidNext(v) => state.uidnext = v.get(),
            StatusDataItem::Messages(v) => state.messages = v,
            StatusDataItem::Unseen(v) => state.unseen = v,
            StatusDataItem::HighestModSeq(v) => state.modseq = v,
            _ => {}
        }
    }
    Ok((state.gen > 0 && state.uidnext > 0).then_some(state))
}

struct Row {
    uid: u32,
    read: bool,
    flagged: bool,
    deleted: bool,
    size: u32,
}

fn rows<V>(rows: std::collections::BTreeMap<NonZeroU32, V>) -> Vec<Row>
where
    V: AsRef<[Item<'static>]>,
{
    let mut out = Vec::new();
    for (_, items) in rows.into_iter().rev() {
        let (mut uid, mut flags, mut size) = (None, None, 0);
        for item in items.as_ref() {
            match item {
                Item::Uid(u) => uid = Some(u.get()),
                Item::Flags(f) => flags = Some(f),
                Item::Rfc822Size(s) => size = *s,
                _ => {}
            }
        }
        let (Some(uid), Some(flags)) = (uid, flags) else {
            continue;
        };
        let has = |flag: Flag<'static>| flags.contains(&FlagFetch::Flag(flag));
        out.push(Row {
            uid,
            read: has(Flag::Seen),
            flagged: has(Flag::Flagged),
            deleted: has(Flag::Deleted),
            size,
        });
    }
    out
}

fn entry(def: &Def, all_id: &str, gen: u32, uid: u32, read: bool, flagged: bool) -> Entry {
    let mut folders = vec![def.path.clone()];
    if flagged {
        folders.push("__starred__".to_string());
    }
    if def.role != "spam" && def.role != "trash" && def.path != all_id {
        folders.push(all_id.to_string());
    }
    Entry {
        key: format!("{}:{gen}:{uid}", def.path),
        folders,
        read,
        gen,
        uid,
        thread: None,
        ..Default::default()
    }
}

fn uid_search(i: &mut Imap, keys: Vec<SearchKey<'static>>) -> Result<Vec<NonZeroU32>> {
    Ok(i.search(keys.try_into()?, ImapMessageSearchOptions { uid: true })?
        .data)
}

fn uid_search_set(i: &mut Imap, key: SearchKey<'static>) -> Result<HashSet<u32>> {
    Ok(uid_search(i, vec![key])?.iter().map(|u| u.get()).collect())
}

fn fetch_rows(
    i: &mut Imap,
    set: SequenceSet,
    modifiers: Vec<FetchModifier>,
) -> Result<Vec<Row>> {
    let data = i
        .fetch(
            set,
            Fields::MessageDataItemNames(vec![Field::Uid, Field::Flags, Field::Rfc822Size]),
            ImapMessageFetchOptions {
                uid: true,
                modifiers,
            },
        )?
        .data;
    Ok(rows(data))
}

/// Entries for these UIDs, newest first, without the ones flagged \Deleted.
fn fetch_entries(
    i: &mut Imap,
    def: &Def,
    all_id: &str,
    gen: u32,
    uids: &[NonZeroU32],
) -> Result<Vec<Entry>> {
    Ok(fetch_rows(i, uids.try_into()?, Vec::new())?
        .into_iter()
        .filter(|r| !r.deleted)
        .map(|r| Entry {
            size: r.size,
            ..entry(def, all_id, gen, r.uid, r.read, r.flagged)
        })
        .collect())
}

/// `true` when the error is a broken session rather than a refused command.
fn lost(error: &io_imap::client::ImapClientError) -> bool {
    error.is_connection_lost() || error.status().is_none()
}

pub fn snapshot(
    i: &mut Imap,
    since: Option<chrono::NaiveDate>,
    previous: Option<&[Entry]>,
    state: &mut HashMap<String, FolderState>,
    pulse: &mut Pulse,
) -> Result<Mailbox> {
    pulse()?;
    let defs = imap_defs(i)?;
    let all_id = all_mail_id(&defs);
    let mut folders: Vec<Value> = defs
        .iter()
        .map(|d| {
            folder_record(&d.path, &d.name, &d.role, d.parent.as_deref(), d.selectable, None, None)
        })
        .collect();
    if all_id == "__all__" {
        push_folder_once(
            &mut folders,
            folder_record("__all__", "All mail", "all", None, true, None, None),
        );
    }
    push_folder_once(
        &mut folders,
        folder_record("__starred__", "Starred", "starred", None, true, None, None),
    );

    let mut out: Vec<Entry> = Vec::new();
    for def in &defs {
        ensure!(active(), "Disconnected");
        if !def.selectable {
            continue;
        }
        pulse()?;
        let in_folder = |e: &&Entry| e.folders.first() == Some(&def.path);
        let mailbox: ImapMailbox = def.path.clone().try_into()?;
        leave(i, &mailbox)?;
        let status = folder_status(i, mailbox.clone())?;
        let known_state = state.get(&def.path).copied();
        if let (Some(old), Some(new), Some(previous)) = (known_state, status, previous) {
            if unchanged(&old, &new) {
                out.extend(previous.iter().filter(in_folder).cloned());
                continue;
            }
        }
        if status.is_some_and(|s| s.messages == 0) {
            state.extend(status.map(|s| (def.path.clone(), s)));
            continue;
        }
        let selected = match open(i, mailbox, Default::default()) {
            Ok(selected) => selected.data,
            Err(error) if !lost(&error) => {
                // One unreadable folder must not stop the others; keep what is known.
                out.extend(previous.unwrap_or(&[]).iter().filter(in_folder).cloned());
                continue;
            }
            Err(error) => return Err(error.into()),
        };
        if selected.exists.unwrap_or_default() == 0 {
            state.extend(status.map(|s| (def.path.clone(), s)));
            continue;
        }
        let gen = selected
            .uid_validity
            .context("IMAP missing UIDVALIDITY")?
            .get();
        let prior: Vec<&Entry> = previous
            .unwrap_or(&[])
            .iter()
            .filter(in_folder)
            .filter(|e| e.gen == gen)
            .collect();
        let window = match since {
            Some(date) => SearchKey::Since(date.try_into()?),
            None => SearchKey::All,
        };
        // CONDSTORE: only what changed since the last listing comes over the wire.
        let delta = match (known_state, status, previous) {
            (Some(old), Some(new), Some(_))
                if old.gen == gen && old.modseq > 0 && new.modseq > 0 =>
            {
                NonZeroU64::new(old.modseq).map(|modseq| (old, new, modseq))
            }
            _ => None,
        };
        if let Some((old, new, modseq)) = delta {
            let changed = fetch_rows(i, "1:*".try_into()?, vec![FetchModifier::ChangedSince(modseq)])?;
            let added = changed.iter().filter(|r| r.uid >= old.uidnext).count() as u32;
            // A count that does not add up means something was expunged.
            let present = (new.messages != old.messages + added)
                .then(|| uid_search_set(i, SearchKey::All))
                .transpose()?;
            let by_uid: HashMap<u32, &Row> = changed.iter().map(|r| (r.uid, r)).collect();
            let mut fresh: Vec<&Row> = changed
                .iter()
                .filter(|r| r.uid >= old.uidnext && !r.deleted)
                .filter(|r| !prior.iter().any(|e| e.uid == r.uid))
                .collect();
            if since.is_some() && !fresh.is_empty() {
                let set: Vec<NonZeroU32> =
                    fresh.iter().filter_map(|r| NonZeroU32::new(r.uid)).collect();
                let inside: HashSet<u32> =
                    uid_search(i, vec![window, SearchKey::Uid(set.as_slice().try_into()?)])?
                        .iter()
                        .map(|u| u.get())
                        .collect();
                fresh.retain(|r| inside.contains(&r.uid));
            }
            out.extend(fresh.iter().map(|r| Entry {
                size: r.size,
                ..entry(def, &all_id, gen, r.uid, r.read, r.flagged)
            }));
            for old in prior {
                if present.as_ref().is_some_and(|p| !p.contains(&old.uid)) {
                    continue;
                }
                match by_uid.get(&old.uid) {
                    Some(row) if row.deleted => {}
                    Some(row) => out.push(Entry {
                        thread: old.thread.clone(),
                        size: row.size,
                        ..entry(def, &all_id, gen, row.uid, row.read, row.flagged)
                    }),
                    None => out.push(old.clone()),
                }
            }
        } else if prior.is_empty() {
            let wanted = uid_search(i, vec![window])?;
            for chunk in wanted.rchunks(250) {
                pulse()?;
                out.extend(fetch_entries(i, def, &all_id, gen, chunk)?);
            }
        } else {
            let all = uid_search(i, vec![SearchKey::All])?;
            let deleted = uid_search_set(i, SearchKey::Deleted)?;
            pulse()?;
            let unseen = uid_search_set(i, SearchKey::Unseen)?;
            let flagged = uid_search_set(i, SearchKey::Flagged)?;
            let present: HashSet<u32> = all
                .iter()
                .map(|u| u.get())
                .filter(|uid| !deleted.contains(uid))
                .collect();
            let mut known = HashSet::new();
            for old in prior {
                if present.contains(&old.uid) {
                    known.insert(old.uid);
                    let mut next = entry(
                        def,
                        &all_id,
                        gen,
                        old.uid,
                        !unseen.contains(&old.uid),
                        flagged.contains(&old.uid),
                    );
                    next.thread = old.thread.clone();
                    next.size = old.size;
                    out.push(next);
                }
            }
            let recent = if since.is_some() {
                uid_search(i, vec![window])?
            } else {
                all
            };
            let wanted: Vec<NonZeroU32> = recent
                .into_iter()
                .filter(|u| present.contains(&u.get()) && !known.contains(&u.get()))
                .collect();
            for chunk in wanted.rchunks(250) {
                pulse()?;
                out.extend(fetch_entries(i, def, &all_id, gen, chunk)?);
            }
        }
        state.extend(status.map(|s| (def.path.clone(), s)));
    }
    if folder_id(&folders, "archive").is_none() {
        push_folder_once(
            &mut folders,
            folder_record("__archive__", "Archive", "archive", None, true, None, None),
        );
        let roles: HashMap<&str, &str> = defs
            .iter()
            .map(|d| (d.path.as_str(), d.role.as_str()))
            .collect();
        for entry in &mut out {
            let filed = entry.folders.iter().any(|folder| {
                matches!(
                    roles.get(folder.as_str()),
                    Some(&("inbox" | "sent" | "drafts" | "outbox" | "spam" | "trash"))
                )
            });
            if !filed
                && entry.folders.contains(&all_id)
                && !entry.folders.iter().any(|f| f == "__archive__")
            {
                entry.folders.push("__archive__".to_string());
            }
        }
    }
    let counts = count_folders(&out);
    for folder in &mut folders {
        if let Some(id) = folder.get("id").and_then(Value::as_str).map(str::to_string) {
            let (total, unread) = counts.get(&id).copied().unwrap_or_default();
            folder["total"] = json!(total);
            folder["unread"] = json!(unread);
        }
    }
    Ok(Mailbox {
        entries: out,
        folders,
    })
}

pub fn search(i: &mut Imap, query: &str, limit: usize, pulse: &mut Pulse) -> Result<Vec<Entry>> {
    let defs = imap_defs(i)?;
    let all_id = all_mail_id(&defs);
    let mut out = Vec::new();
    for def in &defs {
        if !def.selectable || out.len() >= limit {
            continue;
        }
        ensure!(active(), "Disconnected");
        pulse()?;
        let mailbox: ImapMailbox = def.path.clone().try_into()?;
        let selected = match open(i, mailbox, Default::default()) {
            Ok(selected) => selected.data,
            Err(error) if !lost(&error) => continue,
            Err(error) => return Err(error.into()),
        };
        if selected.exists.unwrap_or_default() == 0 {
            continue;
        }
        let gen = selected
            .uid_validity
            .context("IMAP missing UIDVALIDITY")?
            .get();
        let mut ids = uid_search(i, vec![SearchKey::Text(query.to_string().try_into()?)])?;
        let skip = ids.len().saturating_sub(limit - out.len());
        ids.drain(..skip);
        for chunk in ids.chunks(250) {
            out.extend(fetch_entries(i, def, &all_id, gen, chunk)?);
        }
    }
    Ok(out)
}

fn store(i: &mut Imap, uid: u32, kind: StoreType, flag: Flag<'static>) -> Result<()> {
    i.store(
        uid.to_string().as_str().try_into()?,
        kind,
        vec![flag],
        ImapMessageStoreOptions { uid: true },
    )?;
    Ok(())
}

/// Remove one message from the selected mailbox without expunging anyone else's.
///
/// A plain EXPUNGE removes every `\Deleted` message, so without UIDPLUS it only runs when this is
/// the only one. Otherwise the message stays on the server flagged `\Deleted` (Shuttle hides it)
/// until the server or the other client expunges.
fn delete_one(i: &mut Imap, uid: u32) -> Result<()> {
    store(i, uid, StoreType::Add, Flag::Deleted)?;
    if i.has(Capability::UidPlus) {
        i.uid_expunge(uid.to_string().as_str().try_into()?)?;
    } else if uid_search_set(i, SearchKey::Deleted)?
        .iter()
        .all(|other| *other == uid)
    {
        i.expunge()?;
    }
    Ok(())
}

fn parse_draft_id(draft_id: &str) -> Result<(u32, u32, &str)> {
    let mut parts = draft_id.splitn(4, ':');
    ensure!(parts.next() == Some("imap"), "Invalid IMAP draft id");
    let uid_validity = parts.next().context("Invalid IMAP draft id")?.parse()?;
    let uid = parts.next().context("Invalid IMAP draft id")?.parse()?;
    let path = parts.next().context("Invalid IMAP draft id")?;
    Ok((uid_validity, uid, path))
}

pub fn delete_draft(i: &mut Imap, draft_id: &str) -> Result<()> {
    let (uid_validity, uid, path) = parse_draft_id(draft_id)?;
    let mailbox: ImapMailbox = path.to_string().try_into()?;
    let selected = open(i, mailbox, Default::default())?.data;
    if selected.uid_validity.map(|v| v.get()) != Some(uid_validity) {
        return Ok(());
    }
    delete_one(i, uid)
}

fn message_id_of(raw: &[u8]) -> Option<String> {
    MessageParser::default()
        .parse(raw)
        .and_then(|m| {
            m.message_id()
                .map(|id| id.trim().trim_matches(['<', '>']).to_string())
        })
        .filter(|id| !id.is_empty())
}

/// UIDs in the selected mailbox carrying this Message-ID.
fn find_message_id(i: &mut Imap, message_id: &str) -> Result<Vec<NonZeroU32>> {
    let key = SearchKey::Header(
        "Message-ID".to_string().try_into()?,
        message_id.to_string().try_into()?,
    );
    uid_search(i, vec![key])
}

/// Append the new draft, then drop the one it replaces, so a failure never loses both.
pub fn save_draft(
    i: &mut Imap,
    draft_id: Option<&str>,
    raw: &[u8],
    folders: &[Value],
) -> Result<String> {
    let drafts =
        folder_id(folders, "drafts").context("No Drafts mailbox found on the mail server")?;
    let mailbox: ImapMailbox = drafts.clone().try_into()?;
    let opts = ImapMessageAppendOptions {
        flags: vec![Flag::Draft],
        ..Default::default()
    };
    let (_, appended) = i.append(mailbox, raw, opts)?;
    let found = match appended {
        Some(pair) => Some(pair),
        None => {
            // Servers without UIDPLUS do not report APPENDUID; find the new draft by
            // its Message-ID in the Drafts mailbox instead.
            let selected = open(i, drafts.clone().try_into()?, Default::default())?.data;
            let uid_validity = selected
                .uid_validity
                .context("IMAP missing UIDVALIDITY")?
                .get();
            match message_id_of(raw) {
                Some(id) => find_message_id(i, &id)?
                    .iter()
                    .map(|u| u.get())
                    .max()
                    .map(|uid| (uid_validity, uid)),
                None => None,
            }
        }
    };
    if let Some(old) = draft_id.filter(|id| !id.is_empty()) {
        let _ = delete_draft(i, old);
    }
    Ok(found
        .map(|(uid_validity, uid)| format!("imap:{uid_validity}:{uid}:{drafts}"))
        .unwrap_or_default())
}

/// File a copy of a sent message in the Sent folder unless the server already did.
pub fn append_sent(i: &mut Imap, raw: &[u8]) -> Result<()> {
    let defs = imap_defs(i)?;
    let sent = defs
        .iter()
        .find(|d| d.role == "sent" && d.selectable)
        .context("No Sent mailbox found on the mail server")?;
    if let Some(id) = message_id_of(raw) {
        open(i, sent.path.clone().try_into()?, Default::default())?;
        if !find_message_id(i, &id)?.is_empty() {
            return Ok(());
        }
    }
    let opts = ImapMessageAppendOptions {
        flags: vec![Flag::Seen],
        ..Default::default()
    };
    i.append(sent.path.clone().try_into()?, raw, opts)?;
    Ok(())
}

pub fn select(i: &mut Imap, e: &Entry) -> Result<()> {
    let folder = e.folders.first().context("Message folder unknown")?;
    let s = open(i, folder.clone().try_into()?, Default::default())?.data;
    ensure!(
        s.uid_validity.map(|u| u.get()) == Some(e.gen),
        "Mailbox changed. Sync again."
    );
    Ok(())
}

pub fn set_flag(i: &mut Imap, e: &Entry, on: bool, flag: Flag<'static>) -> Result<()> {
    select(i, e)?;
    let kind = if on {
        StoreType::Add
    } else {
        StoreType::Remove
    };
    store(i, e.uid, kind, flag)
}

/// One STORE per folder for a whole set of messages.
pub fn set_seen(i: &mut Imap, entries: &[&Entry], read: bool) -> Result<()> {
    let mut folders: std::collections::BTreeMap<(&str, u32), Vec<NonZeroU32>> = Default::default();
    for e in entries {
        let folder = e.folders.first().context("Message folder unknown")?;
        folders
            .entry((folder.as_str(), e.gen))
            .or_default()
            .extend(NonZeroU32::new(e.uid));
    }
    let kind = if read {
        StoreType::Add
    } else {
        StoreType::Remove
    };
    for ((folder, gen), uids) in folders {
        let selected = open(i, folder.to_string().try_into()?, Default::default())?.data;
        ensure!(
            selected.uid_validity.map(|u| u.get()) == Some(gen),
            "Mailbox changed. Sync again."
        );
        for chunk in uids.chunks(500) {
            i.store(
                chunk.try_into()?,
                kind,
                vec![Flag::Seen],
                ImapMessageStoreOptions { uid: true },
            )?;
        }
    }
    Ok(())
}

/// Messages larger than this are listed without their attachment bytes.
pub const LIGHT_OVER: u32 = 256 * 1024;

fn fetch_items(
    i: &mut Imap,
    uid: u32,
    names: Vec<Field<'static>>,
) -> Result<Vec<Item<'static>>> {
    let data = i
        .fetch(
            uid.to_string().as_str().try_into()?,
            Fields::MessageDataItemNames(names),
            ImapMessageFetchOptions {
                uid: true,
                ..Default::default()
            },
        )?
        .data;
    let items = data
        .into_values()
        .next()
        .context("Message is no longer available")?;
    Ok(items.into_iter().collect())
}

fn peek(section: Section<'static>) -> Field<'static> {
    Field::BodyExt {
        section: Some(section),
        partial: None,
        peek: true,
    }
}

fn text_of(value: &IString<'_>) -> String {
    String::from_utf8_lossy(value.as_ref()).to_ascii_lowercase()
}

fn nstring_of(value: &NString<'_>) -> Option<String> {
    value.0.as_ref().map(text_of)
}

struct Leaf {
    path: Vec<NonZeroU32>,
    wanted: bool,
    size: u32,
}

enum Shape {
    Leaf(usize),
    Multi(Vec<NonZeroU32>, String, Vec<Shape>),
}

/// Which parts a listing needs: the text, calendar invitations and inline pictures.
fn plan(
    body: &BodyStructure<'_>,
    path: Vec<NonZeroU32>,
    leaves: &mut Vec<Leaf>,
    pictures: &mut u64,
    depth: usize,
) -> Result<Shape> {
    ensure!(depth < 16, "Message is nested too deeply");
    match body {
        BodyStructure::Multi {
            bodies, subtype, ..
        } => {
            let mut children = Vec::new();
            for (at, child) in bodies.as_ref().iter().enumerate() {
                ensure!(leaves.len() < 200, "Message has too many parts");
                let mut next = path.clone();
                next.push(NonZeroU32::MIN.saturating_add(at as u32));
                children.push(plan(child, next, leaves, pictures, depth + 1)?);
            }
            Ok(Shape::Multi(path, text_of(subtype), children))
        }
        BodyStructure::Single {
            body,
            extension_data,
        } => {
            let size = body.basic.size;
            let disposition = extension_data
                .as_ref()
                .and_then(|e| e.tail.as_ref())
                .and_then(|d| d.disposition.as_ref());
            let attached = disposition.is_some_and(|(kind, _)| text_of(kind) == "attachment");
            let named = |params: &[(IString<'_>, IString<'_>)], key: &str| {
                params
                    .iter()
                    .find(|(k, _)| text_of(k).starts_with(key))
                    .map(|(_, v)| text_of(v))
            };
            let filename = disposition
                .and_then(|(_, params)| named(params, "filename"))
                .or_else(|| named(&body.basic.parameter_list, "name"))
                .unwrap_or_default();
            let wanted = match &body.specific {
                SpecificFields::Text { subtype, .. } => {
                    (!attached && size <= 2 * 1024 * 1024)
                        || (text_of(subtype) == "calendar" && size <= 90 * 1024)
                }
                SpecificFields::Basic { r#type, subtype } => {
                    let kind = text_of(r#type);
                    if (kind == "application" && text_of(subtype) == "ics")
                        || filename.ends_with(".ics")
                    {
                        size <= 90 * 1024
                    } else if kind == "image" && nstring_of(&body.basic.id).is_some() {
                        // Encoded sizes of the pictures the inline budget can take.
                        let fits = size <= 2_900_000 && *pictures + u64::from(size) <= 8_400_000;
                        if fits {
                            *pictures += u64::from(size);
                        }
                        fits
                    } else {
                        false
                    }
                }
                SpecificFields::Message { .. } => false,
            };
            let path = if path.is_empty() {
                vec![NonZeroU32::MIN]
            } else {
                path
            };
            leaves.push(Leaf { path, wanted, size });
            Ok(Shape::Leaf(leaves.len() - 1))
        }
    }
}

fn section_part(path: &[NonZeroU32]) -> Result<Part> {
    Ok(Part(path.to_vec().try_into().map_err(|_| {
        anyhow::anyhow!("Empty message part")
    })?))
}

/// A message without the bytes of its attachments.
pub fn light(i: &mut Imap, e: &Entry) -> Result<Vec<u8>> {
    select(i, e)?;
    let mut header = Vec::new();
    let mut structure = None;
    let first = fetch_items(
        i,
        e.uid,
        vec![Field::Uid, Field::BodyStructure, peek(Section::Header(None))],
    )?;
    for item in first {
        match item {
            Item::BodyStructure(body) => structure = Some(body),
            Item::BodyExt { data, .. } => {
                header = data.0.map(|d| d.as_ref().to_vec()).unwrap_or_default()
            }
            _ => {}
        }
    }
    let structure = structure.context("The mail server gave no message structure")?;
    let (mut leaves, mut pictures) = (Vec::new(), 0);
    let shape = plan(&structure, Vec::new(), &mut leaves, &mut pictures, 0)?;
    let single = matches!(shape, Shape::Leaf(_));

    let mut names = vec![Field::Uid];
    fn mime_sections(shape: &Shape, leaves: &[Leaf], out: &mut Vec<Vec<NonZeroU32>>) {
        match shape {
            Shape::Leaf(at) => out.push(leaves[*at].path.clone()),
            Shape::Multi(path, _, children) => {
                if !path.is_empty() {
                    out.push(path.clone());
                }
                children.iter().for_each(|c| mime_sections(c, leaves, out));
            }
        }
    }
    if !single {
        let mut paths = Vec::new();
        mime_sections(&shape, &leaves, &mut paths);
        for path in paths {
            names.push(peek(Section::Mime(section_part(&path)?)));
        }
    }
    for leaf in leaves.iter().filter(|l| l.wanted) {
        names.push(peek(Section::Part(section_part(&leaf.path)?)));
    }
    let mut mimes: HashMap<Vec<NonZeroU32>, Vec<u8>> = HashMap::new();
    let mut bodies: HashMap<Vec<NonZeroU32>, Vec<u8>> = HashMap::new();
    if names.len() > 1 {
        for item in fetch_items(i, e.uid, names)? {
            let Item::BodyExt {
                section: Some(section),
                data,
                ..
            } = item
            else {
                continue;
            };
            let data = data.0.map(|d| d.as_ref().to_vec()).unwrap_or_default();
            match section {
                Section::Mime(part) => mimes.insert(part.0.as_ref().to_vec(), data),
                Section::Part(part) => bodies.insert(part.0.as_ref().to_vec(), data),
                _ => None,
            };
        }
    }

    fn build(
        shape: &Shape,
        leaves: &[Leaf],
        top: Option<&[u8]>,
        mimes: &mut HashMap<Vec<NonZeroU32>, Vec<u8>>,
        bodies: &mut HashMap<Vec<NonZeroU32>, Vec<u8>>,
    ) -> Node {
        match shape {
            Shape::Leaf(at) => {
                let leaf = &leaves[*at];
                let block = match top {
                    Some(top) => top.to_vec(),
                    None => mimes.remove(&leaf.path).unwrap_or_default(),
                };
                let mut header = mime::without_headers(&block, &[mime::SIZE_HEADER]);
                if !leaf.wanted {
                    // Base64 with line breaks carries 57 bytes in 78.
                    let size = u64::from(leaf.size) * 57 / 78;
                    header.extend(
                        format!("{}: {}\r\n", mime::SIZE_HEADER, mime::size_value(size)).into_bytes(),
                    );
                }
                Node::Leaf {
                    header,
                    body: bodies.remove(&leaf.path).unwrap_or_default(),
                }
            }
            Shape::Multi(path, subtype, children) => Node::Multi {
                header: match top {
                    Some(top) => top.to_vec(),
                    None => mimes.remove(path).unwrap_or_default(),
                },
                subtype: subtype.clone(),
                children: children
                    .iter()
                    .map(|c| build(c, leaves, None, mimes, bodies))
                    .collect(),
            },
        }
    }
    Ok(mime::assemble(build(
        &shape,
        &leaves,
        Some(&header),
        &mut mimes,
        &mut bodies,
    )))
}

pub fn action(
    i: &mut Imap,
    e: &Entry,
    action: &str,
    dest_id: Option<&str>,
    folders: &[Value],
) -> Result<MailActionOutcome> {
    match action {
        "read" | "unread" => {
            set_flag(i, e, action == "read", Flag::Seen)?;
            Ok(MailActionOutcome::default())
        }
        "star" | "unstar" => {
            set_flag(i, e, action == "star", Flag::Flagged)?;
            Ok(MailActionOutcome::default())
        }
        "delete" => {
            select(i, e)?;
            delete_one(i, e.uid)?;
            Ok(MailActionOutcome {
                removed: true,
                ..Default::default()
            })
        }
        "archive" | "trash" | "spam" | "move" => {
            let dest = if action == "move" {
                dest_id.context("Choose a destination folder")?.to_string()
            } else {
                let role = match action {
                    "archive" => "archive",
                    "trash" => "trash",
                    _ => "spam",
                };
                folder_id(folders, role)
                    .filter(|id| !id.starts_with("__"))
                    .with_context(|| match action {
                        "archive" => "This mail server has no Archive folder",
                        "trash" => "This mail server has no Trash folder",
                        _ => "This mail server has no Spam folder",
                    })?
            };
            ensure!(!dest.starts_with("__"), "Choose a real mail folder");
            if e.folders.first() == Some(&dest) {
                return Ok(MailActionOutcome::default());
            }
            select(i, e)?;
            let uid_text = e.uid.to_string();
            let dest_mailbox: ImapMailbox = dest.clone().try_into()?;
            // With no capability list, try MOVE and fall back if it fails.
            let has_move = i.has(Capability::Move);
            let mut moved = None;
            let mut copy = !has_move && !i.caps.is_empty();
            if !copy {
                match i.r#move(
                    uid_text.as_str().try_into()?,
                    dest_mailbox.clone(),
                    io_imap::rfc6851::r#move::ImapMessageMoveOptions { uid: true },
                ) {
                    Ok(result) => moved = result,
                    Err(error) if has_move => return Err(error.into()),
                    Err(_) => {
                        select(i, e)?;
                        copy = true;
                    }
                }
            }
            if copy {
                moved = i.copy(
                    uid_text.as_str().try_into()?,
                    dest_mailbox,
                    ImapMessageCopyOptions { uid: true },
                )?;
                delete_one(i, e.uid)?;
            }
            let mut outcome = MailActionOutcome {
                force_full: true,
                ..Default::default()
            };
            if let Some(copyuid) = moved {
                let mut uid_validity = copyuid.uid_validity;
                if uid_validity == 0 {
                    if let Ok(sel) = open(i, dest.clone().try_into()?, Default::default()) {
                        uid_validity = sel
                            .data
                            .uid_validity
                            .map(|v| v.get())
                            .unwrap_or_default();
                    }
                }
                if let Some(uid) = copyuid.destination.first().map(|range| *range.start()) {
                    if uid_validity > 0 {
                        outcome.key = Some(format!("{dest}:{uid_validity}:{}", uid.get()));
                    }
                }
            }
            Ok(outcome)
        }
        "add_label" | "remove_label" => {
            bail!("IMAP mail uses folders instead of labels")
        }
        _ => bail!("Unknown mail action"),
    }
}

/// Which of these messages the server still holds.
pub fn present(i: &mut Imap, entries: &[Entry]) -> Result<Vec<Entry>> {
    let mut folders: HashMap<&String, Vec<&Entry>> = HashMap::new();
    for entry in entries {
        if let Some(folder) = entry.folders.first() {
            folders.entry(folder).or_default().push(entry);
        }
    }
    let mut out = Vec::new();
    for (folder, wanted) in folders {
        let selected = match open(i, folder.clone().try_into()?, Default::default()) {
            Ok(selected) => selected.data,
            Err(error) if !lost(&error) => continue,
            Err(error) => return Err(error.into()),
        };
        let gen = selected.uid_validity.map(|v| v.get());
        let all = uid_search_set(i, SearchKey::All)?;
        out.extend(
            wanted
                .into_iter()
                .filter(|e| gen == Some(e.gen) && all.contains(&e.uid))
                .cloned(),
        );
    }
    Ok(out)
}
