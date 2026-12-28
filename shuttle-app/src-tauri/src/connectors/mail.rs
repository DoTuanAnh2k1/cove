//! What only email needs: who a mail is from, how long a send may take, the order of draft
//! saves, forwarded attachments, invitations and unsubscribing.

use super::forward::{ForwardAttachment, ForwardEmail};
use super::{mail_addresses, ConnectorManager};
use crate::connectors::protocol::ConnectorRequest;
use crate::models::{
    Account, EmailAccountSettings, EmailAttachmentInput, Message, UnsubscribeOutcome,
};
use parking_lot::Mutex;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::oneshot;
use uuid::Uuid;

/// Account metadata key holding `EmailAccountSettings`.
const SETTINGS_KEY: &str = "email_settings";
const SIGNATURE_LIMIT: usize = 256 * 1024;
const MAX_ALIASES: usize = 50;
/// Base64 bytes of draft attachments kept in memory, across all conversations.
const DRAFT_CACHE_BYTES: usize = 40 * 1024 * 1024;
const DRAFT_CACHE_ENTRIES: usize = 8;

pub(super) const NO_ANSWER: &str = "send_uncertain: The mail server did not answer in time, so \
    the mail may or may not have been sent. Check your Sent folder before sending it again.";

/// What a rich send carries besides text, recipients and files.
#[derive(Debug, Clone, Default)]
pub struct EmailExtras {
    /// Alias (or shared mailbox) to send as; unset is the account address.
    pub from_address: Option<String>,
    /// Display names for To/Cc, keyed by lowercase address.
    pub recipient_names: BTreeMap<String, String>,
    /// The row id the caller chose (a UUID), so that it knows the mail's row before the send
    /// starts and that asking twice never sends twice.
    pub client_message_id: Option<String>,
}

#[derive(Default)]
pub(super) struct MailState {
    /// One per conversation, held across every draft save, send and delete.
    locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// Bumped by a send or discard: a save that was asked for earlier must then do nothing.
    epochs: Mutex<HashMap<String, u64>>,
    drafts: Mutex<DraftCache>,
    /// The files of a forwarded mail, so an autosave does not read them again. Keyed by chat,
    /// original and left-out files.
    forwarded: Mutex<DraftCache>,
    /// Draft saves given up on, by request id: (account, conversation, epoch). A draft the
    /// provider still creates for one is adopted, or deleted if the mail has moved on.
    pub(super) late_drafts: Mutex<HashMap<String, (String, String, u64)>>,
    /// Accounts whose new aliases wait for the last pending send to settle.
    stale_aliases: Mutex<std::collections::HashSet<String>>,
}

impl MailState {
    pub(super) fn lock(&self, conversation_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.locks
            .lock()
            .entry(conversation_id.to_string())
            .or_default()
            .clone()
    }

    pub(super) fn epoch(&self, conversation_id: &str) -> u64 {
        *self.epochs.lock().get(conversation_id).unwrap_or(&0)
    }

    /// The mail is being sent or thrown away: pending saves are stale and its files can go.
    pub(super) fn supersede(&self, conversation_id: &str) {
        *self
            .epochs
            .lock()
            .entry(conversation_id.to_string())
            .or_default() += 1;
        self.drafts.lock().remove(conversation_id);
        self.forwarded
            .lock()
            .0
            .retain(|d| d.conversation_id.split('\n').next() != Some(conversation_id));
    }

    pub(super) fn keep_attachments(
        &self,
        account_id: &str,
        conversation_id: &str,
        files: &[EmailAttachmentInput],
    ) {
        self.drafts.lock().put(account_id, conversation_id, files);
    }

    pub(super) fn attachments(&self, conversation_id: &str) -> Option<Vec<EmailAttachmentInput>> {
        self.drafts.lock().get(conversation_id)
    }

    pub(super) fn forget_account(&self, account_id: &str) {
        self.drafts.lock().0.retain(|d| d.account_id != account_id);
        self.forwarded.lock().0.retain(|d| d.account_id != account_id);
    }
}

struct CachedDraft {
    account_id: String,
    conversation_id: String,
    files: Vec<EmailAttachmentInput>,
}

impl CachedDraft {
    fn bytes(&self) -> usize {
        self.files.iter().map(|f| f.data_base64.len()).sum()
    }
}

#[derive(Default)]
struct DraftCache(VecDeque<CachedDraft>);

impl DraftCache {
    fn remove(&mut self, conversation_id: &str) {
        self.0.retain(|d| d.conversation_id != conversation_id);
    }

    fn put(&mut self, account_id: &str, conversation_id: &str, files: &[EmailAttachmentInput]) {
        self.remove(conversation_id);
        self.0.push_back(CachedDraft {
            account_id: account_id.to_string(),
            conversation_id: conversation_id.to_string(),
            files: files.to_vec(),
        });
        while self.0.len() > DRAFT_CACHE_ENTRIES
            || self.0.iter().map(CachedDraft::bytes).sum::<usize>() > DRAFT_CACHE_BYTES
        {
            self.0.pop_front();
        }
    }

    fn get(&self, conversation_id: &str) -> Option<Vec<EmailAttachmentInput>> {
        self.0
            .iter()
            .find(|d| d.conversation_id == conversation_id)
            .map(|d| d.files.clone())
    }
}

/// How long the connector may wait before it starts a send of `bytes`, and how long the core
/// waits for the answer: the start window plus the transfer itself on a slow line.
pub(super) fn send_timing(bytes: usize) -> (Duration, Duration) {
    let bytes = bytes as u64;
    let start = Duration::from_secs((90 + bytes / 200_000).min(600));
    let wait = start + Duration::from_secs((60 + bytes / 100_000).min(600));
    (start, wait)
}

/// The message id a reply's request id names: a deliberate resend adds `#<attempt>`.
pub(super) fn row_of(request_id: &str) -> &str {
    request_id.split('#').next().unwrap_or(request_id)
}

/// A bare `local@domain`, lowercased; `None` for anything else.
pub(crate) fn plain_address(raw: &str) -> Option<String> {
    let value = raw.trim().to_lowercase();
    let (local, domain) = value.split_once('@')?;
    let bad = |c: char| c.is_whitespace() || c.is_control() || ",;:<>\"()[]\\".contains(c);
    (!local.is_empty()
        && !domain.is_empty()
        && !domain.contains('@')
        && value.len() <= 320
        && !value.contains(bad))
    .then_some(value)
}

fn clean_name(raw: &str) -> String {
    raw.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_string()
}

/// Names for the To/Cc headers. Bcc addresses are left out so their names go nowhere.
pub(super) fn header_names(
    names: &BTreeMap<String, String>,
    bcc: &[String],
) -> BTreeMap<String, String> {
    names
        .iter()
        .map(|(address, name)| (address.trim().to_lowercase(), clean_name(name)))
        .filter(|(address, name)| !name.is_empty() && !bcc.contains(address))
        .collect()
}

pub(super) fn email_settings(account: &Account) -> EmailAccountSettings {
    account
        .metadata
        .get(SETTINGS_KEY)
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default()
}

/// The From display name: the chosen one, else the account's name unless that is an address.
pub(super) fn from_name(account: &Account) -> Option<String> {
    let chosen = clean_name(&email_settings(account).display_name);
    if !chosen.is_empty() {
        return Some(chosen);
    }
    let name = clean_name(&account.name);
    (!name.is_empty() && !name.contains('@')).then_some(name)
}

/// The `mailto:` target of a List-Unsubscribe header.
fn parse_mailto(raw: &str) -> Option<(String, String, String)> {
    let url = reqwest::Url::parse(raw).ok()?;
    if url.scheme() != "mailto" {
        return None;
    }
    // Not `query_pairs`: in a mailto URL `+` is a plus sign, not a space.
    let decode = |s: &str| {
        let bytes = s.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut i = 0;
        while i < bytes.len() {
            let hex = (bytes[i] == b'%')
                .then(|| s.get(i + 1..i + 3))
                .flatten()
                .and_then(|h| u8::from_str_radix(h, 16).ok());
            out.push(hex.unwrap_or(bytes[i]));
            i += if hex.is_some() { 3 } else { 1 };
        }
        String::from_utf8_lossy(&out).into_owned()
    };
    // The sender of the list mail wrote this link: one recipient, a short one-line subject and a
    // short plain body are all it may choose.
    let address = plain_address(decode(url.path()).split(',').next()?)?;
    let mut subject = "unsubscribe".to_string();
    let mut body = "unsubscribe".to_string();
    for pair in url.query().unwrap_or("").split('&') {
        let Some((key, value)) = pair.split_once('=') else {
            continue;
        };
        match key.to_ascii_lowercase().as_str() {
            "subject" => subject = clean_name(&decode(value)).chars().take(200).collect(),
            "body" => {
                body = decode(value)
                    .chars()
                    .filter(|c| *c == '\n' || !c.is_control())
                    .take(500)
                    .collect()
            }
            _ => {}
        }
    }
    Some((address, subject, body))
}

/// An https URL whose host has only public addresses, with the address to connect to.
async fn public_https(raw: &str) -> Result<(reqwest::Url, Option<(String, SocketAddr)>), String> {
    let refused = || "This unsubscribe link is not a safe public address".to_string();
    let url = reqwest::Url::parse(raw).map_err(|_| refused())?;
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
        return Err(refused());
    }
    let port = url.port_or_known_default().ok_or_else(refused)?;
    let host = url.host_str().ok_or_else(refused)?.to_string();
    let literal = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .parse::<IpAddr>()
        .ok();
    let addresses: Vec<SocketAddr> = match literal {
        Some(ip) => vec![SocketAddr::new(ip, port)],
        None => tokio::net::lookup_host((host.as_str(), port))
            .await
            .map_err(|e| format!("The unsubscribe address could not be found: {e}"))?
            .collect(),
    };
    if addresses.is_empty()
        || addresses
            .iter()
            .any(|a| !crate::link_preview::is_public_ip(a.ip()))
    {
        return Err(refused());
    }
    // Pinned, so a second lookup cannot answer with a private address.
    let pin = literal.is_none().then(|| (host, addresses[0]));
    Ok((url, pin))
}

fn unsubscribe_client(pin: Option<(String, SocketAddr)>) -> Result<reqwest::Client, String> {
    let mut builder = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(10))
        .no_proxy();
    if let Some((host, address)) = pin {
        builder = builder.resolve(&host, address);
    }
    builder.build().map_err(|e| e.to_string())
}

/// The RFC 8058 one-click POST. A redirect is never followed: the person finishes it in the
/// browser instead.
async fn post_one_click(
    client: &reqwest::Client,
    url: reqwest::Url,
) -> Result<UnsubscribeOutcome, String> {
    let response = client
        .post(url.clone())
        .header(
            reqwest::header::CONTENT_TYPE,
            "application/x-www-form-urlencoded",
        )
        .body("List-Unsubscribe=One-Click")
        .send()
        .await
        .map_err(|e| format!("The unsubscribe request failed: {e}"))?;
    let status = response.status();
    if status.is_redirection() {
        return Ok(UnsubscribeOutcome {
            done: false,
            open_url: Some(url.to_string()),
        });
    }
    if !status.is_success() {
        return Err(format!(
            "The sender refused the unsubscribe request ({status})"
        ));
    }
    Ok(UnsubscribeOutcome {
        done: true,
        open_url: None,
    })
}

impl ConnectorManager {
    fn email_account(&self, account_id: &str) -> Result<Account, String> {
        let account = self.db.get_account(account_id).map_err(|e| e.to_string())?;
        if account.connector_id != "email" {
            return Err("This is not an email account".into());
        }
        Ok(account)
    }

    /// The address a mail goes out from: the account's, or one of the person's other ones.
    pub(super) fn sender_address(
        &self,
        account: &Account,
        requested: Option<&str>,
    ) -> Result<Option<String>, String> {
        let Some(wanted) = requested.map(str::trim).filter(|s| !s.is_empty()) else {
            return Ok(None);
        };
        let same = |other: &str| other.trim().eq_ignore_ascii_case(wanted);
        if account.identity.as_deref().is_some_and(same) {
            return Ok(None);
        }
        if email_settings(account).aliases.iter().any(|a| same(a))
            || crate::secrets::load(&self.data_dir, &account.id)["shared_mailbox"]
                .as_str()
                .is_some_and(same)
        {
            return Ok(Some(wanted.to_lowercase()));
        }
        Err(format!("{wanted} is not one of this account's addresses"))
    }

    pub fn get_email_account_settings(
        &self,
        account_id: &str,
    ) -> Result<EmailAccountSettings, String> {
        Ok(email_settings(&self.email_account(account_id)?))
    }

    pub fn set_email_account_settings(
        self: &Arc<Self>,
        account_id: &str,
        mut settings: EmailAccountSettings,
    ) -> Result<(), String> {
        let account = self.email_account(account_id)?;
        settings.display_name = settings.display_name.trim().to_string();
        if settings.display_name.chars().count() > 200
            || settings.display_name.chars().any(char::is_control)
        {
            return Err("The display name must be one line of at most 200 characters".into());
        }
        if settings.signature_html.len() > SIGNATURE_LIMIT {
            return Err("The signature is too long (256 KB at most)".into());
        }
        let mut aliases: Vec<String> = Vec::new();
        for raw in settings.aliases.iter().filter(|a| !a.trim().is_empty()) {
            let alias = plain_address(raw)
                .ok_or_else(|| format!("{} is not a plain email address", raw.trim()))?;
            if !aliases.contains(&alias) {
                aliases.push(alias);
            }
        }
        if aliases.len() > MAX_ALIASES {
            return Err(format!("At most {MAX_ALIASES} aliases"));
        }
        let changed = email_settings(&account).aliases != aliases;
        settings.aliases = aliases;
        let value = serde_json::to_value(&settings).map_err(|e| e.to_string())?;
        self.db
            .set_account_metadata_value(account_id, SETTINGS_KEY, &value)
            .map_err(|e| e.to_string())?;
        if changed {
            self.mail.stale_aliases.lock().insert(account_id.to_string());
            self.push_stale_aliases()?;
        }
        Ok(())
    }

    /// The connector learns the aliases when it signs in. Not while a send is waiting: signing
    /// in again replaces the worker that owns it, so this is tried again after each send.
    pub(super) fn push_stale_aliases(&self) -> Result<(), String> {
        if !self.pending_sends.lock().is_empty() {
            return Ok(());
        }
        let stale = std::mem::take(&mut *self.mail.stale_aliases.lock());
        for account_id in stale {
            if self.is_running(&account_id) {
                let credentials = crate::secrets::load(&self.data_dir, &account_id);
                self.attach_to_running("email", &account_id, credentials)?;
            }
        }
        Ok(())
    }

    /// The files of the mail being forwarded, downloaded. Any that cannot be had fails the
    /// whole forward rather than sending a mail that silently lacks it.
    pub(super) async fn original_attachments(
        self: &Arc<Self>,
        mail: &ForwardEmail,
        skip: &[usize],
    ) -> Result<Vec<(ForwardAttachment, String)>, String> {
        let account = self
            .db
            .conversation_account(&mail.conversation_id)
            .map_err(|e| e.to_string())?;
        let mut found = Vec::new();
        for attachment in mail.attachments.iter().filter(|a| !skip.contains(&a.index)) {
            let path = self.original_file(&account, mail, attachment).await?;
            found.push((attachment.clone(), path));
        }
        Ok(found)
    }

    async fn original_file(
        self: &Arc<Self>,
        account: &str,
        mail: &ForwardEmail,
        attachment: &ForwardAttachment,
    ) -> Result<String, String> {
        let missing = |why: &str| {
            format!(
                "Attachment {} could not be downloaded: {why}",
                attachment.filename
            )
        };
        let parent = mail
            .remote_id
            .as_deref()
            .filter(|id| !id.is_empty())
            .ok_or_else(|| missing("the original has not synced yet"))?;
        let row = self
            .db
            .email_attachment_row(&mail.conversation_id, parent, attachment.index as u64)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| missing("it has not synced yet"))?;
        let cached = row.metadata["media_path"]
            .as_str()
            .filter(|p| std::path::Path::new(p).is_file());
        match cached {
            Some(path) => Ok(path.to_string()),
            None => self
                .cached_media_path(account, &row)
                .await
                .map_err(|e| missing(&e)),
        }
    }

    /// The forwarded mail's files for a provider draft. One that cannot be had is left out,
    /// because saving the text matters more; sending still insists on all of them. `None` when
    /// the draft was sent or discarded in the meantime.
    pub(super) async fn draft_forward_files(
        self: &Arc<Self>,
        account_id: &str,
        conversation_id: &str,
        original: &str,
        skip: &[usize],
        epoch: u64,
    ) -> Option<Vec<EmailAttachmentInput>> {
        let key = format!("{conversation_id}\n{original}\n{skip:?}");
        if let Some(files) = self.mail.forwarded.lock().get(&key) {
            return Some(files);
        }
        let fetch = async {
            let mut files = Vec::new();
            let mut complete = true;
            let mail = match self.mail_to_forward(account_id, conversation_id, original) {
                Ok(mail) => mail,
                Err(e) => {
                    tracing::warn!("draft saved without the forwarded files: {e}");
                    return (files, false);
                }
            };
            for attachment in mail.attachments.iter().filter(|a| !skip.contains(&a.index)) {
                let read = async {
                    let path = self.original_file(account_id, &mail, attachment).await?;
                    Self::read_attachments(vec![(attachment.clone(), path)]).await
                };
                match read.await {
                    Ok(file) => files.extend(file),
                    Err(e) => {
                        complete = false;
                        tracing::warn!("draft saved without a forwarded file: {e}");
                    }
                }
            }
            (files, complete)
        };
        let superseded = async {
            while self.mail.epoch(conversation_id) == epoch {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        };
        tokio::select! {
            (files, complete) = fetch => {
                if complete && self.mail.epoch(conversation_id) == epoch {
                    self.mail.forwarded.lock().put(account_id, &key, &files);
                }
                Some(files)
            }
            _ = superseded => None,
        }
    }

    pub(super) async fn read_attachments(
        files: Vec<(ForwardAttachment, String)>,
    ) -> Result<Vec<EmailAttachmentInput>, String> {
        let mut out = Vec::with_capacity(files.len());
        for (attachment, path) in files {
            let bytes = tokio::fs::read(&path).await.map_err(|e| {
                format!("Attachment {} could not be read: {e}", attachment.filename)
            })?;
            out.push(EmailAttachmentInput {
                filename: attachment.filename,
                mime: (!attachment.mime.is_empty()).then_some(attachment.mime),
                data_base64: crate::crypto::encode_base64(&bytes),
            });
        }
        Ok(out)
    }

    /// A stored mail of this account, preferably from `conversation_id`.
    pub(super) fn mail_to_forward(
        &self,
        account_id: &str,
        conversation_id: &str,
        message_id: &str,
    ) -> Result<ForwardEmail, String> {
        let message = match self.db.get_message(conversation_id, message_id) {
            Ok(message) => message,
            Err(_) => {
                let other = self
                    .db
                    .conversation_of_message(account_id, message_id)
                    .map_err(|e| e.to_string())?
                    .ok_or("The message being forwarded no longer exists")?;
                self.db
                    .get_message(&other, message_id)
                    .map_err(|e| e.to_string())?
            }
        };
        match super::forward::forward_item(&message)? {
            super::forward::ForwardItem::Email(mail) => Ok(mail),
            _ => Err("The forwarded message is not an email".into()),
        }
    }

    fn mail_message(
        &self,
        conversation_id: &str,
        message_id: &str,
    ) -> Result<(Account, String, Message), String> {
        let conv = self
            .db
            .get_conversation(conversation_id)
            .map_err(|e| e.to_string())?;
        let account = self.email_account(&conv.account_id)?;
        let message = self
            .db
            .get_message(conversation_id, message_id)
            .map_err(|e| e.to_string())?;
        Ok((account, conv.remote_id, message))
    }

    pub async fn respond_email_invite(
        self: &Arc<Self>,
        conversation_id: &str,
        message_id: &str,
        response: &str,
    ) -> Result<(), String> {
        if !matches!(response, "accepted" | "tentative" | "declined") {
            return Err("Choose accept, maybe or decline".into());
        }
        let (account, remote, message) = self.mail_message(conversation_id, message_id)?;
        let invite = &message.metadata["email_invite"];
        let ics = invite["ics"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("This mail has no invitation to answer")?;
        let message_remote = message
            .remote_id
            .clone()
            .filter(|id| !id.is_empty())
            .ok_or("The message has not synced yet")?;
        // Answer as the address that was invited.
        let invited = invite["attendees"].as_array().and_then(|list| {
            email_settings(&account).aliases.into_iter().find(|alias| {
                list.iter().any(|a| {
                    a["email"]
                        .as_str()
                        .is_some_and(|e| e.eq_ignore_ascii_case(alias))
                })
            })
        });
        self.ensure_running(&account.id)?;
        let request_id = Uuid::new_v4().to_string();
        let request = ConnectorRequest::RespondInvite {
            account_id: account.id.clone(),
            conversation_id: remote.clone(),
            message_id: message_remote.clone(),
            response: response.to_string(),
            ics: ics.to_string(),
            from_name: from_name(&account),
            from_address: invited,
            request_id: request_id.clone(),
        };
        self.request_reply(&account.id, request_id, request, Duration::from_secs(150))
            .await?;
        let patch = serde_json::json!({ "email_invite_response": response });
        if let Some(message) = self
            .db
            .merge_message_metadata_by_remote(&account.id, &remote, &message_remote, &patch)
            .map_err(|e| e.to_string())?
        {
            self.emit(
                "message.updated",
                serde_json::json!({
                    "account_id": account.id,
                    "conversation_id": conversation_id,
                    "message": message,
                }),
            );
        }
        Ok(())
    }

    pub async fn unsubscribe_email(
        self: &Arc<Self>,
        conversation_id: &str,
        message_id: &str,
    ) -> Result<UnsubscribeOutcome, String> {
        let (account, _, message) = self.mail_message(conversation_id, message_id)?;
        let options = &message.metadata["email_unsubscribe"];
        let http = options["http"]
            .as_str()
            .filter(|u| u.starts_with("https://"));
        if let (true, Some(url)) = (options["one_click"].as_bool() == Some(true), http) {
            let (url, pin) = public_https(url).await?;
            return post_one_click(&unsubscribe_client(pin)?, url).await;
        }
        if let Some((to, subject, body)) = options["mailto"].as_str().and_then(parse_mailto) {
            self.send_unthreaded_mail(&account, &to, &subject, &body)
                .await?;
            return Ok(UnsubscribeOutcome {
                done: true,
                open_url: None,
            });
        }
        let url = http.ok_or("This mail has no unsubscribe link")?;
        Ok(UnsubscribeOutcome {
            done: false,
            open_url: Some(url.to_string()),
        })
    }

    /// Send a mail that belongs to no open chat; the Sent copy syncs like any other mail.
    async fn send_unthreaded_mail(
        self: &Arc<Self>,
        account: &Account,
        to: &str,
        subject: &str,
        body: &str,
    ) -> Result<(), String> {
        let to = mail_addresses(Some(vec![to.to_string()]));
        if to.is_empty() {
            return Err("The unsubscribe address is not valid".into());
        }
        self.ensure_running(&account.id)?;
        let request_id = Uuid::new_v4().to_string();
        let (start, wait) = send_timing(body.len());
        let (tx, rx) = oneshot::channel();
        self.pending_sends.lock().insert(request_id.clone(), tx);
        let sent = self.send_to_connector(
            &account.id,
            &ConnectorRequest::SendMessage {
                account_id: account.id.clone(),
                conversation_id: format!("compose:{request_id}:{}", to[0]),
                text: body.to_string(),
                reply_to_id: None,
                reply_to_sender: None,
                request_id: Some(request_id.clone()),
                forwarded: false,
                html: None,
                subject: Some(subject.to_string()),
                attachments: vec![],
                to,
                cc: vec![],
                bcc: vec![],
                draft_id: None,
                delivery_receipt: false,
                read_receipt: false,
                expires_at: Some(chrono::Utc::now().timestamp_millis() + start.as_millis() as i64),
                from_name: from_name(account),
                from_address: None,
                recipient_names: BTreeMap::new(),
            },
        );
        if let Err(e) = sent {
            self.forget_send(&request_id);
            return Err(e);
        }
        let answer = tokio::time::timeout(wait, rx).await;
        self.forget_send(&request_id);
        match answer {
            Ok(Ok(result)) => result.map(drop),
            _ => Err(NO_ANSWER.into()),
        }
    }
}

#[cfg(test)]
mod tests;
