use super::*;
use crate::graph::{self, GraphState};
use crate::imap::{self, FolderState, Imap};
use crate::mime::{self, Node};
use crate::fetch::listing;
use crate::send;
use anyhow::anyhow;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine;
use std::time::Duration;
use io_gmail::v1::{
    client::{GmailClientStd, GmailClientStdError},
    rest::{
        drafts::{
            create::GmailDraftCreate,
            delete::GmailDraftDelete,
            list::{GmailDraftsList, GmailDraftsListParams},
            update::GmailDraftUpdate,
            GmailDraft,
        },
        history::list::{GmailHistoryList, GmailHistoryListParams},
        labels::GmailLabel,
        messages::{
            attachments::get::GmailAttachmentGet, batch_modify::GmailMessagesBatchModify,
            list::GmailMessagesListParams, GmailMessage, GmailMessageFormat, GmailMessagePayload,
        },
    },
};
use io_imap::{
    client::{ImapClient, ImapClientError, ImapClientStd},
};
use io_msgraph::v1::{
    client::{MsgraphClientStd, MsgraphClientStdConnectOptions, MsgraphClientStdError},
};
use url::Url;

/// Called between network round trips so that queued sends are not kept waiting.
pub(crate) type Pulse<'a> = dyn FnMut() -> Result<()> + 'a;

pub enum Provider {
    Imap(Imap),
    Gmail(GmailClientStd),
    Graph(MsgraphClientStd),
}

pub(crate) fn endpoint(c: &Value, kind: &str) -> Result<Url> {
    let domain = field(c, "email")
        .rsplit_once('@')
        .context("Enter an email address")?
        .1;
    let host = field(c, &format!("{kind}_host"));
    let host = if host.is_empty() {
        let domain = domain.to_lowercase();
        // (IMAP host, SMTP host) where it is not `imap.<domain>` / `smtp.<domain>`.
        let known = match domain.as_str() {
            "gmail.com" | "googlemail.com" => Some(("imap.gmail.com", "smtp.gmail.com")),
            "icloud.com" | "me.com" | "mac.com" => {
                Some(("imap.mail.me.com", "smtp.mail.me.com"))
            }
            "yahoo.com" => Some(("imap.mail.yahoo.com", "smtp.mail.yahoo.com")),
            "outlook.com" | "hotmail.com" | "live.com" | "msn.com" => {
                Some(("outlook.office365.com", "smtp-mail.outlook.com"))
            }
            "gmx.net" | "gmx.de" => Some(("imap.gmx.net", "mail.gmx.net")),
            "gmx.com" => Some(("imap.gmx.com", "mail.gmx.com")),
            _ => None,
        };
        match known {
            Some((imap, _)) if kind == "imap" => imap.to_string(),
            Some((_, smtp)) => smtp.to_string(),
            None => format!("{kind}.{domain}"),
        }
    } else {
        host.to_owned()
    };
    let port = match field(c, &format!("{kind}_port")) {
        "" if kind == "imap" => 993,
        "" => 587,
        s => s.parse::<u16>()?,
    };
    ensure!(
        port > 0 && !host.contains(['/', '@', '?', '#', '\\', ':']),
        "Invalid mail host or port"
    );
    let scheme = if kind == "imap" {
        "imaps"
    } else if port == 465 {
        "smtps"
    } else {
        "smtp"
    };
    Ok(Url::parse(&format!("{scheme}://{host}:{port}"))?)
}

/// Hosts that file a copy of every submitted message themselves.
fn files_sent_copy(host: &str) -> bool {
    matches!(
        host,
        "smtp.gmail.com"
            | "smtp.googlemail.com"
            | "smtp.office365.com"
            | "smtp-mail.outlook.com"
    )
}

/// Send over SMTP. `raw` carries no Bcc header.
pub fn smtp(c: &Value, from: &str, recipients: &[String], raw: Vec<u8>) -> Result<()> {
    send::smtp(c, &endpoint(c, "smtp")?, from, recipients, raw)
}

/// Keep a copy of an SMTP message in the Sent folder, where the server does not.
pub fn file_sent_copy(c: &Value, raw: &[u8]) -> Result<()> {
    if files_sent_copy(endpoint(c, "smtp")?.host_str().unwrap_or("")) {
        return Ok(());
    }
    match Provider::connect(c, "")? {
        Provider::Imap(mut i) => imap::append_sent(&mut i, raw),
        _ => Ok(()),
    }
}

fn login(c: &Value) -> &str {
    c["username"].as_str().unwrap_or(field(c, "email"))
}

/// The other Microsoft mailbox to open instead of the signed-in user's.
pub fn shared_mailbox(c: &Value) -> Option<&str> {
    Some(field(c, "shared_mailbox").trim())
        .filter(|address| !address.is_empty() && field(c, "provider") == "graph")
}

pub fn graph_options(c: &Value) -> MsgraphClientStdConnectOptions {
    let mut options = MsgraphClientStdConnectOptions::default();
    if let Some(address) = shared_mailbox(c) {
        options.user_id = address.to_string();
    }
    options
}

/// Graph URL of the mailbox in use, for calls the library does not cover.
pub fn graph_user_url(c: &Value) -> Result<String> {
    let mut url = Url::parse("https://graph.microsoft.com/v1.0")?;
    {
        let mut path = url
            .path_segments_mut()
            .map_err(|_| anyhow!("Invalid Graph address"))?;
        match shared_mailbox(c) {
            Some(address) => path.extend(["users", address]),
            None => path.push("me"),
        };
    }
    Ok(url.into())
}

/// How long to wait before asking again, when the service said it is busy.
pub fn busy_delay(error: &anyhow::Error, attempt: u32) -> Option<Duration> {
    let (status, after) = if let Some(MsgraphClientStdError::Send(e)) = error.downcast_ref() {
        (e.status(), e.retry_after())
    } else if let Some(GmailClientStdError::Send(e)) = error.downcast_ref() {
        (e.status(), e.retry_after())
    } else {
        return None;
    };
    matches!(status, Some(429 | 503)).then(|| {
        after
            .unwrap_or(Duration::from_secs(1 << attempt.min(5)))
            .min(Duration::from_secs(60))
    })
}

/// Did the session or the service fail, as opposed to one message?
pub fn is_connection_error(error: &anyhow::Error) -> bool {
    let transient = |status: Option<u16>| matches!(status, None | Some(401 | 403 | 429 | 500..));
    if let Some(e) = error.downcast_ref::<ImapClientError>() {
        return e.is_connection_lost();
    }
    if let Some(e) = error.downcast_ref::<MsgraphClientStdError>() {
        return match e {
            MsgraphClientStdError::Send(e) => transient(e.status()),
            _ => true,
        };
    }
    if let Some(e) = error.downcast_ref::<GmailClientStdError>() {
        return match e {
            GmailClientStdError::Send(e) => transient(e.status()),
            _ => true,
        };
    }
    error.downcast_ref::<std::io::Error>().is_some()
}

/// The service was reached and turned the account away.
#[derive(Debug)]
pub struct SignInRefused(pub &'static str);

impl std::fmt::Display for SignInRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for SignInRefused {}

/// Did the service answer with a refusal? Asking often then only makes it worse, while a
/// missing network should be noticed soon after it returns.
pub fn is_refusal(error: &anyhow::Error) -> bool {
    error.is::<SignInRefused>() || is_throttle_or_auth(error)
}

/// Rate limits and refused sign-ins never mean that one message is broken.
pub fn is_throttle_or_auth(error: &anyhow::Error) -> bool {
    let status = error
        .downcast_ref::<MsgraphClientStdError>()
        .and_then(graph::status)
        .or_else(|| match error.downcast_ref::<GmailClientStdError>() {
            Some(GmailClientStdError::Send(e)) => e.status(),
            _ => None,
        });
    matches!(status, Some(401 | 403 | 429 | 503))
}

pub(crate) fn folder_record(
    id: &str,
    name: &str,
    role: &str,
    parent: Option<&str>,
    selectable: bool,
    unread: Option<u64>,
    total: Option<u64>,
) -> Value {
    let mut value = json!({
        "id": id,
        "name": name,
        "role": role,
        "selectable": selectable,
        "unread": unread.unwrap_or(0),
        "total": total.unwrap_or(0),
    });
    if let Some(parent) = parent.filter(|p| !p.is_empty()) {
        value["parent_id"] = json!(parent);
    }
    value
}

fn gmail_role(id: &str) -> String {
    match id {
        "INBOX" => "inbox",
        "SENT" => "sent",
        "DRAFT" => "drafts",
        "TRASH" => "trash",
        "SPAM" => "spam",
        "STARRED" => "starred",
        "IMPORTANT" => "important",
        "__all__" => "all",
        "__archive__" => "archive",
        other if other.starts_with("CATEGORY_") => "category",
        _ => "folder",
    }
    .to_string()
}

pub(crate) fn set_folder_counts(folders: &mut [Value], id: &str, unread: u64, total: u64) {
    if let Some(folder) = folders
        .iter_mut()
        .find(|f| f.get("id").and_then(Value::as_str) == Some(id))
    {
        folder["unread"] = json!(unread);
        folder["total"] = json!(total);
    }
}

pub(crate) fn count_folders(entries: &[Entry]) -> HashMap<String, (u64, u64)> {
    let mut counts: HashMap<String, (u64, u64)> = HashMap::new();
    for entry in entries {
        for folder in &entry.folders {
            let slot = counts.entry(folder.clone()).or_default();
            slot.0 += 1;
            if !entry.read {
                slot.1 += 1;
            }
        }
    }
    counts
}

pub(crate) fn folder_id(folders: &[Value], role: &str) -> Option<String> {
    folders
        .iter()
        .find(|f| f.get("role").and_then(Value::as_str) == Some(role))
        .and_then(|f| f.get("id").and_then(Value::as_str))
        .map(str::to_string)
}

pub(crate) fn push_folder_once(folders: &mut Vec<Value>, value: Value) {
    if let Some(id) = value.get("id").and_then(Value::as_str) {
        if folders
            .iter()
            .any(|f| f.get("id").and_then(Value::as_str) == Some(id))
        {
            return;
        }
    }
    folders.push(value);
}

impl Provider {
    pub fn connect(c: &Value, token: &str) -> Result<Self> {
        Ok(match field(c, "provider") {
            "gmail" => Self::Gmail(GmailClientStd::connect(token, Default::default())?),
            "graph" => {
                Self::Graph(MsgraphClientStd::connect(token, graph_options(c))?)
            }
            "imap" => {
                ensure!(
                    !field(c, "password").is_empty(),
                    "Enter a password or app password"
                );
                let (mut client, _) =
                    ImapClientStd::connect(&endpoint(c, "imap")?, Default::default())?;
                // A socket that died (suspend, network change) must end in an error, not a hang.
                client.stream.set_read_timeout(Some(Duration::from_secs(120)))?;
                client.stream.stop_retrying();
                let options = io_imap::rfc3501::login::ImapLoginOptions {
                    ensure_capabilities: true,
                    ..Default::default()
                };
                let caps = client
                    .login(login(c), field(c, "password"), options)
                    .map_err(|_| {
                        SignInRefused("IMAP sign-in failed. Check the login and app password.")
                    })?;
                Self::Imap(Imap {
                    client,
                    caps,
                    selected: None,
                })
            }
            _ => bail!("Unknown email provider"),
        })
    }
    pub fn identity(&mut self, c: &Value) -> Result<String> {
        Ok(match self {
            Self::Gmail(g) => g.profile_get()?.response.email_address,
            Self::Graph(g) => match shared_mailbox(c) {
                Some(address) => address.to_string(),
                None => {
                    let u = g.me()?.response;
                    u.mail
                        .or(u.user_principal_name)
                        .context("No mailbox address")?
                }
            },
            Self::Imap(_) => field(c, "email").to_owned(),
        })
    }
    /// A complete listing from scratch.
    pub fn snapshot(
        &mut self,
        since: Option<chrono::NaiveDate>,
        folders: &mut HashMap<String, FolderState>,
        pulse: &mut Pulse,
    ) -> Result<Mailbox> {
        match self {
            Self::Imap(i) => imap::snapshot(i, since, None, folders, pulse),
            Self::Gmail(g) => gmail_snapshot(g, since, pulse),
            Self::Graph(g) => graph::sync(g, since, &mut GraphState::default(), &[], pulse),
        }
    }

    /// Fetch only what changed since the last poll when the provider supports it.
    /// `Ok(None)` asks the caller to run a full snapshot (expired cursor or first run).
    /// Graph keeps its own cursors: use `graph::sync`.
    pub fn incremental(
        &mut self,
        since: Option<chrono::NaiveDate>,
        gmail_history: Option<&str>,
        previous: &[Entry],
        folders: &mut HashMap<String, FolderState>,
        pulse: &mut Pulse,
    ) -> Result<Option<IncrementalMailbox>> {
        match self {
            Self::Imap(i) => {
                if previous.is_empty() {
                    return Ok(None);
                }
                Ok(Some(IncrementalMailbox {
                    mailbox: imap::snapshot(i, since, Some(previous), folders, pulse)?,
                    gmail_history: None,
                }))
            }
            Self::Gmail(g) => {
                let Some(history) = gmail_history else {
                    return Ok(None);
                };
                gmail_incremental(g, history, previous, pulse)
            }
            Self::Graph(_) => Ok(None),
        }
    }

    /// Ask the provider itself for messages matching a search query, of any age.
    pub fn search(&mut self, query: &str, limit: usize, pulse: &mut Pulse) -> Result<Vec<Entry>> {
        match self {
            Self::Imap(i) => imap::search(i, query, limit, pulse),
            Self::Gmail(g) => gmail_search(g, query, limit),
            Self::Graph(g) => graph::search(g, query, limit),
        }
    }

    /// Does the provider still hold this message? Used for mail outside the sync window.
    pub fn gmail_entry(&mut self, key: &str) -> Result<Option<Entry>> {
        let Self::Gmail(g) = self else {
            return Ok(None);
        };
        match g.message_get(key, GmailMessageFormat::Minimal, &[]) {
            Ok(out) => Ok(Some(gmail_minimal(out.response))),
            Err(GmailClientStdError::Send(e)) if e.status() == Some(404) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Apply one provider-backed mailbox action to a message.
    pub fn mail_action(
        &mut self,
        e: &Entry,
        action: &str,
        folder_id: Option<&str>,
        folders: &[Value],
    ) -> Result<MailActionOutcome> {
        match self {
            Self::Imap(i) => imap::action(i, e, action, folder_id, folders),
            Self::Gmail(g) => gmail_action(g, e, action, folder_id),
            Self::Graph(g) => graph::action(g, e, action, folder_id, folders),
        }
    }

    /// Create or update a provider draft from raw RFC 5322 MIME; returns its provider id.
    /// The draft it replaces is only removed once the new one exists.
    pub fn save_draft(
        &mut self,
        draft_id: Option<&str>,
        raw: &[u8],
        folders: &[Value],
    ) -> Result<String> {
        match self {
            Self::Gmail(g) => {
                let mut draft = GmailDraft {
                    id: draft_id.unwrap_or("").to_string(),
                    message: Some(GmailMessage {
                        raw: Some(URL_SAFE_NO_PAD.encode(raw)),
                        ..Default::default()
                    }),
                };
                if let Some(id) = draft_id.filter(|id| !id.is_empty()) {
                    draft.id = id.to_string();
                    if let Ok(out) = g.run(GmailDraftUpdate::new(&g.auth, &g.user_id, &draft)?) {
                        return Ok(out.response.id);
                    }
                    draft.id.clear();
                }
                let out = g.run(GmailDraftCreate::new(&g.auth, &g.user_id, &draft)?)?;
                Ok(out.response.id)
            }
            Self::Graph(g) => {
                let out = g.message_create_mime(None, raw)?;
                ensure!(!out.response.id.is_empty(), "The mail server returned no draft id");
                if let Some(id) = draft_id.filter(|id| !id.is_empty()) {
                    let _ = g.message_delete(id);
                }
                Ok(out.response.id)
            }
            Self::Imap(i) => imap::save_draft(i, draft_id, raw, folders),
        }
    }

    /// Remove a provider draft previously returned by `save_draft`.
    pub fn delete_draft(&mut self, draft_id: &str) -> Result<()> {
        match self {
            Self::Gmail(g) => {
                g.run(GmailDraftDelete::new(&g.auth, &g.user_id, draft_id)?)?;
            }
            Self::Graph(g) => {
                if g.message_permanent_delete(draft_id).is_err() {
                    g.message_delete(draft_id)?;
                }
            }
            Self::Imap(i) => imap::delete_draft(i, draft_id)?,
        }
        Ok(())
    }

    pub fn raw(&mut self, e: &Entry) -> Result<Vec<u8>> {
        Ok(match self {
            Self::Imap(i) => {
                imap::select(i, e)?;
                let mut bytes = vec![];
                i.fetch_body_stream(e.uid.try_into()?, true, &mut bytes)?;
                bytes
            }
            Self::Graph(g) => g.message_get_raw(&e.key)?.response,
            Self::Gmail(g) => URL_SAFE_NO_PAD.decode(
                g.message_get(&e.key, GmailMessageFormat::Raw, &[])?
                    .response
                    .raw
                    .context("Missing raw mail")?
                    .trim_end_matches('='),
            )?,
        })
    }
    /// Like [`Provider::raw`], but without the attachment bytes where the provider can leave
    /// them out. Enough to list a mail; downloads use `raw`.
    pub fn listing_raw(&mut self, e: &Entry) -> Result<Vec<u8>> {
        match self {
            Self::Imap(i) if e.size > imap::LIGHT_OVER => match imap::light(i, e) {
                Ok(raw) => Ok(raw),
                Err(error) if is_connection_error(&error) => Err(error),
                // A server with a structure we cannot use still has the whole message.
                Err(_) => self.raw(e),
            },
            Self::Gmail(g) => gmail_light(g, &e.key),
            _ => self.raw(e),
        }
    }

    /// Send through the Gmail or Graph API. IMAP accounts send with [`smtp`].
    pub fn send(&mut self, raw: &[u8], thread: Option<String>) -> Result<()> {
        match self {
            Self::Imap(_) => bail!("IMAP accounts send over SMTP"),
            Self::Graph(g) => {
                g.mail_send_mime(raw).map_err(|error| {
                    let unknown = match &error {
                        MsgraphClientStdError::Send(e) => {
                            send::may_have_been_accepted(e.status())
                        }
                        MsgraphClientStdError::Io(_) => true,
                        _ => false,
                    };
                    if unknown {
                        send::uncertain()
                    } else {
                        error.into()
                    }
                })?;
            }
            Self::Gmail(g) => {
                g.message_send(&GmailMessage {
                    raw: Some(URL_SAFE_NO_PAD.encode(raw)),
                    thread_id: thread,
                    ..Default::default()
                })
                .map_err(|error| {
                    let unknown = match &error {
                        GmailClientStdError::Send(e) => send::may_have_been_accepted(e.status()),
                        GmailClientStdError::Io(_) => true,
                        _ => false,
                    };
                    if unknown {
                        send::uncertain()
                    } else {
                        error.into()
                    }
                })?;
            }
        }
        Ok(())
    }
}

pub struct IncrementalMailbox {
    pub mailbox: Mailbox,
    pub gmail_history: Option<String>,
}

#[derive(Debug, Default)]
pub struct MailActionOutcome {
    /// Provider id changed (Graph move or IMAP MOVE with COPYUID).
    pub key: Option<String>,
    /// The message no longer exists in the mailbox.
    pub removed: bool,
    /// The local membership cache is stale; refresh with a full scan on the next poll.
    pub force_full: bool,
}

// ---------------------------------------------------------------- Gmail

fn gmail_folders_from_labels(labels: &[GmailLabel]) -> Vec<Value> {
    let names_by_label: HashMap<String, String> = labels
        .iter()
        .filter(|l| !l.id.is_empty())
        .map(|l| (l.name.clone(), l.id.clone()))
        .collect();
    let mut folders = Vec::new();
    for label in labels {
        if matches!(label.id.as_str(), "CHAT" | "UNREAD") || label.id.is_empty() {
            continue;
        }
        let role = gmail_role(&label.id);
        let (name, parent) = if label.name.contains('/') {
            let (prefix, leaf) = label.name.rsplit_once('/').unwrap_or(("", &label.name));
            let parent = names_by_label.get(prefix).cloned();
            (
                if parent.is_some() {
                    leaf.to_string()
                } else {
                    label.name.clone()
                },
                parent,
            )
        } else {
            (label.name.clone(), None)
        };
        folders.push(folder_record(
            &label.id,
            &name,
            &role,
            parent.as_deref(),
            true,
            label.messages_unread,
            label.messages_total,
        ));
    }
    push_folder_once(
        &mut folders,
        folder_record("__all__", "All mail", "all", None, true, None, None),
    );
    push_folder_once(
        &mut folders,
        folder_record("__archive__", "Archive", "archive", None, true, None, None),
    );
    folders
}

fn finalize_gmail_entries(entries: &mut [Entry], folders: &mut [Value]) {
    for entry in &mut *entries {
        let hidden = entry
            .folders
            .iter()
            .any(|f| matches!(f.as_str(), "SPAM" | "TRASH"));
        if !hidden && !entry.folders.iter().any(|f| f == "__all__") {
            entry.folders.push("__all__".to_string());
        }
        let archived = entry.folders.contains(&"__all__".to_string())
            && !entry.folders.iter().any(|f| {
                matches!(f.as_str(), "INBOX" | "SENT" | "DRAFT" | "SPAM" | "TRASH")
            });
        if archived && !entry.folders.iter().any(|f| f == "__archive__") {
            entry.folders.push("__archive__".to_string());
        } else if !archived {
            entry.folders.retain(|f| f != "__archive__");
        }
    }
    let counts = count_folders(entries);
    for id in ["__all__", "__archive__"] {
        if let Some((total, unread)) = counts.get(id) {
            set_folder_counts(folders, id, *unread, *total);
        } else {
            set_folder_counts(folders, id, 0, 0);
        }
    }
}

fn gmail_status(error: &anyhow::Error) -> Option<u16> {
    match error.downcast_ref() {
        Some(GmailClientStdError::Send(e)) => e.status(),
        _ => None,
    }
}

fn gmail_minimal(message: GmailMessage) -> Entry {
    let folders = if message.label_ids.is_empty() {
        vec!["__all__".to_string()]
    } else {
        message.label_ids
    };
    let read = !folders.iter().any(|l| l == "UNREAD");
    Entry {
        key: message.id,
        thread: message.thread_id,
        folders,
        read,
        ..Default::default()
    }
}

fn gmail_add_drafts(
    g: &mut GmailClientStd,
    out: &mut Vec<Entry>,
    by_id: &mut HashMap<String, usize>,
    pulse: &mut Pulse,
) -> Result<HashSet<String>> {
    let mut draft_ids = HashSet::new();
    let mut token = None;
    loop {
        ensure!(active(), "Disconnected");
        let params = GmailDraftsListParams {
            q: None,
            max_results: Some(500),
            page_token: token.as_deref(),
            include_spam_trash: false,
        };
        let page = listing(pulse, || {
            GmailDraftsList::new(&g.auth, &g.user_id, &params)
                .map_err(anyhow::Error::from)
                .and_then(|coroutine| g.run(coroutine).map_err(anyhow::Error::from))
        })?
        .response;
        for draft in page.drafts {
            let Some(message) = draft.message else { continue };
            let Some(id) = (!message.id.is_empty()).then_some(message.id) else { continue };
            draft_ids.insert(id.clone());
            if by_id.contains_key(&id) {
                if let Some(index) = by_id.get(&id).copied() {
                    if !out[index].folders.iter().any(|f| f == "DRAFT") {
                        out[index].folders.push("DRAFT".to_string());
                    }
                }
                continue;
            }
            let minimal = match listing(pulse, || {
                g.message_get(&id, GmailMessageFormat::Minimal, &[])
            }) {
                Ok(resp) => resp.response,
                Err(error) if gmail_status(&error) == Some(404) => continue,
                Err(error) => return Err(error),
            };
            let mut folders = minimal.label_ids;
            if !folders.iter().any(|f| f == "DRAFT") {
                folders.push("DRAFT".to_string());
            }
            let read = !folders.iter().any(|f| f == "UNREAD");
            by_id.insert(id.clone(), out.len());
            out.push(Entry {
                key: id,
                thread: minimal.thread_id,
                folders,
                read,
                ..Default::default()
            });
        }
        token = page.next_page_token;
        if token.is_none() {
            break;
        }
    }
    Ok(draft_ids)
}

fn gmail_snapshot(
    g: &mut GmailClientStd,
    since: Option<chrono::NaiveDate>,
    pulse: &mut Pulse,
) -> Result<Mailbox> {
    let query = since.map(|d| {
        format!(
            "after:{}",
            d.and_time(chrono::NaiveTime::MIN).and_utc().timestamp() - 1
        )
    });
    let labels = listing(pulse, || g.labels_list())?.response.labels;
    let mut folders = gmail_folders_from_labels(&labels);
    let unread_label = labels.iter().find(|l| l.id == "UNREAD").cloned();
    let mut scan: Vec<_> = labels
        .clone()
        .into_iter()
        .filter(|l| l.id != "UNREAD")
        .collect();
    scan.sort_by_key(|l| l.id != "INBOX");
    scan.push(GmailLabel {
        id: "__all__".into(),
        name: "All mail".into(),
        ..Default::default()
    });
    let mut out: Vec<Entry> = Vec::new();
    let mut by_id = HashMap::<String, usize>::new();
    for label in scan {
        if matches!(label.id.as_str(), "CHAT") {
            continue;
        }
        let is_all = label.id == "__all__";
        let include_spam_trash = matches!(label.id.as_str(), "SPAM" | "TRASH");
        let label_ids = if is_all {
            Vec::new()
        } else {
            vec![label.id.clone()]
        };
        let mut token = None;
        loop {
            ensure!(active(), "Disconnected");
            let params = GmailMessagesListParams {
                    q: query.as_deref(),
                    label_ids: &label_ids,
                    max_results: Some(500),
                    page_token: token.as_deref(),
                    include_spam_trash,
            };
            let page = listing(pulse, || g.messages_list(&params))?.response;
            for msg in page.messages {
                let index = *by_id.entry(msg.id.clone()).or_insert_with(|| {
                    out.push(Entry {
                        key: msg.id.clone(),
                        thread: msg.thread_id,
                        read: true,
                        ..Default::default()
                    });
                    out.len() - 1
                });
                let membership = if is_all {
                    "__all__".to_string()
                } else {
                    label.id.clone()
                };
                if !out[index].folders.contains(&membership) {
                    out[index].folders.push(membership);
                }
            }
            token = page.next_page_token;
            if token.is_none() {
                break;
            }
        }
    }
    if let Some(label) = unread_label {
        let label_ids = vec![label.id.clone()];
        let mut token = None;
        loop {
            ensure!(active(), "Disconnected");
            let params = GmailMessagesListParams {
                    q: query.as_deref(),
                    label_ids: &label_ids,
                    max_results: Some(500),
                    page_token: token.as_deref(),
                    include_spam_trash: true,
            };
            let page = listing(pulse, || g.messages_list(&params))?.response;
            for msg in page.messages {
                if let Some(index) = by_id.get(&msg.id).copied() {
                    out[index].read = false;
                }
            }
            token = page.next_page_token;
            if token.is_none() {
                break;
            }
        }
    }
    let _ = gmail_add_drafts(g, &mut out, &mut by_id, pulse)?;
    finalize_gmail_entries(&mut out, &mut folders);
    Ok(Mailbox {
        entries: out,
        folders,
    })
}

fn gmail_incremental(
    g: &mut GmailClientStd,
    history_id: &str,
    previous: &[Entry],
    pulse: &mut Pulse,
) -> Result<Option<IncrementalMailbox>> {
    let labels = listing(pulse, || g.labels_list())?.response.labels;
    let mut folders = gmail_folders_from_labels(&labels);
    let mut changed = HashSet::new();
    let mut deleted = HashSet::new();
    let mut token: Option<String> = None;
    let mut new_history: Option<String> = None;
    let mut pages = 0;
    loop {
        ensure!(active(), "Disconnected");
        let params = GmailHistoryListParams {
            start_history_id: history_id,
            label_id: None,
            history_types: &[],
            max_results: Some(500),
            page_token: token.as_deref(),
        };
        let page = match listing(pulse, || {
            GmailHistoryList::new(&g.auth, &g.user_id, &params)
                .map_err(anyhow::Error::from)
                .and_then(|coroutine| g.run(coroutine).map_err(anyhow::Error::from))
        }) {
            Ok(out) => out.response,
            // The history is no longer kept: only a full listing helps.
            Err(error) if gmail_status(&error) == Some(404) => return Ok(None),
            Err(error) => return Err(error),
        };
        if page.history_id.is_some() {
            new_history = page.history_id.clone();
        }
        for record in page.history {
            for msg in record.messages {
                changed.insert(msg.id);
            }
            for item in record.messages_added {
                changed.insert(item.message.id);
            }
            for item in record.messages_deleted {
                deleted.insert(item.message.id);
            }
            for item in record.labels_added.iter().chain(record.labels_removed.iter()) {
                changed.insert(item.message.id.clone());
            }
        }
        token = page.next_page_token;
        pages += 1;
        if token.is_none() {
            break;
        }
        if pages >= 20 {
            return Ok(None);
        }
    }
    for id in &deleted {
        changed.remove(id);
    }
    let mut by_key: HashMap<String, Entry> = previous
        .iter()
        .cloned()
        .map(|e| (e.key.clone(), e))
        .collect();
    for id in deleted {
        by_key.remove(&id);
    }
    for id in changed {
        if id.is_empty() {
            continue;
        }
        let minimal = match listing(pulse, || {
            g.message_get(&id, GmailMessageFormat::Minimal, &[])
        }) {
            Ok(out) => out.response,
            // Deleted since the history entry was written.
            Err(error) if gmail_status(&error) == Some(404) => {
                by_key.remove(&id);
                continue;
            }
            Err(error) => return Err(error),
        };
        let labels = if minimal.label_ids.is_empty() {
            vec!["__all__".to_string()]
        } else {
            minimal.label_ids
        };
        let read = !labels.iter().any(|l| l == "UNREAD");
        by_key.insert(
            id.clone(),
            Entry {
                key: id,
                thread: minimal.thread_id,
                folders: labels,
                read,
                ..Default::default()
            },
        );
    }
    let mut out: Vec<Entry> = by_key.into_values().collect();
    out.sort_by(|a, b| a.key.cmp(&b.key));
    let mut draft_index: HashMap<String, usize> = out
        .iter()
        .enumerate()
        .map(|(i, e)| (e.key.clone(), i))
        .collect();
    let draft_ids = gmail_add_drafts(g, &mut out, &mut draft_index, pulse)?;
    out.retain(|e| {
        !e.folders.iter().any(|f| f == "DRAFT") || draft_ids.contains(&e.key)
    });
    finalize_gmail_entries(&mut out, &mut folders);
    Ok(Some(IncrementalMailbox {
        mailbox: Mailbox {
            entries: out,
            folders,
        },
        gmail_history: Some(new_history.unwrap_or_else(|| history_id.to_string())),
    }))
}

fn gmail_search(g: &mut GmailClientStd, query: &str, limit: usize) -> Result<Vec<Entry>> {
    let page = g
        .messages_list(&GmailMessagesListParams {
            q: Some(query),
            label_ids: &[],
            max_results: Some(limit.clamp(1, 100) as u32),
            include_spam_trash: true,
            ..Default::default()
        })?
        .response;
    let mut out = Vec::new();
    for msg in page.messages {
        if out.len() >= limit {
            break;
        }
        let Ok(resp) = g.message_get(&msg.id, GmailMessageFormat::Minimal, &[]) else {
            continue;
        };
        out.push(gmail_minimal(resp.response));
    }
    finalize_gmail_entries(&mut out, &mut []);
    Ok(out)
}

fn gmail_action(
    g: &mut GmailClientStd,
    e: &Entry,
    action: &str,
    folder_id: Option<&str>,
) -> Result<MailActionOutcome> {
    let modify = |g: &mut GmailClientStd, add: &[&str], remove: &[&str]| -> Result<()> {
        g.message_modify(
            &e.key,
            &add.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
            &remove.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
        )?;
        Ok(())
    };
    match action {
        "archive" => modify(g, &[], &["INBOX"])?,
        "trash" => {
            g.message_trash(&e.key)?;
        }
        "spam" => modify(g, &["SPAM"], &["INBOX", "TRASH"])?,
        "move" => {
            let dest = folder_id.context("Choose a destination folder")?;
            match dest {
                "__archive__" => modify(g, &[], &["INBOX", "SPAM", "TRASH"])?,
                "INBOX" => modify(g, &["INBOX"], &["SPAM", "TRASH"])?,
                "SPAM" => modify(g, &["SPAM"], &["INBOX", "TRASH"])?,
                "TRASH" => {
                    g.message_trash(&e.key)?;
                }
                _ => modify(g, &[dest], &["INBOX", "SPAM", "TRASH"])?,
            }
        }
        // Deleting for good needs full mail access, which Shuttle does not ask for.
        "delete" => bail!(
            "Gmail empties Trash by itself after 30 days. To delete sooner, empty Trash in Gmail."
        ),
        "read" => modify(g, &[], &["UNREAD"])?,
        "unread" => modify(g, &["UNREAD"], &[])?,
        "star" => modify(g, &["STARRED"], &[])?,
        "unstar" => modify(g, &[], &["STARRED"])?,
        "add_label" => {
            let label = folder_id.context("Choose a label")?;
            modify(g, &[label], &[])?;
        }
        "remove_label" => {
            let label = folder_id.context("Choose a label")?;
            modify(g, &[], &[label])?;
        }
        _ => bail!("Unknown mail action"),
    }
    Ok(MailActionOutcome::default())
}

// ---------------------------------------------------------------- Gmail listing

const INLINE_BUDGET: u64 = 6 * 1024 * 1024;

fn gmail_header_block(part: &GmailMessagePayload, drop_encoding: bool) -> Vec<u8> {
    let mut block = String::new();
    for h in &part.headers {
        let skip = h.name.eq_ignore_ascii_case(mime::SIZE_HEADER)
            || (drop_encoding && h.name.eq_ignore_ascii_case("Content-Transfer-Encoding"));
        if !skip && !h.name.contains([':', '\r', '\n']) {
            let value = h.value.replace(['\r', '\n'], " ");
            block.push_str(&format!("{}: {value}\r\n", h.name));
        }
    }
    block.into_bytes()
}

fn decode_data(data: &str) -> Result<Vec<u8>> {
    Ok(URL_SAFE_NO_PAD.decode(data.trim_end_matches('='))?)
}

/// The attachment bytes a listing cannot do without: body text, invitations, inline pictures.
fn gmail_part(
    g: &mut GmailClientStd,
    id: &str,
    part: GmailMessagePayload,
    pictures: &mut u64,
    depth: usize,
) -> Result<Node> {
    ensure!(depth < 16, "Message is nested too deeply");
    let kind = part.mime_type.clone().unwrap_or_default().to_ascii_lowercase();
    if let Some(subtype) = kind.strip_prefix("multipart/") {
        let header = gmail_header_block(&part, true);
        let subtype = subtype.to_string();
        let children = part
            .parts
            .into_iter()
            .map(|child| gmail_part(g, id, child, pictures, depth + 1))
            .collect::<Result<_>>()?;
        return Ok(Node::Multi {
            header,
            subtype,
            children,
        });
    }
    let mut header = gmail_header_block(&part, true);
    let body = part.body.clone().unwrap_or_default();
    let size = u64::from(body.size);
    let data = match (&body.data, &body.attachment_id) {
        (Some(data), _) => Some(decode_data(data)?),
        (None, Some(attachment)) => {
            let inline_picture = kind.starts_with("image/")
                && part.header("Content-ID").is_some()
                && size <= 2 * 1024 * 1024
                && *pictures + size <= INLINE_BUDGET;
            let calendar = (kind == "text/calendar" || part.filename.ends_with(".ics"))
                && size <= 64 * 1024;
            let text = kind.starts_with("text/") && part.filename.is_empty();
            if inline_picture {
                *pictures += size;
            }
            if inline_picture || calendar || text {
                let out = g.run(GmailAttachmentGet::new(&g.auth, &g.user_id, id, attachment)?)?;
                Some(decode_data(out.response.data.as_deref().unwrap_or(""))?)
            } else {
                None
            }
        }
        (None, None) => Some(Vec::new()),
    };
    let body = match data {
        Some(bytes) => {
            header.extend_from_slice(b"Content-Transfer-Encoding: base64\r\n");
            let encoded = STANDARD.encode(bytes);
            let mut wrapped = Vec::with_capacity(encoded.len() + encoded.len() / 38);
            for line in encoded.as_bytes().chunks(76) {
                wrapped.extend_from_slice(line);
                wrapped.extend_from_slice(b"\r\n");
            }
            wrapped
        }
        None => {
            let size = mime::size_value(size);
            header.extend_from_slice(format!("{}: {size}\r\n", mime::SIZE_HEADER).as_bytes());
            Vec::new()
        }
    };
    Ok(Node::Leaf { header, body })
}

fn gmail_light(g: &mut GmailClientStd, id: &str) -> Result<Vec<u8>> {
    let message = g.message_get(id, GmailMessageFormat::Full, &[])?.response;
    let payload = message.payload.context("Missing mail content")?;
    Ok(mime::assemble(gmail_part(g, id, payload, &mut 0, 0)?))
}

/// Add or remove UNREAD on many messages with one request per thousand.
pub fn gmail_set_seen(g: &mut GmailClientStd, ids: &[String], read: bool) -> Result<()> {
    let unread = ["UNREAD".to_string()];
    let (add, remove): (&[String], &[String]) = if read {
        (&[], &unread)
    } else {
        (&unread, &[])
    };
    for chunk in ids.chunks(1000) {
        g.run(GmailMessagesBatchModify::new(&g.auth, &g.user_id, chunk, add, remove)?)?;
    }
    Ok(())
}

/// Graph `$batch`, twenty updates per request.
pub fn graph_set_seen(
    http: &mut send::Http,
    token: &str,
    user: &str,
    ids: &[String],
    read: bool,
) -> Result<()> {
    let base = "https://graph.microsoft.com/v1.0";
    let path = user.strip_prefix(base).context("Invalid Graph address")?;
    for chunk in ids.chunks(20) {
        let requests: Vec<Value> = chunk
            .iter()
            .enumerate()
            .map(|(at, id)| {
                let id: String = url::form_urlencoded::byte_serialize(id.as_bytes()).collect();
                json!({
                    "id": at.to_string(),
                    "method": "PATCH",
                    "url": format!("{path}/messages/{id}"),
                    "headers": {"Content-Type": "application/json"},
                    "body": {"isRead": read},
                })
            })
            .collect();
        let response = http(send::HttpRequest {
            method: "POST",
            url: format!("{base}/$batch"),
            token: Some(token),
            headers: vec![("Content-Type", "application/json".into())],
            body: &serde_json::to_vec(&json!({"requests": requests}))?,
        })?;
        ensure!(
            (200..300).contains(&response.status),
            "The mail server refused the update (HTTP {})",
            response.status
        );
        let body: Value = serde_json::from_slice(&response.body)?;
        // A message deleted meanwhile needs no update.
        ensure!(
            body["responses"].as_array().is_some_and(|all| all.iter().all(|r| {
                r["status"].as_u64().is_some_and(|s| s < 300 || s == 404)
            })),
            "The mail server could not update every message"
        );
    }
    Ok(())
}

const MAX_AVATAR_BYTES: u64 = 3 * 1024 * 1024;

/// The picture as a data URL; reads no more than the size limit.
pub(crate) fn read_image(mime: &str, body: impl std::io::Read) -> Option<String> {
    use std::io::Read;
    let mime = mime.split(';').next()?.trim();
    if !mime.starts_with("image/") {
        return None;
    }
    let mut bytes = Vec::new();
    body.take(MAX_AVATAR_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.is_empty() || bytes.len() as u64 > MAX_AVATAR_BYTES {
        return None;
    }
    Some(format!("data:{mime};base64,{}", STANDARD.encode(bytes)))
}

/// Refuses plain http, both for the first request and for redirects.
pub(crate) fn avatar_client() -> Option<reqwest::blocking::Client> {
    reqwest::blocking::Client::builder()
        .https_only(true)
        .timeout(Duration::from_secs(10))
        .build()
        .ok()
}

fn content_type(response: &reqwest::blocking::Response) -> String {
    response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_string()
}

/// The signed-in account's own profile photo, as a data URL for the sidebar avatar.
pub fn account_avatar(c: &Value, token: &str) -> Option<String> {
    if token.is_empty() || shared_mailbox(c).is_some() {
        return None;
    }
    let client = avatar_client()?;
    match field(c, "provider") {
        "gmail" => {
            let info: Value = client
                .get("https://openidconnect.googleapis.com/v1/userinfo")
                .bearer_auth(token)
                .send()
                .ok()?
                .error_for_status()
                .ok()?
                .json()
                .ok()?;
            let picture = info.get("picture")?.as_str()?.to_string();
            let response = client
                .get(&picture)
                .send()
                .ok()?
                .error_for_status()
                .ok()?;
            read_image(&content_type(&response), response)
        }
        "graph" => {
            let response = client
                .get("https://graph.microsoft.com/v1.0/me/photo/$value")
                .bearer_auth(token)
                .send()
                .ok()?;
            if !response.status().is_success() {
                return None;
            }
            read_image(&content_type(&response), response)
        }
        _ => None,
    }
}
