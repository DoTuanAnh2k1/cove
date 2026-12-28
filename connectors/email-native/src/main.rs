mod fetch;
mod graph;
mod identity;
mod imap;
mod invite;
mod mime;
mod provider;
mod send;
mod watch;
#[cfg(test)]
mod fake;
#[cfg(test)]
mod regressions;
#[cfg(test)]
mod tests;
use anyhow::{bail, ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use mail_builder::{
    headers::{address::Address, text::Text as MailText},
    mime::MimePart,
};
use mail_parser::{Address as MailAddress, HeaderValue, MessageParser, MimeHeaders};
use provider::{folder_id, Provider};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs,
    io::{self, BufRead},
    ops::Deref,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    time::{Duration, Instant},
};

const SNAPSHOT_VERSION: u32 = 4;
const MAX_INLINE_IMAGE_BYTES: usize = 2 * 1024 * 1024;
const MAX_INLINE_TOTAL_BYTES: usize = 6 * 1024 * 1024;

fn is_zero(n: &u32) -> bool {
    *n == 0
}

#[derive(Default, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(crate) struct Entry {
    key: String,
    /// Folder/label ids this message belongs to (never display names).
    folders: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    thread: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    read: bool,
    #[serde(skip_serializing_if = "is_zero")]
    gen: u32,
    #[serde(skip_serializing_if = "is_zero")]
    uid: u32,
    /// Bytes on the server, when known.
    #[serde(skip_serializing_if = "is_zero")]
    size: u32,
    /// Unix seconds it arrived, when the listing says.
    #[serde(skip_serializing_if = "is_zero")]
    at: u32,
}

#[derive(Default)]
pub(crate) struct Mailbox {
    pub(crate) entries: Vec<Entry>,
    pub(crate) folders: Vec<Value>,
}

impl Deref for Mailbox {
    type Target = Vec<Entry>;
    fn deref(&self) -> &Self::Target {
        &self.entries
    }
}

fn field<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Mail {
    id: String,
    chat: String,
    to: String,
    subject: String,
    date: i64,
    root: String,
    parts: usize,
    outbound: bool,
    /// References + In-Reply-To ids, oldest first (used to find the local thread).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    refs: Vec<String>,
    /// The Message-ID, when another mail already claimed it as `id`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    mid: String,
    #[serde(default)]
    fp: Option<identity::Fingerprint>,
    /// A mail Shuttle sent with the user among its recipients.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    to_self: bool,
}

impl Mail {
    fn message_id(&self) -> &str {
        if self.mid.is_empty() {
            &self.id
        } else {
            &self.mid
        }
    }
}

/// One downloadable (non-inline) attachment on a mail message.
#[derive(Clone, Debug)]
struct MailFile {
    index: usize,
    filename: String,
    mime: String,
    size: usize,
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Routes {
    sent: HashMap<String, Mail>,
    threads: HashMap<String, String>,
}

impl Routes {
    fn resolve(&mut self, mail: &mut Mail) {
        if let Some(origin) = self
            .sent
            .get(&mail.root)
            .or_else(|| self.sent.get(&mail.id))
        {
            self.threads.insert(mail.chat.clone(), origin.chat.clone());
        }
        if let Some(chat) = self.threads.get(&mail.chat) {
            mail.chat.clone_from(chat);
        }
    }
}

/// Generic so that saving can borrow what loading owns.
#[derive(serde::Serialize, serde::Deserialize)]
struct SnapshotData<I = Index, R = Routes, S = Persisted> {
    version: u32,
    provider: String,
    email: String,
    index: I,
    routes: R,
    #[serde(default)]
    gmail_history: Option<String>,
    #[serde(default)]
    last_since: Option<String>,
    #[serde(flatten)]
    state: S,
}

/// State added after v4. Every field defaults, so older snapshots load.
#[derive(Default, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct Persisted {
    /// The last listing, which the cursors continue from.
    entries: Vec<Entry>,
    /// Sync window the listing was made with.
    months: u64,
    /// IMAP folder path -> what STATUS said when it was last listed.
    imap: HashMap<String, imap::FolderState>,
    graph: graph::GraphState,
    /// Messages that could not be fetched or parsed, by provider key.
    failed: HashMap<String, Failure>,
    sends: Vec<send::SendRecord>,
    /// Mail found by search outside the sync window.
    found: Vec<Entry>,
    /// Recently removed mail, so a reused Message-ID keeps being told apart.
    gone: Vec<Mail>,
}

#[derive(Default, Clone, serde::Serialize, serde::Deserialize)]
struct Failure {
    attempts: u32,
    /// Unix seconds.
    retry_at: i64,
    /// Whether it counted as old mail when it was first seen.
    history: bool,
    /// Polls in a row that stopped at this message with a connection error.
    stalls: u32,
}

const MAX_ATTEMPTS: u32 = 5;
const MAX_STALLS: u32 = 3;
const MAX_FOUND: usize = 1000;
const MAX_GONE: usize = 500;
/// The window slides daily; the whole mailbox is only listed again after it moved this far.
const RELIST_DAYS: i64 = 30;
/// How stale the saved cursors may get when nothing else changes.
const SAVE_CURSORS: Duration = Duration::from_secs(30 * 60);
/// A whole snapshot is large: read flags and a first sync are only written this often.
const SAVE_EVERY: Duration = Duration::from_secs(5 * 60);
/// Records in the send journal that carry the mail they sent.
const JOURNAL_MAILS: usize = 50;
/// Base64 of it stays under the 1 MB the core accepts.
const JOURNAL_BYTES: usize = 750_000;

type Index = HashMap<String, Mail>;

struct SavedSession {
    provider: String,
    email: String,
    index: Index,
    routes: Routes,
    gmail_history: Option<String>,
    last_since: Option<String>,
    state: Persisted,
}

fn decode_snapshot(bytes: &[u8]) -> Option<SavedSession> {
    if let Ok(snapshot) = serde_json::from_slice::<SnapshotData>(bytes) {
        if snapshot.version >= 2 && snapshot.version <= SNAPSHOT_VERSION {
            // Folder ids replaced display names in v2; v3 added the folder catalogue; v4 keeps
            // incremental sync cursors. All keep the fetched index so bodies are not downloaded
            // again; folder membership is refreshed by the next scan.
            let cursors = snapshot.version >= 4;
            return Some(SavedSession {
                provider: snapshot.provider,
                email: snapshot.email,
                index: snapshot.index,
                routes: snapshot.routes,
                gmail_history: cursors.then_some(snapshot.gmail_history).flatten(),
                last_since: cursors.then_some(snapshot.last_since).flatten(),
                state: snapshot.state,
            });
        }
    }
    // Upgrading from the pre-HTML tuple: keep its outbound routes (so threads started
    // from a compose window still resolve to that chat) but re-fetch messages so old
    // plain-text rows gain HTML, addresses and attachment metadata in place.
    serde_json::from_slice::<(String, String, Index, Routes)>(bytes)
        .ok()
        .map(|(provider, email, _old_index, routes)| SavedSession {
            provider,
            email,
            index: HashMap::new(),
            routes,
            gmail_history: None,
            last_since: None,
            state: Persisted::default(),
        })
}

// Suppress late network completions after re-login, removal or sign-out.
thread_local! {static ACTIVE:std::cell::RefCell<Arc<AtomicBool>>=std::cell::RefCell::new(Arc::new(AtomicBool::new(true)));}
fn active() -> bool {
    ACTIVE.with(|a| a.borrow().load(Ordering::Acquire))
}
#[cfg(not(test))]
fn emit(v: Value) {
    if active() {
        println!("{v}")
    }
}
#[cfg(test)]
thread_local! {static EMITTED:std::cell::RefCell<Vec<Value>>=Default::default();}
#[cfg(test)]
fn emit(v: Value) {
    EMITTED.with(|e| e.borrow_mut().push(v));
}
fn event(a: &str, name: &str, p: Value) {
    emit(json!({"type":"event","event":name,"account_id":a,"payload":p}))
}

fn sync_since(today: chrono::NaiveDate, months: u32) -> Result<Option<chrono::NaiveDate>> {
    if months == 0 {
        return Ok(None);
    }
    Ok(Some(
        today
            .checked_sub_months(chrono::Months::new(months))
            .context("Invalid email sync window")?,
    ))
}

fn clean_text(value: &str) -> String {
    value
        .replace(['\r', '\n', '\t'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn clean_id(value: &str) -> String {
    value
        .trim()
        .trim_matches(|c| c == '<' || c == '>')
        .replace(['\r', '\n', ' '], "")
}

fn header_ids(value: &HeaderValue<'_>) -> Vec<String> {
    let mut ids = Vec::new();
    let mut push = |raw: &str| {
        for part in raw.split_whitespace() {
            let id = clean_id(part);
            if !id.is_empty() && !ids.iter().any(|existing| existing == &id) {
                ids.push(id);
            }
        }
    };
    match value {
        HeaderValue::Text(text) => push(text),
        HeaderValue::TextList(list) => {
            for text in list {
                push(text);
            }
        }
        _ => {}
    }
    ids
}

fn thread_subject(subject: &str) -> String {
    let mut s = subject.trim();
    loop {
        let lower = s.to_ascii_lowercase();
        if lower.starts_with("re:") {
            s = s[3..].trim_start();
        } else if lower.starts_with("fwd:") {
            s = s[4..].trim_start();
        } else if lower.starts_with("fw:") {
            s = s[3..].trim_start();
        } else {
            break;
        }
    }
    if s.is_empty() {
        "(no subject)".to_string()
    } else {
        s.to_string()
    }
}

fn reply_subject(subject: &str) -> String {
    let s = subject.trim();
    if s.is_empty() {
        "Re: (no subject)".to_string()
    } else if s.to_ascii_lowercase().starts_with("re:") {
        s.to_string()
    } else {
        format!("Re: {s}")
    }
}

fn address_list(address: Option<&MailAddress<'_>>) -> Vec<Value> {
    let Some(address) = address else {
        return vec![];
    };
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for a in address.iter() {
        let email = a.address().unwrap_or("").trim().to_string();
        if email.is_empty() || !seen.insert(email.to_ascii_lowercase()) {
            continue;
        }
        let name = a.name().map(clean_text).unwrap_or_default();
        out.push(json!({ "name": name, "email": email }));
    }
    out
}

fn first_address(list: &[Value]) -> Option<String> {
    list.iter()
        .find_map(|a| a.get("email").and_then(Value::as_str))
        .map(str::to_string)
}

fn first_name(list: &[Value]) -> Option<String> {
    list.iter()
        .find_map(|a| a.get("name").and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Pick the To recipients for an outgoing mail. An explicit list always wins (forwards start in
/// an empty compose chat); only an omitted To falls back to the replied message's recipient or
/// the address carried in `compose:<id>:<address>`.
fn resolve_to_list(
    requested_to: Vec<String>,
    reply_to: Option<String>,
    recipient: &str,
) -> Result<Vec<String>> {
    if !requested_to.is_empty() {
        return Ok(requested_to);
    }
    let fallback_to = reply_to
        .filter(|to| !to.is_empty())
        .or_else(|| (!recipient.is_empty()).then(|| recipient.to_string()))
        .context("Wait for email sync or start a new email.")?;
    Ok(vec![fallback_to])
}

/// Marker that identifies drafts Shuttle saved to the provider while composing. Those drafts
/// stay on the provider, but must not sync back as a second chat next to the local compose.
fn is_own_draft(folders: &[String], catalog: &[Value], raw: &[u8]) -> bool {
    has_role(folders, catalog, &["drafts"])
        && raw.windows(16).any(|w| w.eq_ignore_ascii_case(b"X-Shuttle-Draft:"))
}

/// Folder ids mean different things per provider; only the catalogue knows their role.
fn has_role(folders: &[String], catalog: &[Value], roles: &[&str]) -> bool {
    catalog.iter().any(|f| {
        roles.contains(&field(f, "role")) && folders.iter().any(|id| id == field(f, "id"))
    })
}

fn request_address_list(value: Option<&Value>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if let Some(list) = value.and_then(Value::as_array) {
        for item in list {
            if let Some(raw) = item.as_str() {
                let address = raw.trim().trim_matches(['<', '>']).to_string();
                if !address.is_empty()
                    && address.len() <= 320
                    && address.contains('@')
                    && !address.contains(['\r', '\n', ' ', '\t', ',', ';', '<', '>'])
                    && !out.iter().any(|a| a.eq_ignore_ascii_case(&address))
                {
                    out.push(address);
                }
            }
        }
    }
    out
}

fn safe_filename(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let cleaned: String = last
        .chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' | '\0')
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches(['.', ' ']);
    if trimmed.is_empty() {
        "attachment".to_string()
    } else {
        trimmed.chars().take(100).collect()
    }
}

fn ext_for_mime(mime: &str) -> &'static str {
    match mime.to_ascii_lowercase().as_str() {
        "image/jpeg" | "image/jpg" => ".jpg",
        "image/png" => ".png",
        "image/gif" => ".gif",
        "image/webp" => ".webp",
        "image/heic" => ".heic",
        "application/pdf" => ".pdf",
        "text/plain" => ".txt",
        "text/html" => ".html",
        "text/calendar" => ".ics",
        "application/zip" => ".zip",
        "application/msword" => ".doc",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => ".docx",
        "application/vnd.ms-excel" => ".xls",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" => ".xlsx",
        "application/vnd.ms-powerpoint" => ".ppt",
        "application/vnd.openxmlformats-officedocument.presentationml.presentation" => ".pptx",
        _ => "",
    }
}

fn part_mime(part: &mail_parser::MessagePart<'_>) -> String {
    match part.content_type() {
        Some(ct) => format!(
            "{}/{}",
            ct.c_type,
            ct.c_subtype.as_deref().unwrap_or("octet-stream")
        ),
        None => "application/octet-stream".to_string(),
    }
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = (bytes[i] == b'%')
            .then(|| value.get(i + 1..i + 3))
            .flatten()
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match hex {
            Some(byte) => {
                out.push(byte);
                i += 3;
            }
            None => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// An image the HTML may show inline: lowercased Content-ID, mime type and bytes.
struct CidImage<'a> {
    index: usize,
    mime: &'a str,
    contents: &'a [u8],
}

/// Replace `cid:` references with data URLs in one pass, until the inline budget is spent.
/// Returns the new HTML and the parts that were embedded.
fn embed_cids(html: &str, images: &HashMap<String, CidImage<'_>>) -> (String, HashSet<usize>) {
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len());
    let mut urls: HashMap<usize, String> = HashMap::new();
    let mut embedded = HashSet::new();
    let (mut used, mut copied, mut at) = (0usize, 0usize, 0usize);
    while let Some(found) = lower[at..].find("cid:") {
        let start = at + found;
        let id_start = start + 4;
        let length = html[id_start..]
            .find(|c: char| c.is_whitespace() || "\"'<>()\\".contains(c))
            .unwrap_or(html.len() - id_start);
        let token = &html[id_start..id_start + length];
        at = id_start;
        let lookup = |token: &str| images.get(&percent_decode(token).to_ascii_lowercase());
        // `&` is legal in a Content-ID but also starts an entity such as `&quot;`.
        let (image, length) = match lookup(token) {
            Some(image) => (image, length),
            None => {
                let short = token.split('&').next().unwrap_or("");
                match lookup(short) {
                    Some(image) => (image, short.len()),
                    None => continue,
                }
            }
        };
        let url = urls.entry(image.index).or_insert_with(|| {
            let mime: String = image
                .mime
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || "/+.-".contains(*c))
                .collect();
            format!("data:{mime};base64,{}", STANDARD.encode(image.contents))
        });
        if used + url.len() > MAX_INLINE_TOTAL_BYTES {
            continue;
        }
        used += url.len();
        out.push_str(&html[copied..start]);
        out.push_str(url);
        copied = id_start + length;
        at = copied;
        embedded.insert(image.index);
    }
    out.push_str(&html[copied..]);
    (out, embedded)
}

#[cfg(test)]
fn parse(raw: &[u8], address: &str, e: &Entry) -> Result<(Mail, Value, Vec<MailFile>)> {
    parse_as(raw, &[address.to_string()], e)
}

/// `own` holds the account address and the user's aliases.
fn parse_as(raw: &[u8], own: &[String], e: &Entry) -> Result<(Mail, Value, Vec<MailFile>)> {
    let m = MessageParser::default().parse(raw).context("Invalid email")?;

    let from = address_list(m.from());
    let to = address_list(m.to());
    let cc = address_list(m.cc());
    let bcc = address_list(m.bcc());
    let reply_to = address_list(m.reply_to());

    let sender = first_address(&from).unwrap_or_default();
    let sender_name = first_name(&from).unwrap_or_else(|| sender.clone());
    let is_own = |address: &str| own.iter().any(|o| o.eq_ignore_ascii_case(address));
    let outbound = is_own(&sender);

    let reply_recipient = if outbound {
        first_address(&to)
            .or_else(|| first_address(&cc))
            .unwrap_or_default()
    } else {
        first_address(&reply_to)
            .or_else(|| Some(sender.clone()))
            .unwrap_or_default()
    };

    let subject = clean_text(m.subject().unwrap_or(""));
    let id = m
        .message_id()
        .map(clean_id)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| e.key.clone());
    let mut refs = header_ids(m.references());
    for parent in header_ids(m.in_reply_to()) {
        if !refs.iter().any(|r| r == &parent) {
            refs.push(parent);
        }
    }
    let root = refs
        .first()
        .cloned()
        .unwrap_or_else(|| id.clone());
    ensure!(
        !id.contains(['\r', '\n']) && !root.contains(['\r', '\n']),
        "Invalid message reference"
    );
    let date = m
        .date()
        .map(|d| d.to_timestamp())
        .filter(|n| chrono::DateTime::from_timestamp(*n, 0).is_some())
        .unwrap_or_else(|| chrono::Utc::now().timestamp());
    let timestamp = chrono::DateTime::from_timestamp(date, 0)
        .unwrap_or_else(chrono::Utc::now)
        .to_rfc3339();

    let mut html_body = m.body_html(0).map(|h| h.into_owned());
    let text_body = m
        .body_text(0)
        .map(|t| t.into_owned())
        .filter(|t| !t.trim().is_empty())
        .or_else(|| {
            html_body
                .as_deref()
                .map(mail_parser::decoders::html::html_to_text)
        })
        .unwrap_or_default()
        .trim()
        .to_string();

    #[derive(Debug)]
    struct PartInfo {
        index: usize,
        filename: String,
        mime: String,
        size: usize,
        cid: Option<String>,
        contents: Vec<u8>,
    }

    let mut attachments = Vec::new();
    for (index, part) in m.attachments().enumerate() {
        let mime = part_mime(part);
        let cid = part
            .content_id()
            .map(|v| v.trim().trim_matches(|c| c == '<' || c == '>').to_string())
            .filter(|v| !v.is_empty());
        let filename = part
            .attachment_name()
            .map(safe_filename)
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| {
                format!(
                    "attachment-{}{}",
                    index + 1,
                    ext_for_mime(&mime)
                )
            });
        let contents = part.contents().to_vec();
        let left_out = mime::left_out_size(part);
        attachments.push(PartInfo {
            index,
            filename,
            mime,
            size: left_out.unwrap_or(contents.len()),
            cid,
            contents,
        });
    }

    let fingerprint = identity::Fingerprint::of(&m, &sender, &subject, &text_body);
    let mut embedded: HashSet<usize> = HashSet::new();
    if let Some(html) = html_body.as_mut() {
        let mut images = HashMap::new();
        for part in &attachments {
            let (Some(cid), true) = (
                part.cid.as_deref(),
                part.mime.to_ascii_lowercase().starts_with("image/")
                    && !part.contents.is_empty()
                    && part.size <= MAX_INLINE_IMAGE_BYTES,
            ) else {
                continue;
            };
            images
                .entry(cid.to_ascii_lowercase())
                .or_insert(CidImage {
                    index: part.index,
                    mime: &part.mime,
                    contents: &part.contents,
                });
        }
        if !images.is_empty() {
            (*html, embedded) = embed_cids(html, &images);
        }
    }

    let mut files = Vec::new();
    let mut meta_attachments = Vec::new();
    for part in &attachments {
        if embedded.contains(&part.index) {
            continue;
        }
        files.push(MailFile {
            index: part.index,
            filename: part.filename.clone(),
            mime: part.mime.clone(),
            size: part.size,
        });
        meta_attachments.push(json!({
            "index": part.index,
            "filename": part.filename,
            "mime": part.mime,
            "size": part.size,
        }));
    }

    let sender_key = if sender.is_empty() {
        sender_name.clone()
    } else {
        sender
    };
    let display_sender = if outbound {
        "You".to_string()
    } else if sender_name.trim().is_empty() {
        sender_key.clone()
    } else {
        sender_name
    };
    let chat = match &e.thread {
        Some(thread) => format!("mail:{thread}"),
        None => format!("mail:{root}"),
    };
    let mut msg = json!({
        "id": id,
        "sender_id": sender_key,
        "sender_name": display_sender,
        "timestamp": timestamp,
        "from_me": outbound,
        "text": text_body,
        "email": true,
        "email_subject": subject,
        "email_from": from,
        "email_to": to,
        "email_cc": cc,
        "email_bcc": bcc,
        "email_reply_to": reply_to,
        "email_attachments": meta_attachments,
    });
    if let Some(html) = html_body.filter(|h| !h.trim().is_empty()) {
        msg["email_html"] = json!(html);
    }
    if let Some(invite) = invite::from_message(&m) {
        msg["email_invite"] = invite;
    }
    if let Some(auth) = identity::auth_results(&m, raw) {
        msg["email_auth"] = auth;
    }
    if let Some(unsubscribe) = identity::unsubscribe(&m, raw) {
        msg["email_unsubscribe"] = unsubscribe;
    }
    Ok((
        Mail {
            mid: id.clone(),
            fp: Some(fingerprint),
            to_self: false,
            id,
            chat,
            to: reply_recipient,
            subject,
            date,
            root,
            parts: files.len(),
            outbound,
            refs,
        },
        msg,
        files,
    ))
}

/// A mail claiming to be from the user that nothing vouches for: treat it as incoming.
fn demote_to_inbound(mail: &mut Mail, msg: &mut Value) {
    mail.outbound = false;
    let email = msg["sender_id"].as_str().unwrap_or("").to_string();
    mail.to = msg["email_reply_to"][0]["email"]
        .as_str()
        .unwrap_or(&email)
        .to_string();
    let name = msg["email_from"][0]["name"]
        .as_str()
        .filter(|name| !name.is_empty())
        .unwrap_or(&email)
        .to_string();
    msg["from_me"] = json!(false);
    msg["sender_name"] = json!(name);
    msg["email_self_spoof"] = json!(true);
}

#[cfg(test)]
type FakeSmtp = Box<dyn FnMut(&[String], &[u8]) -> Result<()>>;

#[cfg(test)]
type FakeHttp = std::rc::Rc<dyn Fn(send::HttpRequest) -> Result<send::HttpResponse>>;

#[derive(Default)]
struct Session {
    last_since: Option<chrono::NaiveDate>,
    account: String,
    c: Value,
    files_dir: PathBuf,
    gmail_history: Option<String>,
    index: Index,
    routes: Routes,
    saved: Option<SavedSession>,
    state: Persisted,
    last_facts: HashMap<String, Value>,
    last_folders: Option<String>,
    folders: Vec<Value>,
    entries: Vec<Entry>,
    token: String,
    expires: Option<Instant>,
    connected: bool,
    initial_sync: bool,
    force_full: bool,
    #[cfg(test)]
    fake: Option<Box<dyn FnMut() -> Provider>>,
    #[cfg(test)]
    fake_smtp: Option<FakeSmtp>,
    #[cfg(test)]
    fake_http: Option<FakeHttp>,
    #[cfg(test)]
    fake_parallel: Option<fetch::Connect>,
    /// The IMAP connection, kept between operations.
    conn: Option<Provider>,
    /// The server reported a change while IDLE.
    woken: bool,
    saved_digest: std::cell::Cell<u64>,
    saved_at: std::cell::Cell<Option<Instant>>,
    /// There are changes the last saved snapshot does not have.
    dirty: bool,
    /// The core keeps a send journal, so a send needs no snapshot.
    journal: bool,
    #[cfg(test)]
    fake_watch: Option<watch::Connect>,
}

/// A sync pass stopped because the account is being disconnected or its window changed.
#[derive(Debug)]
struct Interrupted;
impl std::fmt::Display for Interrupted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Email sync interrupted")
    }
}
impl std::error::Error for Interrupted {}

/// Message-ID -> the ids already in use for it, with what each mail looked like.
type Known = HashMap<String, Vec<Mail>>;

impl Session {
    fn provider(&mut self) -> Result<Provider> {
        if let Some(Provider::Imap(mut i)) = self.conn.take() {
            // A connection that died while idle answers nothing: do not wait long for it.
            let _ = i.client.stream.set_read_timeout(Some(Duration::from_secs(15)));
            let alive = io_imap::client::ImapClient::noop(&mut i.client).is_ok();
            let _ = i.client.stream.set_read_timeout(Some(Duration::from_secs(120)));
            if alive {
                return Ok(Provider::Imap(i));
            }
        }
        #[cfg(test)]
        if let Some(fake) = self.fake.as_mut() {
            return Ok(fake());
        }
        if matches!(field(&self.c, "provider"), "gmail" | "graph") && self.expires.is_none_or(|at| Instant::now() >= at)
        {
            let google = self.c["provider"] == "gmail";
            let url = if google {
                "https://oauth2.googleapis.com/token"
            } else {
                "https://login.microsoftonline.com/common/oauth2/v2.0/token"
            };
            let mut form = vec![
                ("grant_type", "refresh_token"),
                ("refresh_token", field(&self.c, "refresh_token")),
                ("client_id", field(&self.c, "client_id")),
            ];
            if google {
                form.push(("client_secret", field(&self.c, "client_secret")))
            }
            let r: Value = reqwest::blocking::Client::new()
                .post(url)
                .timeout(Duration::from_secs(30))
                .form(&form)
                .send()?
                .json()?;
            self.token = r["access_token"]
                .as_str()
                .ok_or(provider::SignInRefused("Email authorization expired. Sign in again."))?
                .into();
            self.expires = Some(
                Instant::now()
                    + Duration::from_secs(
                        r["expires_in"].as_u64().unwrap_or(3600).saturating_sub(120),
                    ),
            );
            if let Some(t) = r["refresh_token"].as_str() {
                self.c["refresh_token"] = json!(t);
                emit(json!({"type":"mail_token","account_id":self.account,"refresh_token":t}));
            }
        }
        Provider::connect(&self.c, &self.token)
    }

    /// Call after a successful operation; a failed one drops the connection.
    fn keep(&mut self, provider: Provider) {
        if let Provider::Imap(_) = provider {
            self.conn = Some(provider);
        }
    }

    fn http(&self) -> Box<send::Http<'static>> {
        #[cfg(test)]
        if let Some(fake) = self.fake_http.clone() {
            return Box::new(move |request| fake(request));
        }
        Box::new(send::http)
    }

    /// How the IDLE watcher connects.
    fn watch_connector(&self) -> watch::Connect {
        #[cfg(test)]
        if let Some(fake) = self.fake_watch.clone() {
            return fake;
        }
        let c = self.c.clone();
        Arc::new(move || Provider::connect(&c, ""))
    }

    /// How fetch threads connect. IMAP stays on its one connection.
    fn connector(&self) -> Option<fetch::Connect> {
        #[cfg(test)]
        if self.fake.is_some() {
            return self.fake_parallel.clone();
        }
        if !matches!(field(&self.c, "provider"), "gmail" | "graph") {
            return None;
        }
        let (c, token) = (self.c.clone(), self.token.clone());
        Some(Arc::new(move || Provider::connect(&c, &token)))
    }

    fn avatar_data(&self) -> Option<String> {
        if !matches!(field(&self.c, "provider"), "gmail" | "graph") {
            return None;
        }
        provider::account_avatar(&self.c, &self.token)
    }

    /// The account address and the user's aliases.
    fn own_addresses(&self) -> Vec<String> {
        let mut own = vec![field(&self.c, "email").to_string()];
        if let Some(aliases) = self.c["aliases"].as_array() {
            own.extend(
                aliases
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|a| a.trim().to_string()),
            );
        }
        own.retain(|a| !a.is_empty());
        own
    }

    fn known_mail(&self) -> Known {
        let mut known = Known::new();
        for mail in self.index.values().chain(&self.state.gone) {
            known
                .entry(mail.message_id().to_string())
                .or_default()
                .push(mail.clone());
        }
        known
    }

    fn filed_as_sent(&self, raw: &[u8], e: &Entry) -> bool {
        has_role(&e.folders, &self.folders, &["sent", "drafts", "outbox"])
            || !identity::was_delivered(raw)
    }

    /// A listing fetch leaves attachment bytes out, and a mail that claims to be one Shuttle
    /// sent is only believed when those are the same too.
    fn whole_if_claimed(&self, provider: &mut Provider, e: &Entry, raw: Vec<u8>) -> Result<Vec<u8>> {
        let marker = mime::SIZE_HEADER.as_bytes();
        if self.routes.sent.is_empty() || !raw.windows(marker.len()).any(|w| w == marker) {
            return Ok(raw);
        }
        let claimed = parse_as(&raw, &self.own_addresses(), e).is_ok_and(|(mail, ..)| {
            mail.outbound && self.routes.sent.contains_key(&mail.id)
        });
        if claimed && !self.filed_as_sent(&raw, e) {
            provider.raw(e)
        } else {
            Ok(raw)
        }
    }

    /// Parse a fetched message, give it an id no other mail uses, decide its direction and
    /// thread, and remember it in `known`.
    fn read_mail(
        &mut self,
        raw: &[u8],
        e: &Entry,
        known: &mut Known,
        threads: &mut HashMap<String, String>,
    ) -> Result<(Mail, Value, Vec<MailFile>)> {
        let (mut mail, mut msg, files) = parse_as(raw, &self.own_addresses(), e)?;
        identity::distrust_auth(&self.c, raw, &mut msg);
        let evidence = identity::Evidence {
            filed_as_sent: self.filed_as_sent(raw, e),
            dmarc_pass: msg["email_auth"]["dmarc"] == "pass",
            dmarc_fail: msg["email_auth"]["dmarc"] == "fail",
        };
        let mid = std::mem::take(&mut mail.mid);
        let sent = self.routes.sent.get(&mid);
        let copy = sent.is_some_and(|s| identity::copy_of_sent(s, &mail, evidence));
        let same = known.get(&mid).and_then(|seen| {
            seen.iter()
                .find(|k| identity::same_mail(k, &mail, evidence))
        });
        let id = if copy {
            mid.clone()
        } else if let Some(same) = same {
            same.id.clone()
        } else if sent.is_some() || known.contains_key(&mid) {
            identity::suffixed_id(&mid, mail.fp.as_ref())
        } else {
            mid.clone()
        };
        let known_sent = copy
            || (id == mid && sent.is_some())
            || same.is_some_and(|known| known.outbound);
        if mail.outbound && !evidence.filed_as_sent && !known_sent && !evidence.dmarc_pass {
            demote_to_inbound(&mut mail, &mut msg);
        }
        let reused = id != mid;
        if reused {
            if mail.root == mid {
                mail.root.clone_from(&id);
                mail.chat = format!("mail:{id}");
            }
            msg["id"] = json!(id);
        }
        mail.id = id;
        if reused {
            mail.mid.clone_from(&mid);
        }
        if let Some(thread) = &e.thread {
            mail.chat = format!("mail:{thread}");
        } else if let Some(chat) = mail
            .refs
            .iter()
            .rev()
            .find_map(|id| threads.get(id))
            .cloned()
        {
            mail.chat = chat;
        }
        self.routes.resolve(&mut mail);
        if !reused {
            threads.insert(mid.clone(), mail.chat.clone());
        }
        known.entry(mid).or_default().push(mail.clone());
        Ok((mail, msg, files))
    }

    /// Message-ID -> chat, for mail that only carries References.
    fn thread_map(&self) -> HashMap<String, String> {
        let mut threads = HashMap::new();
        for m in self.index.values().chain(self.routes.sent.values()) {
            if m.id == m.message_id() {
                threads.insert(m.id.clone(), m.chat.clone());
            }
        }
        for m in self.index.values() {
            threads
                .entry(m.message_id().to_string())
                .or_insert_with(|| m.chat.clone());
        }
        threads
    }

    fn publish(&self, mail: &Mail, msg: &Value, files: &[MailFile], history: bool) {
        event(
            &self.account,
            "conversation.updated",
            json!({
                "remote_id":mail.chat,
                "title":thread_subject(&mail.subject),
                "conversation_type":"direct",
                "history":history,
                "retitle":true
            }),
        );
        let kind = if mail.outbound {
            "message.sent"
        } else {
            "message.received"
        };
        event(
            &self.account,
            kind,
            json!({"conversation_id":mail.chat,"history":history,"message":msg}),
        );
        let part_ts = chrono::DateTime::from_timestamp(mail.date.saturating_sub(1), 0)
            .unwrap_or_else(chrono::Utc::now)
            .to_rfc3339();
        for f in files {
            let part = json!({
                "id": format!("{}:file:{}", mail.id, f.index),
                "text": f.filename,
                "filename": f.filename,
                "mime": f.mime,
                "size": f.size,
                "media_type": "document",
                "sender_id": msg["sender_id"],
                "sender_name": msg["sender_name"],
                "timestamp": part_ts,
                "from_me": mail.outbound,
                "email_attachment_of": mail.id,
                "email_attachment_index": f.index,
            });
            event(
                &self.account,
                kind,
                json!({"conversation_id":mail.chat,"history":true,"message":part}),
            );
        }
    }

    /// Answer requests that cannot wait for a long listing to finish.
    fn pulse(&mut self, rx: &mpsc::Receiver<Value>, backlog: &mut VecDeque<Value>) -> Result<()> {
        while let Ok(r) = rx.try_recv() {
            self.meanwhile(r, backlog)?;
        }
        Ok(())
    }

    fn meanwhile(&mut self, r: Value, backlog: &mut VecDeque<Value>) -> Result<()> {
        match field(&r, "type") {
            "send_message" | "send_attachment" | "respond_invite" | "download_media" => {
                self.handle(&r);
            }
            "set_mail_window" if self.same_window(&r) => {}
            "disconnect" | "set_mail_window" => {
                backlog.push_front(r);
                return Err(Interrupted.into());
            }
            "sync_history" => self.wake(&r),
            _ => {
                fetch::command_waiting(true);
                backlog.push_back(r)
            }
        }
        Ok(())
    }

    /// Between message fetches any request can run: the listing is already in place.
    fn drain(&mut self, rx: &mpsc::Receiver<Value>, backlog: &mut VecDeque<Value>) -> Result<usize> {
        let mut handled = 0;
        fetch::command_waiting(false);
        backlog.extend(rx.try_iter());
        while let Some(r) = backlog.pop_front() {
            match field(&r, "type") {
                "set_mail_window" if self.same_window(&r) => {}
                "disconnect" | "set_mail_window" => {
                    backlog.push_front(r);
                    return Err(Interrupted.into());
                }
                "sync_history" => self.wake(&r),
                _ => {
                    handled += 1;
                    self.handle(&r);
                }
            }
        }
        Ok(handled)
    }

    fn same_window(&self, r: &Value) -> bool {
        r["months"].as_u64().unwrap_or(0) == self.c["sync_months"].as_u64().unwrap_or(0)
    }

    /// The IDLE watcher names the folder that changed.
    fn wake(&mut self, r: &Value) {
        self.woken |= r["folder"].is_string();
    }

    /// Run one request and report its failure.
    fn handle(&mut self, req: &Value) -> bool {
        let Err(e) = self.request(req) else { return true };
        self.report(req, &e);
        false
    }

    fn report(&self, req: &Value, e: &anyhow::Error) {
        if req["type"] == "download_media" {
            event(
                &self.account,
                "media.downloaded",
                json!({"conversation_id":req["conversation_id"],"message_id":req["message_id"],"error":e.to_string()}),
            );
            return;
        }
        let mut error = json!({"type":"error","account_id":self.account,"request_id":req["request_id"],"message":e.to_string()});
        if let Some(failure) = e.downcast_ref::<send::SendError>() {
            error["code"] = json!(failure.code);
        }
        emit(error);
    }

    fn restore(&mut self, address: &str) {
        let Some(saved) = self.saved.take() else {
            return;
        };
        if saved.provider != field(&self.c, "provider") || !saved.email.eq_ignore_ascii_case(address)
        {
            return;
        }
        self.index = saved.index;
        self.routes = saved.routes;
        self.gmail_history = saved.gmail_history;
        self.last_since = saved
            .last_since
            .and_then(|s| chrono::NaiveDate::parse_from_str(&s, "%Y-%m-%d").ok());
        // Sends recorded before this pass must survive the restore.
        let sends = std::mem::take(&mut self.state.sends);
        self.state = saved.state;
        for record in sends {
            let delivered = |r: &send::SendRecord| r.request_id == record.request_id && r.sent;
            if !record.sent && self.state.sends.iter().any(delivered) {
                continue;
            }
            self.state.sends.retain(|r| r.request_id != record.request_id);
            self.state.sends.push(record);
        }
        self.entries = std::mem::take(&mut self.state.entries);
        // Cursors are only good together with the listing they continue from.
        if self.entries.is_empty() {
            self.state.graph.links.clear();
            self.state.imap.clear();
            self.gmail_history = None;
        }
    }

    fn retry_due(&self) -> bool {
        let now = chrono::Utc::now().timestamp();
        self.state
            .failed
            .values()
            .any(|f| f.attempts < MAX_ATTEMPTS && f.retry_at <= now)
    }

    /// Mail outside the window that search brought in is not in a fresh listing.
    fn keep_found(
        &mut self,
        provider: &mut Provider,
        entries: &mut Vec<Entry>,
        rx: &mpsc::Receiver<Value>,
        backlog: &mut VecDeque<Value>,
    ) -> Result<()> {
        let listed: HashSet<&str> = entries.iter().map(|e| e.key.as_str()).collect();
        let missing: Vec<Entry> = self
            .state
            .found
            .iter()
            .filter(|e| !listed.contains(e.key.as_str()))
            .cloned()
            .collect();
        if missing.is_empty() {
            return Ok(());
        }
        let kept = match provider {
            Provider::Imap(i) => imap::present(i, &missing)?,
            Provider::Gmail(_) => {
                let mut kept = Vec::new();
                for e in &missing {
                    let mut pulse = || self.pulse(rx, backlog);
                    kept.extend(fetch::listing(&mut pulse, || provider.gmail_entry(&e.key))?);
                }
                kept
            }
            // Graph never drops them from a delta listing.
            Provider::Graph(_) => return Ok(()),
        };
        let gone: HashSet<&str> = missing
            .iter()
            .map(|e| e.key.as_str())
            .filter(|key| !kept.iter().any(|k| k.key == *key))
            .collect();
        self.state.found.retain(|e| !gone.contains(e.key.as_str()));
        entries.extend(kept);
        Ok(())
    }

    fn sync(&mut self, rx: &mpsc::Receiver<Value>, backlog: &mut VecDeque<Value>) -> Result<()> {
        fetch::command_waiting(!backlog.is_empty());
        let mut provider = self.provider()?;
        let first = !self.connected;
        let mut held = VecDeque::new();
        if first {
            let c = self.c.clone();
            // The send ledger is not loaded yet: hold every request until it is.
            let mut hold = || {
                held.extend(rx.try_iter());
                if held.iter().any(|r: &Value| r["type"] == "disconnect") {
                    return Err(Interrupted.into());
                }
                Ok(())
            };
            let address = match fetch::listing(&mut hold, || provider.identity(&c)) {
                Ok(address) => address,
                Err(error) => {
                    backlog.append(&mut held);
                    return Err(error);
                }
            };
            self.restore(&address);
            self.adopt_journal();
            self.c["email"] = json!(address);
            emit(
                json!({"type":"status","account_id":self.account,"status":"connected","identity":address}),
            );
            event(
                &self.account,
                "account.connected",
                json!({"identity":address}),
            );
            self.connected = true;
            if let Some(avatar) = self.avatar_data() {
                event(&self.account, "account.avatar", json!({"avatar_data":avatar}));
            }
            while let Some(r) = held.pop_front() {
                if let Err(error) = self.meanwhile(r, backlog) {
                    backlog.append(&mut held);
                    return Err(error);
                }
            }
        }
        let history = if let Provider::Gmail(g) = &mut provider {
            let mut pulse = || self.pulse(rx, backlog);
            fetch::listing(&mut pulse, || g.profile_get())?.response.history_id
        } else {
            None
        };
        let months = self.c["sync_months"].as_u64().unwrap_or(0);
        let since = sync_since(chrono::Utc::now().date_naive(), months.try_into()?)?;
        if std::mem::take(&mut self.woken) {
            for (path, folder) in &mut self.state.imap {
                if path.eq_ignore_ascii_case("INBOX") {
                    folder.checked = 0;
                }
            }
        }
        if history.is_some()
            && history == self.gmail_history
            && !self.window_moved(since, months)
            && !self.initial_sync
            && !self.force_full
            && !self.retry_due()
        {
            if self.dirty {
                self.save_later()?;
            }
            self.keep(provider);
            return Ok(());
        }
        // Requests handled while this pass runs may ask for another full one.
        let force_full = std::mem::take(&mut self.force_full);
        let pass = self.pass(provider, first, force_full, since, history, months, rx, backlog);
        if pass.is_err() {
            self.force_full |= force_full;
        }
        pass
    }

    fn window_moved(&self, since: Option<chrono::NaiveDate>, months: u64) -> bool {
        self.state.months != months
            || match (since, self.last_since) {
                (Some(since), Some(listed)) => {
                    since < listed || (since - listed).num_days() > RELIST_DAYS
                }
                (since, listed) => since != listed,
            }
    }

    #[allow(clippy::too_many_arguments)]
    fn pass(
        &mut self,
        mut provider: Provider,
        first: bool,
        force_full: bool,
        since: Option<chrono::NaiveDate>,
        history: Option<String>,
        months: u64,
        rx: &mpsc::Receiver<Value>,
        backlog: &mut VecDeque<Value>,
    ) -> Result<()> {
        // Sends made while listing need the previous entries, so hand out copies.
        let previous = self.entries.clone();
        let mut gmail_history = None;
        let mut graph_state = self.state.graph.clone();
        let mut imap_state = self.state.imap.clone();
        let mut listed_all = false;
        let gmail = matches!(provider, Provider::Gmail(_));
        let started = Instant::now();
        let mailbox = {
            let cursor = self.gmail_history.clone();
            let full = force_full || previous.is_empty() || self.window_moved(since, months);
            let mut pulse = || self.pulse(rx, backlog);
            if let Provider::Graph(g) = &mut provider {
                if graph_state.months != months {
                    graph_state.links.clear();
                    graph_state.months = months;
                }
                listed_all = full;
                graph::sync(g, since, &mut graph_state, &previous, &mut pulse)?
            } else {
                let incremental = if full {
                    None
                } else {
                    match provider.incremental(
                        since,
                        cursor.as_deref(),
                        &previous,
                        &mut imap_state,
                        &mut pulse,
                    ) {
                        Ok(result) => result,
                        // Listing the whole mailbox again would only add to the trouble;
                        // Gmail says itself when its history is too old.
                        Err(error) if gmail || error.is::<Interrupted>() => return Err(error),
                        Err(_) => None,
                    }
                };
                match incremental {
                    Some(result) => {
                        gmail_history = result.gmail_history;
                        result.mailbox
                    }
                    None => {
                        listed_all = true;
                        provider.snapshot(since, &mut imap_state, &mut pulse)?
                    }
                }
            }
        };
        let mut entries = mailbox.entries;
        self.keep_found(&mut provider, &mut entries, rx, backlog)?;
        // Cursors move only together with the listing they belong to.
        self.state.graph = graph_state;
        self.state.imap = imap_state;
        if listed_all {
            self.last_since = since;
            self.state.months = months;
        }
        if field(&self.c, "provider") == "gmail" {
            self.gmail_history = gmail_history.or(history).or(self.gmail_history.take());
        }
        let folders = mailbox.folders;
        self.folders = folders.clone();
        let folders_key = Value::Array(folders.clone()).to_string();
        let folders_updated = self.last_folders.as_deref() != Some(folders_key.as_str());
        if folders_updated {
            self.last_folders = Some(folders_key);
            event(
                &self.account,
                "mail.folders",
                json!({"folders": folders}),
            );
        }
        let listed: HashSet<&str> = entries.iter().map(|e| e.key.as_str()).collect();
        let mut known = self.known_mail();
        let mut removed = Vec::new();
        let gone = &mut self.state.gone;
        self.index.retain(|key, mail| {
            let keep = listed.contains(key.as_str());
            if !keep {
                removed.push(mail.chat.clone());
                gone.push(mail.clone());
            }
            keep
        });
        let excess = gone.len().saturating_sub(MAX_GONE);
        gone.drain(..excess);
        self.state.failed.retain(|key, _| listed.contains(key.as_str()));
        let mut changed = !removed.is_empty() || folders_updated;
        let mut todo: Vec<Entry> = entries
            .iter()
            .filter(|e| !self.index.contains_key(&e.key))
            .cloned()
            .collect();
        newest_first(&mut todo, &self.folders);
        let flagged = !same_entries(&previous, &entries);
        let relisted = !same_messages(&previous, &entries);
        self.entries = entries;
        let mut present: HashSet<String> = self.entries.iter().map(|e| e.key.clone()).collect();
        let mut fetched_any = false;
        let mut threads = self.thread_map();
        let mut count = 0;
        let mut stopped = None;
        let mut prefetch = self
            .connector()
            .filter(|_| todo.len() > 1)
            .map(fetch::Prefetch::new);
        for (at, e) in todo.iter().enumerate() {
            ensure!(active(), "Disconnected");
            if self.drain(rx, backlog)? > 0 {
                present = self.entries.iter().map(|e| e.key.clone()).collect();
            }
            if self.index.contains_key(&e.key) || !present.contains(&e.key) {
                continue;
            }
            let now = chrono::Utc::now().timestamp();
            let failure = self.state.failed.get(&e.key).cloned();
            if failure
                .as_ref()
                .is_some_and(|f| f.attempts >= MAX_ATTEMPTS || f.retry_at > now)
            {
                continue;
            }
            let is_old = failure.as_ref().map(|f| f.history).unwrap_or_else(|| {
                self.initial_sync || e.read || !has_role(&e.folders, &self.folders, &["inbox"])
            });
            let mut failure = failure.unwrap_or(Failure {
                history: is_old,
                ..Default::default()
            });
            if let Some(prefetch) = prefetch.as_mut() {
                for next in todo[at..].iter().take(prefetch.ahead()) {
                    if !self.index.contains_key(&next.key)
                        && !self.state.failed.contains_key(&next.key)
                    {
                        prefetch.queue(next);
                    }
                }
            }
            let mut handled = 0;
            let ready = match prefetch.as_mut() {
                Some(p) => p.take(&e.key, &mut || {
                    handled += self.drain(rx, backlog)?;
                    Ok(())
                })?,
                None => None,
            };
            if handled > 0 {
                present = self.entries.iter().map(|e| e.key.clone()).collect();
                if self.index.contains_key(&e.key) || !present.contains(&e.key) {
                    continue;
                }
            }
            let fetched = ready.unwrap_or_else(|| {
                let mut pulse = || self.pulse(rx, backlog);
                fetch::listing(&mut pulse, || provider.listing_raw(e))
            });
            // A send or disconnect can end the wait for a busy service.
            if fetched.as_ref().is_err_and(|error| error.is::<Interrupted>()) {
                return Err(Interrupted.into());
            }
            let fetched = fetched.and_then(|raw| self.whole_if_claimed(&mut provider, e, raw));
            let read = match fetched {
                Ok(raw) => {
                    if is_own_draft(&e.folders, &self.folders, &raw) {
                        // Keep the provider entry known (so it is not fetched every poll) without
                        // emitting it as a separate conversation. Deleting or sending the draft
                        // removes it.
                        self.read_mail(&raw, e, &mut known, &mut threads)
                            .map(|(mail, _, _)| (mail, None))
                    } else {
                        self.read_mail(&raw, e, &mut known, &mut threads)
                            .map(|(mail, msg, files)| (mail, Some((msg, files))))
                    }
                }
                Err(error) => {
                    if provider::is_connection_error(&error) {
                        failure.stalls += 1;
                        if provider::is_throttle_or_auth(&error) || failure.stalls < MAX_STALLS {
                            self.state.failed.insert(e.key.clone(), failure);
                            stopped = Some(error);
                            break;
                        }
                        // The same message broke the session again and again: set it aside,
                        // and reconnect on the next poll.
                        stopped = Some(error);
                    }
                    Err(anyhow::anyhow!("Message could not be fetched"))
                }
            };
            match read {
                Ok((mail, content)) => {
                    self.state.failed.remove(&e.key);
                    if let Some((msg, files)) = content {
                        self.publish(&mail, &msg, &files, is_old);
                        count += 1;
                    }
                    self.index.insert(e.key.clone(), mail);
                    changed = true;
                    fetched_any = true;
                    if count == 250 {
                        count = 0;
                        event(&self.account, "inbox.catchup", json!({}));
                    }
                    let saved = self.saved_at.get().map_or(started, |at| at.max(started));
                    if saved.elapsed() >= SAVE_EVERY {
                        self.save()?;
                    }
                }
                Err(_) => {
                    failure.stalls = 0;
                    failure.attempts += 1;
                    failure.retry_at = now + 60 * 4i64.pow(failure.attempts - 1);
                    self.state.failed.insert(e.key.clone(), failure);
                    changed = true;
                    fetched_any = true;
                }
            }
            if stopped.is_some() {
                break;
            }
        }
        if stopped.is_none() {
            self.drain(rx, backlog)?;
            self.initial_sync = false;
        }
        let cursors_due = self
            .saved_at
            .get()
            .is_none_or(|at| at.elapsed() >= SAVE_CURSORS);
        if !removed.is_empty() || fetched_any || relisted || stopped.is_some() || cursors_due {
            self.save()?;
        } else if flagged || self.dirty {
            self.save_later()?;
        }
        self.facts(removed);
        if first || changed {
            event(&self.account, "history.sync.completed", json!({}));
        }
        match stopped {
            Some(error) => Err(error),
            None => {
                self.keep(provider);
                Ok(())
            }
        }
    }

    fn save(&mut self) -> Result<()> {
        // The listing is saved with the state it belongs to, without copying either.
        std::mem::swap(&mut self.state.entries, &mut self.entries);
        let data = serde_json::to_vec(&SnapshotData {
            version: SNAPSHOT_VERSION,
            provider: field(&self.c, "provider").to_string(),
            email: field(&self.c, "email").to_string(),
            index: &self.index,
            routes: &self.routes,
            gmail_history: self.gmail_history.clone(),
            last_since: self.last_since.map(|d| d.to_string()),
            state: &self.state,
        });
        std::mem::swap(&mut self.state.entries, &mut self.entries);
        let data = data?;
        self.saved_at.set(Some(Instant::now()));
        self.dirty = false;
        let digest = identity::hash(&data);
        if self.saved_digest.replace(digest) != digest {
            emit(
                json!({"type":"session_save","account_id":self.account,"data_base64":STANDARD.encode(data)}),
            );
        }
        Ok(())
    }

    /// Save a change that can wait: losing it only means reading it from the server again.
    fn save_later(&mut self) -> Result<()> {
        self.dirty = true;
        if self.saved_at.get().is_none_or(|at| at.elapsed() >= SAVE_EVERY) {
            self.save()?;
        }
        Ok(())
    }

    /// Write down what was or may have been sent, before and after each transmission.
    fn record_send(&mut self) -> Result<()> {
        if !self.journal {
            return self.save();
        }
        self.dirty = true;
        let mut records = self.state.sends.clone();
        for record in records.iter_mut().rev().take(JOURNAL_MAILS) {
            record.mail = self.routes.sent.get(&record.message_id).cloned();
        }
        let mut data = serde_json::to_vec(&records)?;
        if data.len() > JOURNAL_BYTES {
            records.iter_mut().for_each(|record| record.mail = None);
            data = serde_json::to_vec(&records)?;
        }
        emit(
            json!({"type":"send_journal","account_id":self.account,"data_base64":STANDARD.encode(data)}),
        );
        Ok(())
    }

    /// The journal also remembers what the sent mail looked like, for its Sent copy.
    fn adopt_journal(&mut self) {
        for record in &mut self.state.sends {
            if let Some(mail) = record.mail.take() {
                self.routes.sent.entry(record.message_id.clone()).or_insert(mail);
            }
        }
    }

    fn facts(&mut self, removed: Vec<String>) {
        let mut chats = HashMap::<
            &str,
            (
                std::collections::BTreeSet<&str>,
                std::collections::HashSet<&str>,
            ),
        >::new();
        for chat in &removed {
            chats.entry(chat).or_default();
        }
        for e in &self.entries {
            if let Some(m) = self.index.get(&e.key) {
                let (folders, unread) = chats.entry(&m.chat).or_default();
                folders.extend(e.folders.iter().map(String::as_str));
                if !m.outbound && !e.read {
                    unread.insert(&m.id);
                }
            }
        }
        for (chat, (folders, unread)) in chats {
            let state = json!({"remote_id":chat,"folders":folders,"unread":unread.len()});
            if self.last_facts.get(chat) != Some(&state) {
                self.last_facts.insert(chat.to_string(), state.clone());
                event(&self.account, "mail.state", state);
            }
        }
    }
    fn apply_mail_membership(
        entry: &mut Entry,
        action: &str,
        folder: Option<&str>,
        folders: &[Value],
        c: &Value,
    ) {
        let provider = field(c, "provider");
        let role = |r: &str| -> Option<String> { folder_id(folders, r) };
        let push_once = |list: &mut Vec<String>, value: &str| {
            if !value.is_empty() && !list.iter().any(|f| f == value) {
                list.push(value.to_string());
            }
        };
        let remove = |list: &mut Vec<String>, value: &str| {
            if !value.is_empty() {
                list.retain(|f| f != value);
            }
        };
        match action {
            "read" => {
                entry.read = true;
                return;
            }
            "unread" => {
                entry.read = false;
                return;
            }
            "star" => {
                if provider == "imap" {
                    push_once(&mut entry.folders, "__starred__");
                } else if let Some(id) = role("starred") {
                    push_once(&mut entry.folders, &id);
                } else {
                    push_once(&mut entry.folders, "__starred__");
                }
                return;
            }
            "unstar" => {
                remove(&mut entry.folders, "__starred__");
                if provider != "imap" {
                    if let Some(id) = role("starred") {
                        remove(&mut entry.folders, &id);
                    }
                }
                return;
            }
            _ => {}
        }
        match provider {
            "gmail" => {
                let inbox = "INBOX";
                let trash = "TRASH";
                let spam = "SPAM";
                let all = "__all__";
                match action {
                    "archive" => {
                        remove(&mut entry.folders, inbox);
                        remove(&mut entry.folders, spam);
                        remove(&mut entry.folders, trash);
                        push_once(&mut entry.folders, all);
                    }
                    "trash" => {
                        remove(&mut entry.folders, inbox);
                        remove(&mut entry.folders, spam);
                        remove(&mut entry.folders, all);
                        remove(&mut entry.folders, "__archive__");
                        push_once(&mut entry.folders, trash);
                    }
                    "spam" => {
                        remove(&mut entry.folders, inbox);
                        remove(&mut entry.folders, trash);
                        remove(&mut entry.folders, all);
                        remove(&mut entry.folders, "__archive__");
                        push_once(&mut entry.folders, spam);
                    }
                    "move" => {
                        let dest = folder.unwrap_or("");
                        if dest == "__archive__" {
                            Self::apply_mail_membership(entry, "archive", None, folders, c);
                            return;
                        }
                        if dest == inbox {
                            remove(&mut entry.folders, spam);
                            remove(&mut entry.folders, trash);
                            push_once(&mut entry.folders, inbox);
                        } else if dest == spam {
                            remove(&mut entry.folders, inbox);
                            remove(&mut entry.folders, trash);
                            remove(&mut entry.folders, all);
                            push_once(&mut entry.folders, spam);
                        } else if dest == trash {
                            remove(&mut entry.folders, inbox);
                            remove(&mut entry.folders, spam);
                            remove(&mut entry.folders, all);
                            push_once(&mut entry.folders, trash);
                        } else {
                            remove(&mut entry.folders, inbox);
                            remove(&mut entry.folders, spam);
                            remove(&mut entry.folders, trash);
                            push_once(&mut entry.folders, dest);
                        }
                    }
                    "add_label" => {
                        if let Some(dest) = folder {
                            push_once(&mut entry.folders, dest);
                        }
                    }
                    "remove_label" => {
                        if let Some(dest) = folder {
                            remove(&mut entry.folders, dest);
                        }
                    }
                    _ => {}
                }
                // Gmail's Archive is derived from the absence of inbox/sent/draft/spam/trash.
                let special = entry.folders.iter().any(|f| {
                    matches!(f.as_str(), "INBOX" | "SENT" | "DRAFT" | "SPAM" | "TRASH")
                });
                if entry.folders.iter().any(|f| f == "__all__") && !special {
                    push_once(&mut entry.folders, "__archive__");
                } else {
                    remove(&mut entry.folders, "__archive__");
                }
            }
            "graph" => {
                let dest = match action {
                    "archive" => role("archive")
                        .filter(|id| !id.starts_with("__"))
                        .unwrap_or_else(|| "__archive__".to_string()),
                    "trash" => role("trash").unwrap_or_else(|| "__trash__".to_string()),
                    "spam" => role("spam").unwrap_or_else(|| "__spam__".to_string()),
                    "move" => folder.unwrap_or("").to_string(),
                    _ => {
                        if let Some(dest) = folder {
                            dest.to_string()
                        } else {
                            return;
                        }
                    }
                };
                let dest_role = folders
                    .iter()
                    .find(|f| f.get("id").and_then(Value::as_str) == Some(dest.as_str()))
                    .and_then(|f| f.get("role").and_then(Value::as_str))
                    .unwrap_or("");
                let mut list = vec![dest.clone()];
                if entry.folders.iter().any(|f| f == "__starred__") {
                    list.push("__starred__".to_string());
                }
                let hidden = matches!(dest_role, "spam" | "trash")
                    || matches!(dest.as_str(), "__spam__" | "__trash__");
                if !hidden {
                    push_once(&mut list, "__all__");
                    let special = matches!(
                        dest_role,
                        "inbox" | "sent" | "drafts" | "outbox" | "archive"
                    ) || dest == "__archive__";
                    if !special && folder_id(folders, "archive").is_some_and(|id| id == "__archive__") {
                        push_once(&mut list, "__archive__");
                    }
                }
                entry.folders = list;
            }
            _ => {
                // IMAP
                let dest = match action {
                    "archive" => role("archive")
                        .filter(|id| !id.starts_with("__"))
                        .unwrap_or_default(),
                    "trash" => role("trash").filter(|id| !id.starts_with("__")).unwrap_or_default(),
                    "spam" => role("spam").filter(|id| !id.starts_with("__")).unwrap_or_default(),
                    "move" => folder.unwrap_or("").to_string(),
                    _ => String::new(),
                };
                if dest.is_empty() {
                    return;
                }
                let starred = entry.folders.iter().any(|f| f == "__starred__");
                let mut list = vec![dest.clone()];
                if starred {
                    list.push("__starred__".to_string());
                }
                let dest_role = folders
                    .iter()
                    .find(|f| f.get("id").and_then(Value::as_str) == Some(dest.as_str()))
                    .and_then(|f| f.get("role").and_then(Value::as_str))
                    .unwrap_or("");
                if dest_role != "spam" && dest_role != "trash" {
                    if let Some(all) = role("all") {
                        push_once(&mut list, &all);
                    }
                }
                entry.folders = list;
            }
        }
    }

    /// The provider entry for a message id: the one in this chat, preferably the inbox copy.
    fn find_entry(&self, id: &str, chat: &str) -> Option<usize> {
        self.entries
            .iter()
            .enumerate()
            .filter_map(|(at, e)| {
                let mail = self.index.get(&e.key).filter(|m| m.id == id)?;
                let rank = (
                    mail.chat != chat,
                    !has_role(&e.folders, &self.folders, &["inbox"]),
                );
                Some((rank, at))
            })
            .min()
            .map(|(_, at)| at)
    }

    fn mail_action(&mut self, r: &Value) -> Result<()> {
        let target = field(r, "message_id");
        let action = field(r, "action");
        let folder = r
            .get("folder_id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty());
        ensure!(!target.is_empty() && !action.is_empty(), "Missing mail action");
        let index = self
            .find_entry(target, field(r, "conversation_id"))
            .context("That message is no longer available")?;
        let old = self.entries[index].clone();
        let chat = self
            .index
            .get(&old.key)
            .map(|m| m.chat.clone())
            .unwrap_or_default();
        let mut provider = self.provider()?;
        let outcome = provider.mail_action(&old, action, folder, &self.folders)?;
        if outcome.removed {
            self.entries.remove(index);
            if let Some(mail) = self.index.remove(&old.key) {
                self.state.gone.push(mail);
            }
            self.state.found.retain(|e| e.key != old.key);
            // Another copy of the same mail keeps the message.
            if !chat.is_empty() && self.find_entry(target, &chat).is_none() {
                event(
                    &self.account,
                    "message.changed",
                    json!({
                        "remote_id": chat,
                        "message_id": target,
                        "change": {"kind": "deleted_for_me"}
                    }),
                );
            }
            self.keep(provider);
            self.facts(if chat.is_empty() { Vec::new() } else { vec![chat] });
            self.save()?;
            return Ok(());
        }
        let mut entry = old.clone();
        if let Some(new_key) = outcome.key {
            if new_key != old.key {
                if field(&self.c, "provider") == "imap" {
                    let mut parts = new_key.rsplitn(3, ':');
                    if let (Some(uid), Some(gen)) = (parts.next(), parts.next()) {
                        if let (Ok(uid), Ok(gen)) = (uid.parse::<u32>(), gen.parse::<u32>()) {
                            entry.uid = uid;
                            entry.gen = gen;
                        }
                    }
                }
                if let Some(mail) = self.index.remove(&old.key) {
                    self.index.insert(new_key.clone(), mail);
                }
                if let Some(found) = self.state.found.iter_mut().find(|e| e.key == old.key) {
                    found.key.clone_from(&new_key);
                }
                entry.key = new_key;
            }
        }
        Self::apply_mail_membership(&mut entry, action, folder, &self.folders, &self.c);
        self.entries[index] = entry;
        if outcome.force_full {
            self.force_full = true;
        }
        if !chat.is_empty() {
            self.last_facts.remove(&chat);
        }
        self.keep(provider);
        self.facts(Vec::new());
        if matches!(action, "read" | "unread" | "star" | "unstar") {
            self.save_later()?;
        } else {
            self.save()?;
        }
        Ok(())
    }

    /// `from_address` when it is the account's own, else the account address.
    fn sender(&self, r: &Value) -> Result<String> {
        let requested = field(r, "from_address").trim();
        if requested.is_empty() {
            return Ok(field(&self.c, "email").to_string());
        }
        ensure!(
            self.own_addresses()
                .iter()
                .any(|a| a.eq_ignore_ascii_case(requested))
                && is_address(requested),
            "You cannot send from {requested}. Add it as an alias of this account first."
        );
        Ok(requested.to_string())
    }

    fn save_draft(&mut self, r: &Value) -> Result<()> {
        let chat = field(r, "conversation_id");
        let mut to_list = request_address_list(r.get("to"));
        if to_list.is_empty() {
            if let Some(address) = chat
                .strip_prefix("compose:")
                .and_then(|s| s.split_once(':'))
                .map(|(_, address)| address.trim())
                .filter(|address| !address.is_empty())
            {
                to_list.push(address.to_string());
            }
        }
        let mut cc_list = request_address_list(r.get("cc"));
        cc_list.retain(|addr| !to_list.iter().any(|x| x.eq_ignore_ascii_case(addr)));
        let mut bcc_list = request_address_list(r.get("bcc"));
        bcc_list.retain(|addr| {
            !to_list.iter().any(|x| x.eq_ignore_ascii_case(addr))
                && !cc_list.iter().any(|x| x.eq_ignore_ascii_case(addr))
        });
        let text = r.get("text").and_then(Value::as_str).unwrap_or("");
        let html = r
            .get("html")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let reply_id = r
            .get("reply_to_id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty());
        let reply = reply_id.and_then(|id| {
            self.index
                .iter()
                .chain(self.routes.sent.iter())
                .find(|(_, m)| m.chat == chat && m.id == id)
        });
        let reply_meta = reply.map(|(_, m)| reply_headers(m));
        let explicit = r
            .get("subject")
            .and_then(Value::as_str)
            .map(|s| s.replace(['\r', '\n'], " ").trim().to_string());
        let subject = explicit.unwrap_or_else(|| {
            reply
                .map(|(_, m)| reply_subject(&m.subject))
                .unwrap_or_default()
        });
        let id = format!("draft-{}@shuttle.local", uuid::Uuid::new_v4());
        // `null` asks for the files of an earlier save, which are not kept here. Treating it
        // as none would silently strip them from the draft.
        if r.get("attachments").is_some_and(Value::is_null) {
            return Err(send::SendError {
                code: send::ATTACHMENTS_NEEDED,
                message: "attachments_needed: Send the attachments again to save this draft".into(),
            }
            .into());
        }
        let attachments = request_attachments(r)?;
        let from = self.sender(r)?;
        let names = Names::of(r);
        let graph = self.c["provider"] == "graph";
        let build = |attachments| {
            let reply_arg = reply_meta
                .as_ref()
                .map(|(reply_id, chain)| (reply_id.as_str(), chain.clone()));
            build_outgoing_raw(
                &from,
                &to_list,
                &cc_list,
                &bcc_list,
                &subject,
                text,
                html,
                attachments,
                &id,
                reply_arg,
                true,
                false,
                false,
                &names,
            )
            .map(mark_draft)
        };
        let raw = build(attachments.clone())?;
        let existing = r
            .get("draft_id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty());
        let mut provider = self.provider()?;
        let saved = if graph && raw.len() > send::GRAPH_SIMPLE_LIMIT {
            let user = provider::graph_user_url(&self.c)?;
            let small = build(Vec::new())?;
            let id = send::graph_upload(
                &mut *self.http(),
                &self.token,
                &user,
                &small,
                &attachments,
                false,
            )?;
            if let Some(old) = existing {
                let _ = provider.delete_draft(old);
            }
            id
        } else if self.c["provider"] == "gmail" && raw.len() > send::GMAIL_SIMPLE_LIMIT {
            send::check_gmail_size(raw.len(), content_size(text, html, &attachments))?;
            gmail_upload_draft(&mut *self.http(), &self.token, existing, &raw)?
        } else {
            provider.save_draft(existing, &raw, &self.folders)?
        };
        self.keep(provider);
        emit(
            json!({"type":"ok","account_id":self.account,"request_id":r["request_id"],"message_id":saved}),
        );
        Ok(())
    }

    fn delete_draft(&mut self, r: &Value) -> Result<()> {
        let draft_id = field(r, "draft_id");
        if !draft_id.is_empty() {
            let mut provider = self.provider()?;
            if provider.delete_draft(draft_id).is_ok() {
                self.keep(provider);
            }
        }
        emit(
            json!({"type":"ok","account_id":self.account,"request_id":r["request_id"]}),
        );
        Ok(())
    }

    /// Search the whole mailbox, including mail older than the sync window.
    fn search_mail(&mut self, r: &Value) -> Result<()> {
        let query = field(r, "query").trim();
        ensure!(!query.is_empty(), "Empty search");
        let mut provider = self.provider()?;
        let found = provider.search(query, 40, &mut || Ok(()))?;
        let mut threads = self.thread_map();
        let mut known = self.known_mail();
        let mut added = 0usize;
        for e in found {
            if self.index.contains_key(&e.key) {
                continue;
            }
            ensure!(active(), "Disconnected");
            let Ok(raw) = fetch::with_retry(&mut provider, &e) else { continue };
            let Ok(raw) = self.whole_if_claimed(&mut provider, &e, raw) else { continue };
            let Ok((mail, msg, files)) = self.read_mail(&raw, &e, &mut known, &mut threads) else {
                continue;
            };
            self.publish(&mail, &msg, &files, true);
            if !self.entries.iter().any(|x| x.key == e.key) {
                self.entries.push(e.clone());
            }
            self.state.found.retain(|x| x.key != e.key);
            self.state.found.push(e.clone());
            let excess = self.state.found.len().saturating_sub(MAX_FOUND);
            self.state.found.drain(..excess);
            self.index.insert(e.key, mail);
            added += 1;
        }
        self.keep(provider);
        if added > 0 {
            self.save()?;
            self.facts(Vec::new());
        }
        emit(
            json!({"type":"ok","account_id":self.account,"request_id":r["request_id"]}),
        );
        Ok(())
    }

    fn request(&mut self, r: &Value) -> Result<()> {
        let chat = field(r, "conversation_id");
        ensure!(active(), "Disconnected");
        match field(r, "type") {
            "mark_read" | "mark_unread" => {
                let read = r["type"] == "mark_read";
                let newest = self
                    .index
                    .values()
                    .filter(|m| m.chat == chat && !m.outbound)
                    .max_by_key(|m| m.date)
                    .map(|m| &m.id)
                    .cloned();
                self.last_facts.remove(chat);
                let targets: Vec<usize> = (0..self.entries.len())
                    .filter(|&at| {
                        let e = &self.entries[at];
                        e.read != read
                            && self.index.get(&e.key).is_some_and(|m| {
                                m.chat == chat && (read || Some(&m.id) == newest.as_ref())
                            })
                    })
                    .collect();
                if !targets.is_empty() {
                    self.set_seen(&targets, read)?;
                }
                self.facts(Vec::new());
            }
            "download_media" => {
                let mid = field(r, "message_id");
                let (id, n) = mid.rsplit_once(":file:").context("Invalid attachment")?;
                let index: usize = n.parse()?;
                let at = self
                    .find_entry(id, chat)
                    .filter(|at| self.index[&self.entries[*at].key].chat == chat)
                    .context("Attachment unavailable")?;
                let mut provider = self.provider()?;
                let raw = provider.raw(&self.entries[at])?;
                self.keep(provider);
                let m = MessageParser::default()
                    .parse(&raw)
                    .context("Invalid message")?;
                let file = m
                    .attachments()
                    .nth(index)
                    .context("Attachment missing")?;
                let filename = file
                    .attachment_name()
                    .map(safe_filename)
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| format!("attachment-{}{}", index + 1, ext_for_mime(&part_mime(file))));
                let dir = self.files_dir.join("media");
                fs::create_dir_all(&dir)?;
                let safe_id: String = id
                    .chars()
                    .map(|c| {
                        if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                            c
                        } else {
                            '_'
                        }
                    })
                    .take(48)
                    .collect();
                // The hash keeps long ids that differ only at the end apart.
                let unique = identity::hash(id.as_bytes());
                let target = dir.join(format!("email-{safe_id}-{unique:016x}-{index}-{filename}"));
                fs::write(&target, file.contents())?;
                event(
                    &self.account,
                    "media.downloaded",
                    json!({
                        "conversation_id":chat,
                        "message_id":mid,
                        "media_path":target.to_string_lossy(),
                        "media_type":"document"
                    }),
                );
            }
            "send_message" | "send_attachment" => self.send(r)?,
            "respond_invite" => self.respond_invite(r)?,
            "mail_action" => self.mail_action(r)?,
            "save_draft" => self.save_draft(r)?,
            "delete_draft" => self.delete_draft(r)?,
            "search_mail" => self.search_mail(r)?,
            _ => {}
        }
        Ok(())
    }

    /// One round trip per batch, not per mail.
    fn set_seen(&mut self, targets: &[usize], read: bool) -> Result<()> {
        let mut provider = self.provider()?;
        let entries: Vec<&Entry> = targets.iter().map(|&at| &self.entries[at]).collect();
        let keys: Vec<String> = entries.iter().map(|e| e.key.clone()).collect();
        match &mut provider {
            Provider::Imap(i) => imap::set_seen(i, &entries, read)?,
            Provider::Gmail(g) => provider::gmail_set_seen(g, &keys, read)?,
            Provider::Graph(_) => provider::graph_set_seen(
                &mut *self.http(),
                &self.token,
                &provider::graph_user_url(&self.c)?,
                &keys,
                read,
            )?,
        }
        for &at in targets {
            self.entries[at].read = read;
        }
        self.dirty = true;
        self.keep(provider);
        Ok(())
    }

    fn sent_ok(&self, r: &Value, message_id: &str) {
        emit(
            json!({"type":"ok","account_id":self.account,"conversation_id":r["conversation_id"],"request_id":r["request_id"],"message_id":message_id}),
        );
    }

    /// Send at most once per request id, even across restarts.
    fn send(&mut self, r: &Value) -> Result<()> {
        let chat = field(r, "conversation_id");
        let request_id = request_id(r);
        if self.sent_before(r, &request_id)? {
            return Ok(());
        }
        let expires_at = r["expires_at"].as_u64();
        send::check_expiry(expires_at)?;

        let requested = field(r, "reply_to_id");
        let reply = if requested.is_empty() {
            self.index
                .iter()
                .chain(self.routes.sent.iter())
                .filter(|(_, m)| m.chat == chat)
                .max_by_key(|(_, m)| m.date)
        } else {
            let found = self
                .index
                .iter()
                .chain(self.routes.sent.iter())
                .find(|(_, m)| m.chat == chat && m.id == requested);
            ensure!(
                found.is_some(),
                "The message being replied to is no longer available. Send a new email instead."
            );
            found
        };
        let requested_to = request_address_list(r.get("to"));
        let mut cc_list = request_address_list(r.get("cc"));
        cc_list.retain(|addr| !requested_to.iter().any(|to| to.eq_ignore_ascii_case(addr)));
        let mut bcc_list = request_address_list(r.get("bcc"));
        bcc_list.retain(|addr| {
            !requested_to.iter().any(|x| x.eq_ignore_ascii_case(addr))
                && !cc_list.iter().any(|x| x.eq_ignore_ascii_case(addr))
        });
        let recipient = chat
            .strip_prefix("compose:")
            .and_then(|s| s.split_once(':'))
            .map(|(_, address)| address)
            .unwrap_or("");
        let to_list = resolve_to_list(
            requested_to,
            reply.map(|(_, m)| m.to.clone()),
            recipient,
        )?;
        ensure!(
            to_list.iter().all(|a| is_address(a)),
            "No reply address. Wait for sync or start a new email."
        );
        ensure!(
            cc_list.iter().chain(bcc_list.iter()).all(|a| is_address(a)),
            "Invalid Cc or Bcc address."
        );
        let text = r["caption"]
            .as_str()
            .unwrap_or(field(r, "text"))
            .to_string();
        let explicit_subject = r
            .get("subject")
            .and_then(|v| v.as_str())
            .map(|s| s.replace(['\r', '\n'], " ").trim().to_string());
        let reply_meta = reply.map(|(_, m)| (reply_headers(m), m.root.clone(), m.subject.clone()));
        let thread = reply.and_then(|(key, _)| {
            self.entries
                .iter()
                .find(|e| &e.key == key)
                .and_then(|e| e.thread.clone())
        });
        let (subject, body) = if let Some(subject) = explicit_subject {
            (subject, text.clone())
        } else if let Some((_, _, subject)) = &reply_meta {
            (reply_subject(subject), text.clone())
        } else {
            let (first, body) = text.split_once('\n').unwrap_or((&text, &text));
            let subject = first.trim();
            (
                if subject.is_empty() {
                    "Message from Shuttle".to_string()
                } else {
                    subject.to_string()
                },
                body.to_string(),
            )
        };
        let id = format!("{}@shuttle.local", uuid::Uuid::new_v4());
        let html = r
            .get("html")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let attachments = request_attachments(r)?;
        let from = self.sender(r)?;
        let names = Names::of(r);
        let receipts = [
            r.get("delivery_receipt").and_then(Value::as_bool).unwrap_or(false),
            r.get("read_receipt").and_then(Value::as_bool).unwrap_or(false),
        ];
        let imap = self.c["provider"] == "imap";
        let build = |attachments| {
            let reply_arg = reply_meta
                .as_ref()
                .map(|((reply_id, chain), _, _)| (reply_id.as_str(), chain.clone()));
            build_outgoing_raw(
                &from,
                &to_list,
                &cc_list,
                &bcc_list,
                &subject,
                &body,
                html,
                attachments,
                &id,
                reply_arg,
                !imap,
                receipts[0],
                receipts[1],
                &names,
            )
        };
        let raw = build(attachments.clone())?;
        let gmail_large = self.c["provider"] == "gmail" && raw.len() > send::GMAIL_SIMPLE_LIMIT;
        if self.c["provider"] == "gmail" {
            send::check_gmail_size(raw.len(), content_size(&body, html, &attachments))?;
        }
        let graph_large = self.c["provider"] == "graph" && raw.len() > send::GRAPH_SIMPLE_LIMIT;
        let without_files = if graph_large {
            Some(build(Vec::new())?)
        } else {
            None
        };
        let envelope: Vec<String> = to_list
            .iter()
            .chain(&cc_list)
            .chain(&bcc_list)
            .cloned()
            .collect();

        // What the Sent copy of this mail will be compared against.
        let (mut sent, _, _) = parse_as(&raw, &self.own_addresses(), &Entry::default())?;
        sent.chat = chat.to_string();
        sent.to = to_list.first().cloned().unwrap_or_default();
        sent.date = chrono::Utc::now().timestamp();
        sent.root = reply_meta
            .as_ref()
            .map(|(_, root, _)| root.clone())
            .unwrap_or_else(|| id.clone());
        sent.parts = 0;
        sent.outbound = true;
        let own = self.own_addresses();
        sent.to_self = envelope
            .iter()
            .any(|a| own.iter().any(|o| o.eq_ignore_ascii_case(a)));

        let http = self.http();
        self.deliver(r, &request_id, &id, sent, |s, provider| {
            let mut http = http;
            match provider {
                None => s.smtp(&from, &envelope, &raw),
                Some(_) if gmail_large => send::gmail_upload(
                    &mut *http,
                    &s.token,
                    "POST",
                    "messages/send",
                    &json!({"threadId": thread}),
                    &raw,
                    true,
                )
                .map(drop),
                Some(_) if graph_large => send::graph_upload(
                    &mut *http,
                    &s.token,
                    &provider::graph_user_url(&s.c)?,
                    without_files.as_deref().unwrap_or_default(),
                    &attachments,
                    true,
                )
                .map(drop),
                Some(provider) => provider.send(&raw, thread.clone()),
            }
        })?;
        // Everything below is housekeeping: its failure must not fail a delivered mail.
        if imap {
            if let Err(error) = self.file_sent_copy(&raw, &bcc_list) {
                eprintln!("email: the Sent copy was not saved: {error}");
            }
        }
        if let Some(draft_id) = r
            .get("draft_id")
            .and_then(|v| v.as_str())
            .filter(|id| !id.is_empty())
        {
            let cleared = self
                .provider()
                .and_then(|mut provider| provider.delete_draft(draft_id));
            if cleared.is_ok() {
                event(
                    &self.account,
                    "mail.draft_cleared",
                    json!({"conversation_id": chat}),
                );
            }
        }
        Ok(())
    }

    /// Did this request id already go out? Answers it again if so.
    fn sent_before(&self, r: &Value, request_id: &str) -> Result<bool> {
        let Some(earlier) = self
            .state
            .sends
            .iter()
            .find(|s| !request_id.is_empty() && s.request_id == request_id)
        else {
            return Ok(false);
        };
        if !earlier.sent {
            return Err(send::uncertain());
        }
        self.sent_ok(r, &earlier.message_id);
        Ok(true)
    }

    /// Transmit at most once: recorded before, forgotten only if it surely did not go out.
    fn deliver(
        &mut self,
        r: &Value,
        request_id: &str,
        id: &str,
        sent: Mail,
        transmit: impl FnOnce(&mut Self, Option<&mut Provider>) -> Result<()>,
    ) -> Result<()> {
        let expires_at = r["expires_at"].as_u64();
        // Smtp connects per message; the APIs connect (and refresh the token) first.
        let mut provider = if self.c["provider"] == "imap" {
            None
        } else {
            Some(self.provider()?)
        };
        if !request_id.is_empty() {
            send::record(&mut self.state.sends, request_id, id);
        }
        self.routes.sent.insert(id.to_string(), sent);
        self.record_send()?;
        let result = send::check_expiry(expires_at).and_then(|()| transmit(self, provider.as_mut()));
        if let Err(error) = result {
            let unknown = error
                .downcast_ref::<send::SendError>()
                .is_some_and(|e| e.code == send::UNCERTAIN);
            if !unknown {
                self.state.sends.retain(|s| s.request_id != request_id);
                self.routes.sent.remove(id);
                self.record_send()?;
            }
            return Err(error);
        }
        if let Some(record) = self
            .state
            .sends
            .iter_mut()
            .find(|s| s.request_id == request_id)
        {
            record.sent = true;
        }
        self.record_send()?;
        self.sent_ok(r, id);
        Ok(())
    }

    /// Mail an iTIP reply to the organizer of an invitation, and to nobody else.
    fn respond_invite(&mut self, r: &Value) -> Result<()> {
        let request_id = request_id(r);
        if self.sent_before(r, &request_id)? {
            return Ok(());
        }
        send::check_expiry(r["expires_at"].as_u64())?;
        let (partstat, verb) = match field(r, "response") {
            "accepted" => ("ACCEPTED", "Accepted"),
            "tentative" => ("TENTATIVE", "Tentative"),
            "declined" => ("DECLINED", "Declined"),
            _ => bail!("Unknown answer to an invitation"),
        };
        let own = self.own_addresses();
        let names = Names::of(r);
        let reply = invite::reply(
            field(r, "ics"),
            partstat,
            &own,
            &self.sender(r)?,
            &names.from,
        )?;
        let subject = clean_text(&format!("{verb}: {}", reply.summary));
        let id = format!("{}@shuttle.local", uuid::Uuid::new_v4());
        let who = if names.from.is_empty() {
            &reply.attendee
        } else {
            &names.from
        };
        let calendar = mail_builder::headers::content_type::ContentType::new("text/calendar")
            .attribute("method", "REPLY")
            .attribute("charset", "utf-8");
        let raw = mail_builder::MessageBuilder::new()
            .from(Address::new_address(
                Some(names.from.clone()).filter(|n| !n.is_empty()),
                reply.attendee.clone(),
            ))
            .to(Address::new_address(None::<String>, reply.organizer.clone()))
            .message_id(id.as_str())
            .subject(subject.as_str())
            .body(MimePart::new(
                "multipart/alternative",
                vec![
                    MimePart::new("text/plain", format!("{who}: {verb}\r\n{}", reply.summary)),
                    MimePart::new(calendar, reply.ics.clone()),
                ],
            ))
            .write_to_vec()?;
        let (mut sent, _, _) = parse_as(&raw, &own, &Entry::default())?;
        sent.chat = field(r, "conversation_id").to_string();
        sent.to = reply.organizer.clone();
        sent.parts = 0;
        sent.outbound = true;
        sent.to_self = own.iter().any(|o| o.eq_ignore_ascii_case(&reply.organizer));
        let envelope = vec![reply.organizer.clone()];
        self.deliver(r, &request_id, &id, sent, |s, provider| match provider {
            None => s.smtp(&reply.attendee, &envelope, &raw),
            Some(provider) => provider.send(&raw, None),
        })?;
        if self.c["provider"] == "imap" {
            if let Err(error) = self.file_sent_copy(&raw, &[]) {
                eprintln!("email: the Sent copy was not saved: {error}");
            }
        }
        Ok(())
    }

    fn smtp(&mut self, from: &str, envelope: &[String], raw: &[u8]) -> Result<()> {
        #[cfg(test)]
        if let Some(fake) = self.fake_smtp.as_mut() {
            return fake(envelope, raw);
        }
        provider::smtp(&self.c, from, envelope, raw.to_vec())
    }

    /// The user's own Sent copy records the Bcc recipients; the transmitted headers never do.
    fn file_sent_copy(&mut self, raw: &[u8], bcc: &[String]) -> Result<()> {
        let mut copy = Vec::with_capacity(raw.len());
        if !bcc.is_empty() {
            copy.extend_from_slice(format!("Bcc: {}\r\n", bcc.join(",\r\n ")).as_bytes());
        }
        copy.extend_from_slice(raw);
        #[cfg(test)]
        if let Some(fake) = self.fake.as_mut() {
            return match fake() {
                Provider::Imap(mut i) => imap::append_sent(&mut i, &copy),
                _ => Ok(()),
            };
        }
        provider::file_sent_copy(&self.c, &copy)
    }
}

fn request_id(r: &Value) -> String {
    match &r["request_id"] {
        Value::Null => String::new(),
        Value::String(id) => id.clone(),
        other => other.to_string(),
    }
}

/// The same mail in the same folders: only read and star flags may differ.
fn same_messages(a: &[Entry], b: &[Entry]) -> bool {
    fn filed(e: &Entry) -> impl Iterator<Item = &String> {
        e.folders.iter().filter(|f| *f != "__starred__" && *f != "UNREAD" && *f != "STARRED")
    }
    let by_key: HashMap<&str, &Entry> = a.iter().map(|e| (e.key.as_str(), e)).collect();
    a.len() == b.len()
        && b.iter().all(|e| {
            by_key.get(e.key.as_str()).is_some_and(|old| {
                old.gen == e.gen && old.thread == e.thread && filed(old).eq(filed(e))
            })
        })
}

fn same_entries(a: &[Entry], b: &[Entry]) -> bool {
    let by_key: HashMap<&str, &Entry> = a.iter().map(|e| (e.key.as_str(), e)).collect();
    a.len() == b.len() && b.iter().all(|e| by_key.get(e.key.as_str()) == Some(&e))
}

/// Recent mail of every folder first. Within a batch, sent copies lead: they establish which
/// mails are really the user's own.
fn newest_first(todo: &mut [Entry], folders: &[Value]) {
    todo.sort_by(|a, b| (b.at, b.uid, b.key.len(), &b.key).cmp(&(a.at, a.uid, a.key.len(), &a.key)));
    let mut seen: HashMap<String, usize> = HashMap::new();
    let ranks: HashMap<String, (usize, bool, usize, bool)> = todo
        .iter()
        .map(|e| {
            let folder = e.folders.first().cloned().unwrap_or_default();
            let rank = seen.entry(folder).or_default();
            let other = !has_role(&e.folders, folders, &["sent", "drafts", "outbox"]);
            let order = (*rank / 50, other, *rank, !has_role(&e.folders, folders, &["inbox"]));
            *rank += 1;
            (e.key.clone(), order)
        })
        .collect();
    todo.sort_by_key(|e| ranks[&e.key]);
}

/// A single plain address: nothing that could end a header line or add a recipient.
fn is_address(value: &str) -> bool {
    value.contains('@')
        && value.len() <= 320
        && !value.starts_with("mail:")
        && !value.contains(|c: char| c.is_control() || c == ' ' || ",;<>".contains(c))
}

/// In-Reply-To and References for a reply to `m`.
fn reply_headers(m: &Mail) -> (String, Vec<String>) {
    let mut chain = m.refs.clone();
    let id = m.message_id().to_string();
    if !chain.contains(&id) {
        chain.push(id.clone());
    }
    (id, chain)
}

fn mark_draft(raw: Vec<u8>) -> Vec<u8> {
    let mut marked = b"X-Shuttle-Draft: true\r\n".to_vec();
    marked.extend(raw);
    marked
}

/// Bytes the user would count against an attachment limit.
fn content_size(text: &str, html: Option<&str>, attachments: &[(String, String, Vec<u8>)]) -> usize {
    text.len()
        + html.map_or(0, str::len)
        + attachments.iter().map(|a| a.2.len()).sum::<usize>()
}

fn gmail_upload_draft(
    http: &mut send::Http,
    token: &str,
    existing: Option<&str>,
    raw: &[u8],
) -> Result<String> {
    let mut upload = |method, path: &str| {
        send::gmail_upload(
            &mut *http,
            token,
            method,
            path,
            &json!({"message": {}}),
            raw,
            false,
        )
    };
    let updated = existing.and_then(|id| {
        let safe = id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        safe.then(|| upload("PUT", &format!("drafts/{id}")).ok())
            .flatten()
    });
    let draft = match updated {
        Some(draft) => draft,
        None => upload("POST", "drafts")?,
    };
    Ok(draft["id"]
        .as_str()
        .context("The mail server returned no draft id")?
        .to_string())
}

/// Display names for the From, To and Cc headers.
#[derive(Default)]
struct Names {
    from: String,
    /// Lowercased address -> name.
    recipients: HashMap<String, String>,
}

impl Names {
    fn of(r: &Value) -> Self {
        let clean = |name: &str| {
            clean_text(name)
                .chars()
                .filter(|c| !c.is_control())
                .take(200)
                .collect::<String>()
        };
        Self {
            from: clean(field(r, "from_name")),
            recipients: r["recipient_names"]
                .as_object()
                .into_iter()
                .flatten()
                .filter_map(|(address, name)| {
                    let name = clean(name.as_str()?);
                    (!name.is_empty()).then(|| (address.to_lowercase(), name))
                })
                .collect(),
        }
    }

    fn address(&self, email: &str) -> Address<'static> {
        let name = self.recipients.get(&email.to_lowercase()).cloned();
        Address::new_address(name, email.to_string())
    }

    fn list(&self, emails: &[String]) -> Address<'static> {
        Address::new_list(emails.iter().map(|e| self.address(e)).collect())
    }
}

fn request_attachments(r: &Value) -> Result<Vec<(String, String, Vec<u8>)>> {
    let mut attachments: Vec<(String, String, Vec<u8>)> = Vec::new();
    if let Some(list) = r.get("attachments").and_then(|v| v.as_array()) {
        for att in list {
            let filename = safe_filename(field(att, "filename"));
            let mime = att["mime"]
                .as_str()
                .filter(|m| !m.trim().is_empty())
                .unwrap_or("application/octet-stream")
                .to_string();
            let data = att["data_base64"]
                .as_str()
                .filter(|d| !d.is_empty())
                .context("Missing attachment data")?;
            attachments.push((mime, filename, STANDARD.decode(data)?));
        }
    }
    if r["type"] == "send_attachment" && r.get("attachments").and_then(|v| v.as_array()).is_none()
    {
        let bytes = if let Some(data) = r["data_base64"].as_str().filter(|d| !d.is_empty()) {
            STANDARD.decode(data)?
        } else {
            std::fs::read(r["path"].as_str().context("Missing attachment")?)?
        };
        attachments.push((
            "application/octet-stream".to_string(),
            safe_filename(r["filename"].as_str().unwrap_or("attachment")),
            bytes,
        ));
    }
    Ok(attachments)
}

#[allow(clippy::too_many_arguments)]
fn build_outgoing_raw(
    from: &str,
    to: &[String],
    cc: &[String],
    bcc: &[String],
    subject: &str,
    text: &str,
    html: Option<&str>,
    attachments: Vec<(String, String, Vec<u8>)>,
    message_id: &str,
    reply: Option<(&str, Vec<String>)>,
    include_bcc_header: bool,
    delivery_receipt: bool,
    read_receipt: bool,
    names: &Names,
) -> Result<Vec<u8>> {
    let name = Some(names.from.clone()).filter(|n| !n.is_empty());
    let mut builder = mail_builder::MessageBuilder::new()
        .from(Address::new_address(name, from.to_string()))
        .message_id(message_id);
    if read_receipt {
        let value = format!("<{from}>");
        builder = builder
            .header("Disposition-Notification-To", MailText::new(value.clone()))
            .header("X-Confirm-Reading-To", MailText::new(value));
    }
    if delivery_receipt {
        let value = format!("<{from}>");
        builder = builder
            .header("Return-Receipt-To", MailText::new(value.clone()))
            .header("X-Confirm-Delivery-To", MailText::new(value));
    }
    if !to.is_empty() {
        builder = builder.to(names.list(to));
    }
    if !cc.is_empty() {
        builder = builder.cc(names.list(cc));
    }
    if include_bcc_header && !bcc.is_empty() {
        builder = builder.bcc(names.list(bcc));
    }
    if !subject.is_empty() {
        builder = builder.subject(subject);
    }
    if let Some((reply_id, chain)) = reply {
        builder = builder.in_reply_to(reply_id).references(chain);
    }
    if let Some(html) = html {
        let (html, inline) = extract_inline_images(html);
        let document = format!(
            "<!doctype html><html><head><meta charset=\"utf-8\"></head><body>{html}</body></html>"
        );
        builder = builder.body(build_rich_mime_part(
            text.to_string(),
            document,
            inline,
            attachments,
        ));
    } else {
        builder = builder.text_body(text);
        for (mime, filename, bytes) in attachments {
            builder = builder.attachment(mime, filename, bytes);
        }
    }
    Ok(builder.write_to_vec()?)
}

/// Assemble the MIME tree for a rich email: text + HTML alternative, inline cid images in a
/// multipart/related, and file attachments in an outer multipart/mixed.
fn build_rich_mime_part(
    text: String,
    document: String,
    inline: Vec<(String, String, Vec<u8>)>,
    attachments: Vec<(String, String, Vec<u8>)>,
) -> MimePart<'static> {
    let text_part = MimePart::new("text/plain", text);
    let alternative = if inline.is_empty() {
        MimePart::new(
            "multipart/alternative",
            vec![text_part, MimePart::new("text/html", document)],
        )
    } else {
        let mut related = vec![MimePart::new("text/html", document).inline()];
        for (mime, cid, bytes) in inline {
            related.push(MimePart::new(mime, bytes).inline().cid(cid));
        }
        MimePart::new(
            "multipart/alternative",
            vec![
                text_part,
                MimePart::new("multipart/related", related),
            ],
        )
    };
    if attachments.is_empty() {
        return alternative;
    }
    let mut parts = vec![alternative];
    for (mime, filename, bytes) in attachments {
        parts.push(MimePart::new(mime, bytes).attachment(filename));
    }
    MimePart::new("multipart/mixed", parts)
}

/// Pull `data:image/...;base64,...` images out of composed HTML into inline MIME parts.
fn extract_inline_images(html: &str) -> (String, Vec<(String, String, Vec<u8>)>) {
    let mut output = html.to_string();
    let mut inline = Vec::new();
    let patterns = ["src=\"data:image/", "src='data:image/"];
    loop {
        let mut found = None;
        for pattern in patterns {
            if let Some(pos) = output.find(pattern) {
                if found.is_none_or(|(p, _, _)| pos < p) {
                    let quote = if pattern.contains('"') { '"' } else { '\'' };
                    found = Some((pos, pattern, quote));
                }
            }
        }
        let Some((pos, pattern, quote)) = found else {
            break;
        };
        let value_start = pos + "src=".len();
        let search_from = value_start + 1;
        let Some(rel_end) = output[search_from..].find(quote) else {
            break;
        };
        let value_end = search_from + rel_end;
        let value = output[value_start + 1..value_end].to_string();
        let Some(rest) = value.strip_prefix("data:") else {
            break;
        };
        let Some((meta, b64)) = rest.split_once(";base64,") else {
            break;
        };
        let Ok(bytes) = STANDARD.decode(b64) else {
            break;
        };
        if bytes.is_empty() {
            break;
        }
        let cid = format!("inline-{}@shuttle.local", uuid::Uuid::new_v4());
        let replacement = format!("src={quote}cid:{cid}{quote}");
        output.replace_range(pos..value_end + 1, &replacement);
        inline.push((meta.to_string(), cid, bytes));
        let _ = pattern;
        if inline.len() >= 20 {
            break;
        }
    }
    (output, inline)
}

fn new_session(account: String, r: &Value) -> Session {
    let saved = STANDARD
        .decode(field(r, "session_blob"))
        .ok()
        .and_then(|b| decode_snapshot(&b));
    let journal = r["send_journal"].as_str();
    let sends = journal
        .and_then(|data| STANDARD.decode(data).ok())
        .and_then(|data| serde_json::from_slice(&data).ok())
        .unwrap_or_default();
    Session {
        account,
        c: r["credentials"].clone(),
        files_dir: PathBuf::from(field(r, "files_dir")),
        saved,
        initial_sync: true,
        journal: journal.is_some(),
        state: Persisted {
            sends,
            ..Default::default()
        },
        ..Default::default()
    }
}

fn worker(
    a: String,
    r: Value,
    rx: mpsc::Receiver<Value>,
    tx: mpsc::Sender<Value>,
    alive: Arc<AtomicBool>,
) {
    let s = new_session(a, &r);
    drop(r);
    run(s, rx, tx, alive)
}

/// The account's loop: queued requests first, then a sync when one is due.
fn run(
    mut s: Session,
    rx: mpsc::Receiver<Value>,
    tx: mpsc::Sender<Value>,
    alive: Arc<AtomicBool>,
) {
    let a = s.account.clone();
    let mut backlog = VecDeque::new();
    let mut poll_at = Instant::now();
    let mut recovering = false;
    let mut watching = false;
    // Failed syncs in a row, which space out the next attempts.
    let mut failures = 0;
    // An account that worked before keeps trying when Shuttle starts without a network.
    let returning = s.saved.is_some();
    // Requests that came before the saved state could be loaded.
    let mut early = VecDeque::new();
    while active() {
        if let Some(req) = backlog.pop_front() {
            let req: Value = req;
            match field(&req, "type") {
                "disconnect" => return,
                "set_mail_window" if s.same_window(&req) => {}
                "set_mail_window" => {
                    s.c["sync_months"] = req["months"].clone();
                    s.initial_sync = true;
                    s.force_full = false;
                    s.gmail_history = None;
                    poll_at = Instant::now();
                }
                "sync_history" => {
                    s.wake(&req);
                    // The server's own wake-ups wait out a failure; the user's refresh does not.
                    if failures == 0 || !req["folder"].is_string() {
                        poll_at = Instant::now();
                    }
                }
                // Something the person asked for is worth one try at once, as the network may be
                // back. Autosaves and read marks are not: they would repeat a refused sign-in.
                kind if !s.connected
                    && !req["tried"].is_boolean()
                    && (failures == 0
                        || !matches!(kind, "save_draft" | "delete_draft" | "mark_read" | "mark_unread")) =>
                {
                    let mut req = req;
                    req["tried"] = json!(true);
                    early.push_back(req);
                    poll_at = Instant::now();
                }
                _ if !s.connected => s.report(
                    &req,
                    &anyhow::anyhow!("The mail server cannot be reached yet. Try again when you are online."),
                ),
                kind => {
                    // Reflect the change in the local folder catalogue promptly.
                    let refresh = matches!(
                        kind,
                        "save_draft" | "delete_draft" | "mail_action" | "search_mail"
                    );
                    if s.handle(&req) && refresh {
                        poll_at = Instant::now();
                    }
                }
            }
        }
        if backlog.is_empty() && Instant::now() >= poll_at {
            let indexed = s.index.len();
            let mut wait = Duration::from_secs(60);
            match s.sync(&rx, &mut backlog) {
                Ok(()) => {
                    failures = 0;
                    if recovering {
                        emit(
                            json!({"type":"status","account_id":a,"status":"connected","identity":s.c["email"]}),
                        );
                        recovering = false;
                    }
                    if !watching && s.c["provider"] == "imap" {
                        watch::spawn(s.watch_connector(), tx.clone(), alive.clone());
                        watching = true;
                    }
                }
                Err(e) if e.is::<Interrupted>() => continue,
                Err(e) => {
                    emit(json!({"type":"error","account_id":a,"message":e.to_string()}));
                    if s.connected {
                        recovering = true;
                        event(&a, "history.sync.completed", json!({}));
                    } else if !returning {
                        return;
                    }
                    s.woken = false;
                    // A pass that got somewhere before failing is not a repeat.
                    if s.index.len() > indexed {
                        failures = 0;
                    }
                    failures += 1;
                    wait = retry_delay(failures, provider::is_refusal(&e));
                }
            }
            backlog.append(&mut early);
            poll_at = Instant::now();
            if !s.woken {
                poll_at += wait;
            }
        }
        if !backlog.is_empty() {
            continue;
        }
        match rx.recv_timeout(poll_at.saturating_duration_since(Instant::now())) {
            Ok(req) => backlog.push_back(req),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(_) => return,
        }
    }
}

/// 1, 2, 4, 8 minutes, then every 15 while the server refuses; at most 2 while it is out of reach.
fn retry_delay(failures: u32, refused: bool) -> Duration {
    let longest = if refused { 15 * 60 } else { 2 * 60 };
    Duration::from_secs((60 << (failures - 1).min(4)).min(longest))
}

type Workers = HashMap<String, (mpsc::Sender<Value>, Arc<AtomicBool>)>;

/// Signing in again replaces the account's worker, and with it its IDLE watcher.
fn register(workers: &mut Workers, account: &str, tx: mpsc::Sender<Value>, active: Arc<AtomicBool>) {
    if let Some(old) = workers.insert(account.to_string(), (tx, active)) {
        stop(old);
    }
}

/// The IDLE watcher also holds a sender, so a stopped worker has to be told.
fn stop((tx, active): (mpsc::Sender<Value>, Arc<AtomicBool>)) {
    active.store(false, Ordering::Release);
    let _ = tx.send(json!({"type":"disconnect"}));
}

fn main() {
    let mut workers = Workers::new();
    for line in io::stdin().lock().lines().map_while(Result::ok) {
        let Ok(r) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let a = field(&r, "account_id").to_owned();
        match field(&r, "type") {
            "handshake" => emit(
                json!({"type":"handshake_ok","connector_id":"email","version":env!("CARGO_PKG_VERSION"),"capabilities":["text","document","html"]}),
            ),
            "shutdown" => break,
            "authenticate" | "connect" | "submit_auth" => {
                let (tx, rx) = mpsc::channel();
                let active = Arc::new(AtomicBool::new(true));
                register(&mut workers, &a, tx.clone(), active.clone());
                std::thread::spawn(move || {
                    ACTIVE.with(|v| *v.borrow_mut() = active.clone());
                    worker(a, r, rx, tx, active)
                });
            }
            "disconnect" | "revoke_session" => {
                if let Some(old) = workers.remove(&a) {
                    stop(old);
                }
                if r["type"] == "revoke_session" {
                    emit(
                        json!({"type":"session_revoked","account_id":a,"status":"unsupported","message":"Remove Shuttle access or rotate the app password at your mail provider."}),
                    );
                }
            }
            "send_message" | "send_attachment" | "respond_invite" | "download_media"
            | "mark_read" | "mark_unread" | "set_mail_window" | "sync_history" | "mail_action" | "save_draft"
            | "delete_draft" | "search_mail" => {
                if workers
                    .get(&a)
                    .is_none_or(|(tx, _)| tx.send(r.clone()).is_err())
                {
                    emit(
                        json!({"type":"error","account_id":a,"request_id":r["request_id"],"message":"Email disconnected"}),
                    );
                }
            }
            _ => {}
        }
    }
}
