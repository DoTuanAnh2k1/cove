mod forward;
mod message_ops;
mod process_lock;
pub(crate) mod process_tree;
mod mail;
pub use mail::EmailExtras;
mod protocol;
pub(crate) mod restore_key;
mod whatsapp_mutes;

pub use forward::{ForwardResult, ForwardTarget};
pub use message_ops::{message_actions, MessageOpResult};
pub use protocol::*;

use crate::components::ComponentManager;
use crate::config::ConfigStore;
use crate::db::Database;
use crate::models::*;
use crate::notifications;
use crate::telemetry::TelemetryManager;
use chrono::{DateTime, Utc};
use parking_lot::Mutex;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{broadcast, mpsc, oneshot};
use uuid::Uuid;

#[derive(Clone, serde::Serialize)]
pub struct AppEvent {
    pub kind: String,
    pub payload: serde_json::Value,
}

struct RunningConnector {
    child: Child,
    tx: mpsc::UnboundedSender<String>,
    generation: u64,
    /// Shuttle account ids attached to this one sidecar process.
    accounts: HashSet<String>,
}

pub struct ConnectorManager {
    db: Arc<Database>,
    config: Arc<ConfigStore>,
    telemetry: Arc<TelemetryManager>,
    /// Keyed by `connector_id` (whatsapp, telegram, …), not account id.
    processes: Mutex<HashMap<String, RunningConnector>>,
    do_not_restart: Mutex<HashSet<String>>,
    sleeping: Mutex<HashSet<String>>,
    last_activity: Mutex<HashMap<String, Instant>>,
    last_check: Mutex<HashMap<String, Instant>>,
    active_account: Mutex<Option<String>>,
    start_lock: Mutex<()>,
    generation: AtomicU64,
    event_tx: broadcast::Sender<AppEvent>,
    components: Arc<ComponentManager>,
    data_dir: PathBuf,
    /// Message ops / draft saves waiting for the connector's `ok` / `error`, by request id.
    pending_ops: Mutex<HashMap<String, oneshot::Sender<Result<Option<String>, String>>>>,
    /// Email sends waiting for the connector's actual send result, by message id.
    pending_sends: Mutex<HashMap<String, oneshot::Sender<Result<String, String>>>>,
    /// Session revokes waiting for the connector's `session_revoked` reply, by account id.
    pending_revokes: Mutex<HashMap<String, oneshot::Sender<SessionRevokeOutcome>>>,
    /// Every live call. For one this core placed, the link lets a connector that names its calls
    /// itself still answer the UI's hangup and muting. Entries leave on `call.ended` /
    /// `call.error`, or when the connector behind them goes away.
    calls: Mutex<Vec<CallLink>>,
    /// Per connector: when its sidecar last exited and how many exits in a row came soon after
    /// the previous one. Drives the restart backoff so a sidecar that dies on start can't loop.
    crash_streak: Mutex<HashMap<String, (Instant, u32)>>,
    mail: mail::MailState,
}

/// One live call. For a call placed here the core mints the id the UI carries, while the connector usually
/// tracks the same call under an id of its own (`ntgcalls` and signal-cli both do). Requests are
/// translated toward the connector, events toward the UI, so both sides keep their own id.
#[derive(Debug, Clone, PartialEq, Eq)]
struct CallLink {
    account_id: String,
    /// The id the UI carries, and the one every `call.*` event is rewritten to.
    call_id: String,
    /// The connector's own id, learned from its first event about this call. `None` while the
    /// connector has not spoken yet.
    connector_call_id: Option<String>,
    /// The conversation as the local database names it, and as `CallState` reports it.
    conversation_id: String,
    /// The conversation as the network names it.
    remote_conversation_id: String,
}

/// Points a connector's `call.*` payload at the ids the UI and the database use. Returns the
/// core call id when the payload was about a known call. An id decides; the chat only does for a
/// call the connector has not named yet, so a late event about an earlier call in the same chat
/// never lands on the new one.
fn adopt_call_ids(
    links: &mut [CallLink],
    account_id: &str,
    payload: &mut serde_json::Value,
) -> Option<String> {
    let object = payload.as_object_mut()?;
    let field = |name: &str| {
        object
            .get(name)
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string()
    };
    let connector_call_id = field("call_id");
    // The core id a connector got with `start_call` and repeats with its own.
    let client_call_id = field("client_call_id");
    let conversation_id = field("conversation_id");
    let inbound = field("direction") == "inbound";
    let mine = |link: &CallLink| link.account_id == account_id;
    let by_id = links.iter().position(|link| {
        mine(link)
            && (link.call_id == client_call_id
                || (!connector_call_id.is_empty()
                    && (connector_call_id == link.call_id
                        || link.connector_call_id.as_deref()
                            == Some(connector_call_id.as_str()))))
    });
    let by_chat = || {
        if inbound || !client_call_id.is_empty() || conversation_id.is_empty() {
            return None;
        }
        links.iter().position(|link| {
            mine(link)
                && (link.connector_call_id.is_none() || connector_call_id.is_empty())
                && (conversation_id == link.conversation_id
                    || conversation_id == link.remote_conversation_id)
        })
    };
    let index = by_id.or_else(by_chat)?;
    let link = &mut links[index];
    if link.connector_call_id.is_none() && !connector_call_id.is_empty() {
        link.connector_call_id = Some(connector_call_id);
    }
    let call_id = link.call_id.clone();
    let conversation_id = link.conversation_id.clone();
    object.insert("call_id".into(), serde_json::json!(call_id));
    object.insert("conversation_id".into(), serde_json::json!(conversation_id));
    Some(link.call_id.clone())
}

/// Remembers a call the connector reported and this core did not place, so it can be ended if
/// the connector goes away without saying so.
fn remember_call(links: &mut Vec<CallLink>, account_id: &str, payload: &serde_json::Value) {
    let field = |name: &str| payload.get(name).and_then(|v| v.as_str()).unwrap_or_default();
    let call_id = field("call_id");
    if call_id.is_empty() {
        return;
    }
    links.push(CallLink {
        account_id: account_id.to_string(),
        call_id: call_id.to_string(),
        connector_call_id: Some(call_id.to_string()),
        conversation_id: field("conversation_id").to_string(),
        remote_conversation_id: field("conversation_id").to_string(),
    });
}

/// The id to address a call with when talking to the connector: its own once known, otherwise
/// the id given (an inbound call, which the connector named itself).
fn connector_call_id(links: &[CallLink], call_id: &str) -> String {
    links
        .iter()
        .find(|link| link.call_id == call_id)
        .and_then(|link| link.connector_call_id.clone())
        .unwrap_or_else(|| call_id.to_string())
}

/// What a "sign out everywhere" got out of the network. Only `Revoked` means the network
/// confirmed the session is invalid; the shutdown of the local session happens either way.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SessionRevokeOutcome {
    pub status: SessionRevokeStatus,
    pub message: String,
}

/// Exits closer together than this count as one crash loop.
const CRASH_WINDOW: Duration = Duration::from_secs(90);
/// After this many quick exits in a row, stop restarting and show an error instead.
const MAX_QUICK_EXITS: u32 = 6;

const NO_REPLY: &str = "The mail server did not answer in time";

fn unix_millis_after(delay: Duration) -> i64 {
    Utc::now().timestamp_millis() + delay.as_millis() as i64
}

fn name_addresses(list: &mut serde_json::Value, names: &BTreeMap<String, String>) {
    for item in list.as_array_mut().into_iter().flatten() {
        let name = item["email"]
            .as_str()
            .and_then(|email| names.get(&email.to_lowercase()));
        if let Some(name) = name.filter(|_| item["name"].as_str().is_none_or(str::is_empty)) {
            item["name"] = serde_json::json!(name);
        }
    }
}

/// Wait before restart number `streak` (1-based): 2 s, 4 s, 8 s, 16 s, then 30 s.
fn restart_delay(streak: u32) -> Duration {
    Duration::from_secs((2u64 << streak.saturating_sub(1).min(4)).min(30))
}

/// Clean and deduplicate explicit recipient addresses from the composer.
fn mail_addresses(list: Option<Vec<String>>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for raw in list.unwrap_or_default() {
        let value = raw.trim().trim_matches(['<', '>']).to_lowercase();
        if value.is_empty()
            || value.len() > 320
            || !value.contains('@')
            || value.contains(['\r', '\n', ' ', '\t', ',', ';', '<', '>'])
        {
            continue;
        }
        if !out.iter().any(|existing| existing == &value) {
            out.push(value);
        }
    }
    out
}

fn address_meta(list: &[String]) -> serde_json::Value {
    serde_json::Value::Array(
        list.iter()
            .map(|email| serde_json::json!({ "name": "", "email": email }))
            .collect(),
    )
}

fn mail_thread_title(subject: &str) -> String {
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

fn meta_email(list: Option<&serde_json::Value>, own: &str) -> Option<String> {
    let list = list?.as_array()?;
    for item in list {
        let raw = if let Some(object) = item.as_object() {
            object.get("email").and_then(|v| v.as_str()).unwrap_or("")
        } else {
            item.as_str().unwrap_or("")
        };
        let email = raw.trim().to_lowercase();
        if email.is_empty()
            || email == own
            || !email.contains('@')
            || email.contains(['\r', '\n', ' ', '\t', ',', ';', '<', '>'])
        {
            continue;
        }
        return Some(email);
    }
    None
}

/// Address for forwarding into an existing email chat: a fresh compose keeps its typed address,
/// while a synced thread answers like Reply (the other side of its newest message).
fn email_forward_recipient(
    db: &Database,
    own_email: &str,
    conversation: &Conversation,
) -> Result<String, String> {
    if let Some(address) = conversation
        .remote_id
        .strip_prefix("compose:")
        .and_then(|s| s.split_once(':'))
        .map(|(_, address)| address.trim())
        .filter(|address| address.contains('@'))
    {
        return Ok(address.to_string());
    }
    let own = own_email.trim().to_lowercase();
    let page = db
        .message_page(&conversation.id, &MessageAnchor::Newest, 1)
        .map_err(|e| e.to_string())?;
    if let Some(message) = page.messages.last() {
        let reply_to = message.metadata.get("email_reply_to");
        let from = message.metadata.get("email_from");
        let to = message.metadata.get("email_to");
        let candidate = if message.direction == MessageDirection::Inbound {
            meta_email(reply_to, &own).or_else(|| meta_email(from, &own))
        } else {
            meta_email(to, &own).or_else(|| meta_email(from, &own))
        };
        if let Some(address) = candidate {
            return Ok(address);
        }
    }
    let title = conversation.title.trim();
    if title.contains('@') && !title.contains([' ', ',', ';', '<', '>']) {
        return Ok(title.to_lowercase());
    }
    Err("That email chat has no recipient address. Start a new email instead.".into())
}

impl ConnectorManager {
    pub fn new(
        db: Arc<Database>,
        config: Arc<ConfigStore>,
        data_dir: PathBuf,
        telemetry: Arc<TelemetryManager>,
        components: Arc<ComponentManager>,
        event_tx: broadcast::Sender<AppEvent>,
    ) -> Self {
        process_tree::init();
        crate::crypto::init(&data_dir);
        Self {
            db,
            config,
            telemetry,
            processes: Mutex::new(HashMap::new()),
            do_not_restart: Mutex::new(HashSet::new()),
            sleeping: Mutex::new(HashSet::new()),
            last_activity: Mutex::new(HashMap::new()),
            last_check: Mutex::new(HashMap::new()),
            active_account: Mutex::new(None),
            start_lock: Mutex::new(()),
            generation: AtomicU64::new(0),
            event_tx,
            components,
            data_dir,
            pending_ops: Mutex::new(HashMap::new()),
            pending_sends: Mutex::new(HashMap::new()),
            pending_revokes: Mutex::new(HashMap::new()),
            calls: Mutex::new(Vec::new()),
            mail: Default::default(),
            crash_streak: Mutex::new(HashMap::new()),
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<AppEvent> {
        self.event_tx.subscribe()
    }

    pub fn data_dir(&self) -> &PathBuf {
        &self.data_dir
    }

    /// Removes accounts whose setup never finished (the app closed or crashed mid-login).
    fn drop_abandoned_setups(&self) {
        let Ok(ids) = self.db.setup_pending_account_ids() else {
            return;
        };
        for id in ids {
            let connector_id = self
                .db
                .get_account(&id)
                .map(|a| a.connector_id)
                .unwrap_or_default();
            tracing::info!("dropping account {id}: its login never completed");
            self.wipe_account(&id, &connector_id);
            let _ = self.db.delete_account(&id);
        }
    }

    pub fn resume_saved_accounts(self: &Arc<Self>) {
        self.drop_abandoned_setups();
        let accounts = match self.db.list_accounts() {
            Ok(accounts) => accounts,
            Err(e) => {
                tracing::warn!("resume accounts: {e}");
                return;
            }
        };
        for account in accounts {
            if account.disabled {
                continue;
            }
            let connectors = Arc::clone(self);
            let connector_id = account.connector_id.clone();
            let account_id = account.id.clone();
            let creds = crate::secrets::load(&self.data_dir, &account_id);
            let _ = self
                .db
                .update_account_status(&account_id, AccountStatus::Connecting);
            self.emit(
                "account.status",
                serde_json::json!({
                    "account_id": account_id,
                    "status": "connecting",
                }),
            );
            tracing::info!(
                "resuming {} connector for account {}",
                connector_id,
                account.name
            );
            tauri::async_runtime::spawn(async move {
                if let Err(e) = connectors.start_connector(&connector_id, &account_id, creds) {
                    tracing::warn!("resume {account_id}: {e}");
                    let _ = connectors
                        .db
                        .update_account_status(&account_id, AccountStatus::Error);
                    connectors.emit(
                        "account.error",
                        serde_json::json!({
                            "account_id": account_id,
                            "message": e,
                        }),
                    );
                }
            });
        }
    }

    pub fn emit(&self, kind: &str, payload: serde_json::Value) {
        let _ = self.event_tx.send(AppEvent {
            kind: kind.to_string(),
            payload,
        });
    }

    pub fn list_connectors(&self) -> Vec<ConnectorInfo> {
        vec![
            ConnectorInfo {
                id: "whatsapp".into(),
                name: "WhatsApp".into(),
                description: "Scan QR code with WhatsApp on your phone".into(),
                auth_type: "qr".into(),
                capabilities: vec![
                    "text".into(),
                    "media".into(),
                    "read_receipts".into(),
                    "groups".into(),
                    "calls:audio".into(),
                    "calls:video".into(),
                ],
                actions: message_actions("whatsapp"),
                needs_api_keys: false,
            },
            ConnectorInfo {
                id: "telegram".into(),
                name: "Telegram".into(),
                description: "Scan a QR code or log in with your phone number".into(),
                auth_type: "phone".into(),
                capabilities: vec![
                    "text".into(),
                    "media".into(),
                    "read_receipts".into(),
                    "groups".into(),
                    "channels".into(),
                    "calls:audio".into(),
                ],
                actions: message_actions("telegram"),
                needs_api_keys: crate::env::telegram_api_credentials().is_none(),
            },
            ConnectorInfo {
                id: "signal".into(),
                name: "Signal".into(),
                description: "Register with your phone number".into(),
                auth_type: "phone".into(),
                capabilities: vec![
                    "text".into(),
                    "media".into(),
                    "read_receipts".into(),
                    "groups".into(),
                ],
                actions: message_actions("signal"),
                needs_api_keys: false,
            },
            ConnectorInfo {
                id: "messenger".into(),
                name: "Messenger".into(),
                description: "Sign in with your Facebook account".into(),
                auth_type: "web".into(),
                capabilities: vec![
                    "text".into(),
                    "media".into(),
                    "read_receipts".into(),
                    "groups".into(),
                ],
                actions: message_actions("messenger"),
                needs_api_keys: false,
            },
            ConnectorInfo {
                id: "zalo".into(),
                name: "Zalo".into(),
                description: "Scan QR code with Zalo on your phone".into(),
                auth_type: "qr".into(),
                capabilities: vec![
                    "text".into(),
                    "media".into(),
                    "read_receipts".into(),
                    "groups".into(),
                ],
                actions: message_actions("zalo"),
                needs_api_keys: false,
            },
            ConnectorInfo {
                id: "instagram".into(),
                name: "Instagram".into(),
                description: "Sign in on Instagram's own page".into(),
                auth_type: "web".into(),
                capabilities: vec!["text".into(), "media".into(), "read_receipts".into(), "groups".into()],
                actions: message_actions("instagram"),
                needs_api_keys: false,
            },
            ConnectorInfo {
                id: "workai".into(),
                name: "WorkAI".into(),
                description: "Sign in with your company account".into(),
                auth_type: "web".into(),
                capabilities: vec![
                    "text".into(),
                    "media".into(),
                    "read_receipts".into(),
                    "groups".into(),
                ],
                actions: message_actions("workai"),
                needs_api_keys: false,
            },
            ConnectorInfo {
                id: "email".into(),
                name: "Email".into(),
                description: "Gmail, Microsoft 365 or IMAP and SMTP".into(),
                auth_type: "email".into(),
                capabilities: vec!["text".into(), "document".into(), "html".into()],
                actions: message_actions("email"),
                needs_api_keys: false,
            },
        ]
    }

    pub fn components(&self) -> Arc<ComponentManager> {
        self.components.clone()
    }

    fn connector_script(&self, connector_id: &str) -> Result<PathBuf, String> {
        self.components().connector_script(connector_id)
    }

    /// An older build kept message previews in the user's Documents folder. Copy them into
    /// the account cache once, so chats show them without waiting for the dump backfill.
    fn migrate_legacy_previews(&self, connector_id: &str, account_id: &str, files_dir: &Path) {
        let Ok(account) = self.db.get_account(account_id) else {
            return;
        };
        let label = self
            .list_connectors()
            .into_iter()
            .find(|c| c.id == connector_id)
            .map(|c| c.name)
            .unwrap_or_default();
        let legacy = crate::media_store::legacy_account_dirs(&label, account_id, &account.name);
        let copied = crate::media_store::migrate_legacy_previews(&legacy, &files_dir.join("thumbs"));
        if copied > 0 {
            tracing::info!("migrated {copied} message previews out of the legacy folder");
        }
    }

    fn spawn_connector_process(
        &self,
        connector_id: &str,
        account_id: &str,
    ) -> Result<tokio::process::Child, String> {
        let entry = self.connector_script(connector_id)?;
        let is_python = entry
            .extension()
            .is_some_and(|ext| ext == "py" || ext == "pyw");
        let mut command = if is_python {
            let (python, extra_args) = self.components.python_launcher();
            let mut cmd = Command::new(python);
            for arg in extra_args {
                cmd.arg(arg);
            }
            if let Some(parent) = entry.parent() {
                let merged = self
                    .components
                    .pythonpath_for_connector(connector_id, parent)
                    .or_else(|| std::env::var_os("PYTHONPATH"))
                    .unwrap_or_else(|| parent.as_os_str().into());
                cmd.env("PYTHONPATH", merged);
            }
            cmd.arg(&entry);
            cmd
        } else {
            Command::new(&entry)
        };
        // Downloads go to the app-private cache next to the app data, never to Documents.
        let files_dir = crate::media_store::account_cache_root(&self.data_dir, account_id);
        crate::media_store::ensure_account_dirs(&files_dir).map_err(|e| e.to_string())?;
        self.migrate_legacy_previews(connector_id, account_id, &files_dir);
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("SHUTTLE_ACCOUNT_ID", account_id)
            .env("SHUTTLE_DATA_DIR", &self.data_dir)
            .env("SHUTTLE_FILES_DIR", &files_dir)
            .env(
                "SHUTTLE_FILES_ROOT",
                crate::media_store::media_cache_root(&self.data_dir),
            )
            .env("SHUTTLE_GOWA_BIN", self.components.gowa_binary())
            .env("SHUTTLE_TDLIB", self.components.tdlib_path())
            .env("SHUTTLE_SIGNAL_CLI", self.components.signal_cli());
        if connector_id == "telegram" {
            // The app's own Telegram API key (set in `.env` or baked into the build), so people
            // log in without registering one at my.telegram.org.
            if let Some((api_id, api_hash)) = crate::env::telegram_api_credentials() {
                command
                    .env("SHUTTLE_TELEGRAM_API_ID", api_id)
                    .env("SHUTTLE_TELEGRAM_API_HASH", api_hash);
            }
        }
        process_tree::prepare_connector_command(&mut command);

        let child = command
            .spawn()
            .map_err(|e| format!("Failed to spawn connector: {e}"))?;
        if let Some(pid) = child.id() {
            process_tree::on_connector_spawned(pid);
        }
        Ok(child)
    }

    pub fn start_connector(
        self: &Arc<Self>,
        connector_id: &str,
        account_id: &str,
        credentials: serde_json::Value,
    ) -> Result<String, String> {
        match self.db.get_account(account_id) {
            Ok(account) if account.disabled => return Err("Account is disabled".into()),
            Err(e) => return Err(e.to_string()),
            Ok(_) => {}
        }
        self.do_not_restart.lock().remove(account_id);
        self.sleeping.lock().remove(account_id);
        self.touch_activity(account_id);
        self.components
            .ensure_connector_installed(connector_id)
            .map_err(|e| format!("Connector components not ready: {e}"))?;

        let _start_guard = self.start_lock.lock();
        if self.attach_to_running(connector_id, account_id, credentials.clone())? {
            return Ok("Connector attached".into());
        }
        // Unseal the saved session before anything runs: a failure here must not leave a
        // sidecar waiting on an authenticate it will never get.
        let auth_req = self.authenticate_request(connector_id, account_id, credentials)?;

        // Hard cap: one OS process per connector_id. Reclaim orphans from crashed runs.
        process_lock::reclaim(&self.data_dir, connector_id);

        let mut child = self.spawn_connector_process(connector_id, account_id)?;
        if let Some(pid) = child.id() {
            process_lock::write_pid(&self.data_dir, connector_id, pid);
        }
        let generation = self.generation.fetch_add(1, Ordering::Relaxed) + 1;

        let stdout = child.stdout.take().ok_or("No stdout")?;
        let mut stdin = child.stdin.take().ok_or("No stdin")?;
        if let Some(stderr) = child.stderr.take() {
            tokio::spawn(async move {
                let mut reader = BufReader::new(stderr).lines();
                while let Ok(Some(line)) = reader.next_line().await {
                    tracing::info!(target: "connector", "{line}");
                }
            });
        }
        let (tx, mut rx) = mpsc::unbounded_channel::<String>();

        tokio::spawn(async move {
            use tokio::io::AsyncWriteExt;
            while let Some(line) = rx.recv().await {
                if stdin.write_all(line.as_bytes()).await.is_err() {
                    break;
                }
                if stdin.flush().await.is_err() {
                    break;
                }
            }
        });

        let handshake = ConnectorRequest::Handshake {
            protocol_version: PROTOCOL_VERSION,
        };
        let line = encode_line(&handshake).map_err(|e| e.to_string())?;
        tx.send(line).map_err(|e| e.to_string())?;

        let db = self.db.clone();
        let config = self.config.clone();
        let telemetry = self.telemetry.clone();
        let event_tx = self.event_tx.clone();
        let account_id_owned = account_id.to_string();
        let stdin_tx = tx.clone();
        let this = Arc::clone(self);
        let connector_id_owned = connector_id.to_string();

        self.processes.lock().insert(
            connector_id.to_string(),
            RunningConnector {
                child,
                tx: tx.clone(),
                generation,
                accounts: HashSet::from([account_id.to_string()]),
            },
        );

        tokio::spawn(async move {
            let mut reader = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = reader.next_line().await {
                if let Ok(raw) = serde_json::from_str::<serde_json::Value>(&line) {
                    if raw.get("type").and_then(|v| v.as_str()) == Some("telemetry") {
                        telemetry.handle_connector_payload(raw);
                        continue;
                    }
                }
                if let Ok(ConnectorEvent::Event {
                    event,
                    account_id,
                    payload,
                }) = decode_line::<ConnectorEvent>(&line)
                {
                    if event == "mail.state"
                        && (connector_id_owned != "email"
                            || this.session_owner("email", Some(&account_id), "").is_err())
                    {
                        continue;
                    }
                    if event == "account.connected" && connector_id_owned != "email" {
                        if let Ok(sync_line) = encode_line(&ConnectorRequest::SyncHistory {
                            account_id: account_id.clone(),
                        }) {
                            let _ = stdin_tx.send(sync_line);
                        }
                    }
                    if event == "message.received" || event == "message.sent" {
                        this.touch_activity(&account_id);
                    }
                    handle_connector_event(
                        &db,
                        &config,
                        &event_tx,
                        &event,
                        &account_id,
                        payload,
                        &this.calls,
                    )
                    .await;
                } else if let Ok(resp) = decode_line::<ConnectorResponse>(&line) {
                    if this.settle_op(&resp) {
                        continue;
                    }
                    if this.settle_revoke(&resp) {
                        continue;
                    }
                    match resp {
                        resp @ (ConnectorResponse::Status { .. }
                        | ConnectorResponse::Ok { .. }
                        | ConnectorResponse::Error { .. }) => {
                            this.handle_reply(resp, &account_id_owned)
                        }
                        ConnectorResponse::AuthRequired {
                            method,
                            qr_data,
                            url,
                            message,
                            account_id: resp_account,
                        } => {
                            let aid = resp_account.unwrap_or_else(|| account_id_owned.clone());
                            let _ = event_tx.send(AppEvent {
                                kind: "auth.required".into(),
                                payload: serde_json::json!({
                                    "account_id": aid,
                                    "method": method,
                                    "qr_data": qr_data,
                                    "url": url,
                                    "message": message,
                                }),
                            });
                        }
                        ConnectorResponse::MailToken {
                            account_id,
                            refresh_token,
                        } => {
                            if connector_id_owned == "email"
                                && this.session_owner("email", Some(&account_id), "").is_ok()
                                && this.processes.lock().get("email").is_some_and(|p| {
                                    p.generation == generation && p.accounts.contains(&account_id)
                                })
                            {
                                if let Err(e) = crate::secrets::save(
                                    &this.data_dir,
                                    &account_id,
                                    &serde_json::json!({"refresh_token":refresh_token}),
                                ) {
                                    tracing::warn!("Could not save refreshed mail login: {e}");
                                }
                            }
                        }
                        ConnectorResponse::SessionSave {
                            account_id: resp_account,
                            data_base64,
                        } => {
                            let saved = this
                                .session_owner(
                                    &connector_id_owned,
                                    resp_account.as_deref(),
                                    &account_id_owned,
                                )
                                .and_then(|aid| {
                                    let plain = crate::crypto::decode_base64(&data_base64)?;
                                    store_session(&this.data_dir, &connector_id_owned, &aid, &plain)
                                });
                            if let Err(e) = saved {
                                tracing::warn!("{connector_id_owned} session save refused: {e}");
                            }
                        }
                        // Handled here, in the order the lines arrive: the connector transmits
                        // only after the journal line it wrote.
                        ConnectorResponse::SendJournal {
                            account_id,
                            data_base64,
                        } => {
                            if let Err(e) = this.save_send_journal(
                                &connector_id_owned,
                                &account_id,
                                &data_base64,
                            ) {
                                tracing::warn!("{connector_id_owned} send journal refused: {e}");
                            }
                        }
                        ConnectorResponse::DatabaseKeyCurrent { account_id } => {
                            this.settle_restored_key(&connector_id_owned, &account_id);
                        }
                        ConnectorResponse::StoredMutesWanted { account_id }
                            if connector_id_owned == "whatsapp" =>
                        {
                            let sent = whatsapp_mutes::read(&this.data_dir).and_then(|mutes| {
                                this.send_to_connector(
                                    &account_id,
                                    &ConnectorRequest::StoredMutes {
                                        account_id: account_id.clone(),
                                        mutes,
                                    },
                                )
                            });
                            if let Err(e) = sent {
                                // Asked for twice a minute, so said once.
                                static SAID: std::sync::Once = std::sync::Once::new();
                                SAID.call_once(|| {
                                    tracing::warn!("WhatsApp's muted chats could not be read: {e}")
                                });
                            }
                        }
                        ConnectorResponse::ContactProfile {
                            conversation_id,
                            profile,
                            account_id: resp_account,
                            ..
                        } => {
                            let aid = resp_account.unwrap_or_else(|| account_id_owned.clone());
                            if let Some(remote) = conversation_id.as_deref() {
                                let _ = db.merge_conversation_metadata(
                                    &aid,
                                    remote,
                                    &serde_json::json!({ "contact_profile": profile }),
                                );
                                let _ = event_tx.send(AppEvent {
                                    kind: "contact.profile".into(),
                                    payload: serde_json::json!({
                                        "account_id": aid,
                                        "remote_id": remote,
                                        "profile": profile,
                                    }),
                                });
                            }
                        }
                        _ => {}
                    }
                }
            }
            this.on_connector_exit(&connector_id_owned, generation)
                .await;
        });

        let line = encode_line(&auth_req).map_err(|e| e.to_string())?;
        tx.send(line).map_err(|e| e.to_string())?;

        Ok("Connector started".into())
    }

    pub fn submit_auth(
        &self,
        account_id: &str,
        credentials: serde_json::Value,
    ) -> Result<(), String> {
        self.send_to_connector(
            account_id,
            &ConnectorRequest::SubmitAuth {
                account_id: account_id.to_string(),
                credentials,
            },
        )
    }

    pub fn wipe_account(&self, account_id: &str, connector_id: &str) {
        self.stop_connector(account_id);
        self.mail.forget_account(account_id);
        let failures = wipe_account_files(&self.data_dir, account_id, connector_id);
        if !failures.is_empty() {
            tracing::warn!(
                account = account_id,
                "the account's files were only partly removed: {}",
                failures.join("; ")
            );
        }
    }

    /// The account a connector's `session_save` is for. The id becomes a folder name, so only a
    /// known account of this connector is accepted.
    fn session_owner(
        &self,
        connector_id: &str,
        claimed: Option<&str>,
        fallback: &str,
    ) -> Result<String, String> {
        let account_id = claimed.unwrap_or(fallback);
        if Uuid::parse_str(account_id).is_err() {
            return Err("the session names an invalid account id".into());
        }
        match self.db.get_account(account_id) {
            Ok(account) if account.connector_id == connector_id => Ok(account_id.to_string()),
            _ => Err("the session names an account this connector does not serve".into()),
        }
    }

    fn save_send_journal(
        &self,
        connector_id: &str,
        account_id: &str,
        data_base64: &str,
    ) -> Result<(), String> {
        if connector_id != "email" {
            return Err("only the email connector keeps a send journal".into());
        }
        let account_id = self.session_owner(connector_id, Some(account_id), "")?;
        if data_base64.len() > SEND_JOURNAL_LIMIT.div_ceil(3) * 4 {
            return Err("the send journal is too large".into());
        }
        let plain = crate::crypto::decode_base64(data_base64)?;
        if plain.len() > SEND_JOURNAL_LIMIT {
            return Err("the send journal is too large".into());
        }
        crate::crypto::seal_file(
            &send_journal_path(&self.data_dir, &account_id),
            &send_journal_purpose(&account_id),
            &plain,
        )
    }

    /// A connector's store opens under the current key, so the restored backup's key is no
    /// longer kept for it.
    fn settle_restored_key(&self, connector_id: &str, account_id: &str) {
        match self.db.get_account(account_id) {
            Ok(account) if account.connector_id == connector_id => {}
            _ => {
                tracing::warn!("{connector_id} reported a database key for an unknown account");
                return;
            }
        }
        let Some((_, purpose)) = database_key_purpose(connector_id, account_id) else {
            return;
        };
        match restore_key::settle(&self.data_dir, &purpose) {
            Ok(()) => tracing::info!("{connector_id}'s store opens under this install's key"),
            Err(e) => tracing::warn!("{connector_id}: {e}"),
        }
    }

    fn send_to_connector(&self, account_id: &str, req: &ConnectorRequest) -> Result<(), String> {
        let mut request = serde_json::to_value(req).map_err(|e| e.to_string())?;
        if self
            .db
            .get_account(account_id)
            .map_err(|e| e.to_string())?
            .connector_id
            == "whatsapp"
        {
            // Resolve on each request so account renames and duplicate labels stay isolated
            // even while several accounts share one connector process.
            request["files_dir"] = serde_json::json!(crate::media_store::account_cache_root(
                &self.data_dir,
                account_id
            ));
        }
        let line = encode_line(&request).map_err(|e| e.to_string())?;
        let map = self.processes.lock();
        let proc = map
            .values()
            .find(|p| p.accounts.contains(account_id))
            .ok_or_else(|| "Connector is not running for this account".to_string())?;
        proc.tx.send(line).map_err(|e| e.to_string())
    }

    fn attach_to_running(
        &self,
        connector_id: &str,
        account_id: &str,
        credentials: serde_json::Value,
    ) -> Result<bool, String> {
        let tx = {
            let mut map = self.processes.lock();
            let Some(running) = map.get_mut(connector_id) else {
                return Ok(false);
            };
            running.accounts.insert(account_id.to_string());
            running.tx.clone()
        };
        let auth_req = self.authenticate_request(connector_id, account_id, credentials)?;
        let line = encode_line(&auth_req).map_err(|e| e.to_string())?;
        tx.send(line).map_err(|e| e.to_string())?;
        Ok(true)
    }

    /// The authenticate message for a connector, with its saved session unsealed for the
    /// connectors that log in with one. They keep it in memory only: no session file is written.
    fn authenticate_request(
        &self,
        connector_id: &str,
        account_id: &str,
        mut credentials: serde_json::Value,
    ) -> Result<ConnectorRequest, String> {
        if connector_id == "email" {
            let account = self.db.get_account(account_id).map_err(|e| e.to_string())?;
            credentials["sync_months"] = account.metadata["mail_sync_months"].clone();
            credentials["display_name"] = serde_json::json!(mail::from_name(&account));
            credentials["aliases"] = serde_json::json!(mail::email_settings(&account).aliases);
        }
        add_database_key(&self.data_dir, connector_id, account_id, &mut credentials)?;
        let session_blob = load_session(&self.data_dir, connector_id, account_id)
            .map(|plain| crate::crypto::encode_base64(&plain));
        Ok(ConnectorRequest::Authenticate {
            account_id: account_id.to_string(),
            files_dir: Some(
                crate::media_store::account_cache_root(&self.data_dir, account_id)
                    .to_string_lossy()
                    .into_owned(),
            ),
            session_blob,
            send_journal: (connector_id == "email")
                .then(|| load_send_journal(&self.data_dir, account_id)),
            credentials,
        })
    }

    pub fn touch_activity(&self, account_id: &str) {
        self.last_activity
            .lock()
            .insert(account_id.to_string(), Instant::now());
    }

    pub fn set_active_account(&self, account_id: Option<String>) {
        if let Some(ref id) = account_id {
            self.touch_activity(id);
            self.sleeping.lock().remove(id);
            self.do_not_restart.lock().remove(id);
        }
        *self.active_account.lock() = account_id;
    }

    pub fn wake_account(self: &Arc<Self>, account_id: &str) -> Result<String, String> {
        self.set_active_account(Some(account_id.to_string()));
        self.ensure_running(account_id)
    }

    fn ensure_running(self: &Arc<Self>, account_id: &str) -> Result<String, String> {
        let account = self.db.get_account(account_id).map_err(|e| e.to_string())?;
        if account.disabled {
            return Err("Account is disabled".into());
        }
        self.sleeping.lock().remove(account_id);
        self.do_not_restart.lock().remove(account_id);
        if self.is_running(account_id) {
            return Ok("already running".into());
        }
        let creds = crate::secrets::load(&self.data_dir, account_id);
        let _ = self
            .db
            .update_account_status(account_id, AccountStatus::Connecting);
        self.emit(
            "account.status",
            serde_json::json!({
                "account_id": account_id,
                "status": "connecting",
            }),
        );
        self.start_connector(&account.connector_id, account_id, creds)
    }

    pub fn sleep_account(&self, account_id: &str) {
        if self.active_account.lock().as_deref() == Some(account_id) {
            return;
        }
        self.sleeping.lock().insert(account_id.to_string());
        self.do_not_restart.lock().insert(account_id.to_string());
        self.detach_account(account_id, false);
        let _ = self
            .db
            .update_account_status(account_id, AccountStatus::Sleeping);
        self.emit(
            "account.status",
            serde_json::json!({
                "account_id": account_id,
                "status": "sleeping",
            }),
        );
    }

    pub fn spawn_sleep_loop(self: &Arc<Self>) {
        let this = Arc::clone(self);
        tauri::async_runtime::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(15));
            loop {
                tick.tick().await;
                this.tick_sleep();
            }
        });
    }

    fn resolved_sleep(&self, account: &Account) -> (bool, u32, u32) {
        let cfg = self.config.get().sleep;
        let enabled = account.sleep_enabled.unwrap_or(cfg.enabled);
        let after = account
            .sleep_after_minutes
            .unwrap_or(cfg.after_minutes)
            .max(1);
        let check = account.sleep_check_minutes.unwrap_or(cfg.check_minutes);
        (enabled, after, check)
    }

    fn is_running(&self, account_id: &str) -> bool {
        self.processes
            .lock()
            .values()
            .any(|p| p.accounts.contains(account_id))
    }

    fn tick_sleep(self: &Arc<Self>) {
        let accounts = match self.db.list_accounts() {
            Ok(a) => a,
            Err(_) => return,
        };
        let active = self.active_account.lock().clone();
        let now = Instant::now();
        for account in accounts {
            if account.disabled {
                continue;
            }
            if matches!(
                account.status,
                AccountStatus::AwaitingAuth | AccountStatus::Connecting | AccountStatus::Error
            ) {
                continue;
            }
            let (enabled, after_min, check_min) = self.resolved_sleep(&account);
            if !enabled {
                continue;
            }
            if active.as_deref() == Some(account.id.as_str()) {
                continue;
            }
            let running = self.is_running(&account.id);
            let last = *self
                .last_activity
                .lock()
                .entry(account.id.clone())
                .or_insert(now);
            if running && last.elapsed() >= Duration::from_secs(u64::from(after_min) * 60) {
                tracing::info!(account = account.id, "hibernating account");
                self.sleep_account(&account.id);
                continue;
            }
            if !running && self.sleeping.lock().contains(&account.id) && check_min > 0 {
                let due = self
                    .last_check
                    .lock()
                    .get(&account.id)
                    .map(|t| t.elapsed() >= Duration::from_secs(u64::from(check_min) * 60))
                    .unwrap_or(true);
                if due {
                    self.last_check
                        .lock()
                        .insert(account.id.clone(), Instant::now());
                    tracing::info!(account = account.id, "hibernation check");
                    let this = Arc::clone(self);
                    let id = account.id.clone();
                    tauri::async_runtime::spawn(async move {
                        let _ = this.ensure_running(&id);
                        tokio::time::sleep(Duration::from_secs(45)).await;
                        if this.active_account.lock().as_deref() != Some(id.as_str()) {
                            this.sleep_account(&id);
                        }
                    });
                }
            }
        }
    }

    /// Resolve the message a send answers (`reply_to_message_id`, a local id) into what is
    /// stored on the outgoing message and what the connector needs. It must be in this chat.
    fn reply_for_send(
        &self,
        conversation_id: &str,
        reply_to_message_id: Option<&str>,
    ) -> Result<Option<crate::db::ReplyTarget>, String> {
        let Some(id) = reply_to_message_id.filter(|s| !s.is_empty()) else {
            return Ok(None);
        };
        let target = self.db.reply_target(id).map_err(|e| e.to_string())?;
        if target.conversation_id != conversation_id {
            return Err("The message to reply to is in another chat".into());
        }
        Ok(Some(target))
    }

    /// The mail a send with this id already made, if any.
    pub fn find_sent_message(
        &self,
        account_id: &str,
        message_id: &str,
    ) -> Result<Option<Message>, String> {
        self.db
            .sent_as(account_id, message_id)
            .map_err(|e| e.to_string())?
            .map(|(conversation, id)| {
                self.db
                    .get_message(&conversation, &id)
                    .map_err(|e| e.to_string())
            })
            .transpose()
    }

    /// What asking again for a send that already has a row answers. It never sends.
    fn earlier_send(&self, account_id: &str, id: &str) -> Option<Result<Message, String>> {
        let row = match self.find_sent_message(account_id, id) {
            Ok(row) => row?,
            Err(e) => return Some(Err(e)),
        };
        Some(match row.status {
            MessageStatus::Pending => Err("send_uncertain: This mail is still being sent.".into()),
            MessageStatus::Failed if row.metadata["email_send_uncertain"] == true => Err(
                "send_uncertain: This message may already have been sent. Check your Sent folder."
                    .into(),
            ),
            MessageStatus::Failed => {
                Err("This mail is already in the chat as not sent. Use Retry on it.".into())
            }
            _ => Ok(row),
        })
    }

    pub async fn send_message(
        self: &Arc<Self>,
        account_id: &str,
        conversation_id: &str,
        text: &str,
        reply_to_message_id: Option<&str>,
        forwarded: bool,
    ) -> Result<Message, String> {
        self.send_message_inner(
            account_id,
            conversation_id,
            text,
            reply_to_message_id,
            forwarded,
            None,
            None,
            None,
            None,
            None,
            Vec::new(),
            EmailExtras::default(),
            false,
            false,
            false,
        )
        .await
    }

    /// Send an email from the rich composer: HTML body, explicit subject and attachments in
    /// one MIME message. Other connectors keep using `send_message` / `send_attachment`.
    pub async fn send_email_message(
        self: &Arc<Self>,
        account_id: &str,
        conversation_id: &str,
        text: &str,
        html: Option<&str>,
        subject: Option<&str>,
        reply_to_message_id: Option<&str>,
        to: Option<Vec<String>>,
        cc: Option<Vec<String>>,
        bcc: Option<Vec<String>>,
        delivery_receipt: bool,
        read_receipt: bool,
        mut attachments: Vec<crate::models::EmailAttachmentInput>,
        extras: EmailExtras,
        forward: Option<(&str, &[usize])>,
    ) -> Result<Message, String> {
        let account = self
            .db
            .get_account(account_id)
            .map_err(|e| e.to_string())?;
        if account.connector_id != "email" {
            return Err("Rich email messages are only for email accounts".into());
        }
        if let Some(id) = extras.client_message_id.as_deref() {
            if Uuid::parse_str(id).is_err() {
                return Err("The message id is not a UUID".into());
            }
            if let Some(earlier) = self.earlier_send(account_id, id) {
                return earlier;
            }
        }
        if let Some((original, skip)) = forward {
            let mail = self.mail_to_forward(account_id, conversation_id, original)?;
            let files = self.original_attachments(&mail, skip).await?;
            attachments.extend(Self::read_attachments(files).await?);
        }
        self.send_message_inner(
            account_id,
            conversation_id,
            text,
            reply_to_message_id,
            false,
            html,
            subject,
            to,
            cc,
            bcc,
            attachments,
            extras,
            delivery_receipt,
            read_receipt,
            true,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn send_message_inner(
        self: &Arc<Self>,
        account_id: &str,
        conversation_id: &str,
        text: &str,
        reply_to_message_id: Option<&str>,
        forwarded: bool,
        html: Option<&str>,
        subject: Option<&str>,
        to_override: Option<Vec<String>>,
        cc_override: Option<Vec<String>>,
        bcc_override: Option<Vec<String>>,
        attachments: Vec<crate::models::EmailAttachmentInput>,
        extras: EmailExtras,
        delivery_receipt: bool,
        read_receipt: bool,
        wait_for_answer: bool,
    ) -> Result<Message, String> {
        self.ensure_running(account_id)?;
        let account = self
            .db
            .get_account(account_id)
            .map_err(|e| e.to_string())?;
        let is_email = account.connector_id == "email";
        // Draft saves of this chat finish first and later ones are dropped, so none of them
        // can leave a provider draft behind the sent mail.
        let _mail_order = if is_email {
            self.mail.supersede(conversation_id);
            Some(self.mail.lock(conversation_id).lock_owned().await)
        } else {
            None
        };
        // Asked again while the first send held the lock above.
        if let Some(id) = extras.client_message_id.as_deref() {
            if let Some(earlier) = self.earlier_send(account_id, id) {
                return earlier;
            }
        }
        let conv = self
            .db
            .get_conversation(conversation_id)
            .map_err(|e| e.to_string())?;
        let reply = self.reply_for_send(conversation_id, reply_to_message_id)?;
        let reply_msg = reply_to_message_id.and_then(|id| self.db.get_message(conversation_id, id).ok());

        let clean_html = html
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let mail_subject = if !is_email {
            String::new()
        } else if let Some(explicit) = subject.map(str::trim).filter(|s| !s.is_empty()) {
            explicit.to_string()
        } else {
            // Never taken from the body: a reply keeps its thread's subject and its whole text.
            reply_msg
                .as_ref()
                .and_then(|m| m.metadata.get("email_subject").and_then(|v| v.as_str()))
                .map(str::to_string)
                .filter(|s| !s.trim().is_empty())
                .or(self
                    .db
                    .newest_email_subject(conversation_id)
                    .map_err(|e| e.to_string())?)
                .or_else(|| {
                    (conv.remote_id.starts_with("mail:") && conv.title != "(no subject)")
                        .then(|| conv.title.clone())
                })
                .map(|base| reply_subject(&base))
                .unwrap_or_default()
        };
        let body_text = text.to_string();
        let from_address = if is_email {
            self.sender_address(&account, extras.from_address.as_deref())?
        } else {
            None
        };
        let from_name = is_email.then(|| mail::from_name(&account)).flatten();

        let explicit_to = if is_email {
            mail_addresses(to_override)
        } else {
            vec![]
        };
        let mut explicit_cc = if is_email {
            mail_addresses(cc_override)
        } else {
            vec![]
        };
        explicit_cc.retain(|addr| !explicit_to.iter().any(|to| to == addr));
        let mut explicit_bcc = if is_email {
            mail_addresses(bcc_override)
        } else {
            vec![]
        };
        explicit_bcc.retain(|addr| {
            !explicit_to.iter().any(|to| to == addr) && !explicit_cc.iter().any(|cc| cc == addr)
        });
        let email_from = if is_email {
            serde_json::json!([{
                "name": from_name.clone().unwrap_or_else(|| account.name.clone()),
                "email": from_address
                    .clone()
                    .or_else(|| account.identity.clone())
                    .unwrap_or_default(),
            }])
        } else {
            serde_json::json!([])
        };
        let email_to = if is_email {
            if !explicit_to.is_empty() {
                address_meta(&explicit_to)
            } else {
                let from_target = reply_msg.as_ref().and_then(|m| {
                    if m.direction == MessageDirection::Inbound {
                        m.metadata.get("email_to").and_then(|v| v.as_array())
                    } else {
                        m.metadata.get("email_to").and_then(|v| v.as_array())
                    }
                });
                // Default reply recipient: Reply-To first, then From.
                let reply_target_meta = reply_msg.as_ref().and_then(|m| {
                    let reply_to = m.metadata.get("email_reply_to").and_then(|v| v.as_array());
                    let from = m.metadata.get("email_from").and_then(|v| v.as_array());
                    if m.direction == MessageDirection::Inbound {
                        reply_to
                            .filter(|l| !l.is_empty())
                            .or_else(|| from.filter(|l| !l.is_empty()))
                    } else {
                        from_target
                    }
                });
                if let Some(list) = reply_target_meta {
                    serde_json::Value::Array(list.clone())
                } else if let Some(rest) = conv
                    .remote_id
                    .strip_prefix("compose:")
                    .and_then(|s| s.split_once(':'))
                    .map(|(_, address)| address)
                    .filter(|address| !address.is_empty())
                {
                    serde_json::json!([{ "name": "", "email": rest }])
                } else if conv.title.contains('@') && !conv.title.contains(' ') {
                    serde_json::json!([{ "name": "", "email": conv.title.trim() }])
                } else {
                    serde_json::json!([])
                }
            }
        } else {
            serde_json::json!([])
        };
        let recipient_names = mail::header_names(&extras.recipient_names, &explicit_bcc);
        let mut email_to = email_to;
        name_addresses(&mut email_to, &extras.recipient_names);
        let email_cc = if is_email {
            address_meta(&explicit_cc)
        } else {
            serde_json::json!([])
        };
        let email_bcc = if is_email {
            address_meta(&explicit_bcc)
        } else {
            serde_json::json!([])
        };
        let (mut email_cc, mut email_bcc) = (email_cc, email_bcc);
        name_addresses(&mut email_cc, &extras.recipient_names);
        name_addresses(&mut email_bcc, &extras.recipient_names);
        let attachment_meta: Vec<serde_json::Value> = if is_email {
            attachments
                .iter()
                .enumerate()
                .map(|(index, a)| {
                    let b64_len = a.data_base64.len();
                    let padding = a.data_base64.ends_with("==") as usize
                        + (a.data_base64.ends_with('=') && !a.data_base64.ends_with("==")) as usize;
                    let size = (b64_len * 3 / 4).saturating_sub(padding);
                    serde_json::json!({
                        "index": index,
                        "filename": a.filename,
                        "mime": a.mime.clone().filter(|m| !m.trim().is_empty()).unwrap_or_else(|| "application/octet-stream".into()),
                        "size": size,
                        "data_base64": a.data_base64,
                    })
                })
                .collect()
        } else {
            vec![]
        };

        let mut metadata = match &reply {
            Some(r) => serde_json::json!({ "reply_to": r.meta }),
            None if forwarded => serde_json::json!({ "forwarded": true }),
            None => serde_json::json!({}),
        };
        if is_email {
            metadata["email"] = serde_json::json!(true);
            metadata["email_subject"] = serde_json::json!(mail_subject);
            metadata["email_from"] = email_from;
            metadata["email_to"] = email_to;
            metadata["email_cc"] = email_cc;
            metadata["email_bcc"] = email_bcc;
            metadata["email_delivery_receipt"] = serde_json::json!(delivery_receipt);
            metadata["email_read_receipt"] = serde_json::json!(read_receipt);
            metadata["email_attachments"] = serde_json::Value::Array(attachment_meta);
            if let Some(html) = &clean_html {
                metadata["email_html"] = serde_json::json!(html);
            }
        }

        let mut msg = Message {
            id: extras
                .client_message_id
                .clone()
                .unwrap_or_else(|| Uuid::new_v4().to_string()),
            conversation_id: conversation_id.to_string(),
            remote_id: None,
            sender_id: if is_email {
                from_address.clone().or_else(|| account.identity.clone())
            } else {
                None
            },
            sender_name: Some("You".into()),
            direction: MessageDirection::Outbound,
            body: body_text.clone(),
            timestamp: Utc::now(),
            status: MessageStatus::Pending,
            metadata,
            starred: false,
            pinned: false,
            reactions: Vec::new(),
            reply: None,
        };
        self.db.insert_message(&msg).map_err(|e| e.to_string())?;
        self.db.resolve_reply(&mut msg);
        self.touch_activity(account_id);
        if is_email {
            let title = mail_thread_title(&mail_subject);
            let _ = self.db.set_conversation_title(conversation_id, &title);
        }
        let mut conv = self.db.get_conversation(conversation_id).unwrap_or(conv);
        if is_email {
            if let Ok(Some(updated)) = self.db.merge_conversation_metadata(
                account_id,
                &conv.remote_id,
                &serde_json::json!({
                    "email_last_from": msg.metadata.get("email_from").cloned().unwrap_or(serde_json::json!([])),
                    "email_last_to": msg.metadata.get("email_to").cloned().unwrap_or(serde_json::json!([])),
                    "email_last_subject": mail_subject,
                }),
            ) {
                conv = updated;
            }
        }

        let timing = is_email.then(|| {
            mail::send_timing(
                attachments.iter().map(|a| a.data_base64.len()).sum::<usize>()
                    + clean_html.as_ref().map_or(0, String::len),
            )
        });
        let wait = timing.map(|(_, wait)| {
            let (tx, rx) = oneshot::channel();
            self.pending_sends.lock().insert(msg.id.clone(), tx);
            (rx, wait)
        });
        if let Err(e) = self.send_to_connector(
            account_id,
            &ConnectorRequest::SendMessage {
                account_id: account_id.to_string(),
                conversation_id: conv.remote_id.clone(),
                text: body_text,
                reply_to_id: reply.as_ref().map(|r| r.remote_id.clone()),
                reply_to_sender: reply.as_ref().and_then(|r| r.sender.clone()),
                request_id: Some(msg.id.clone()),
                forwarded,
                html: if is_email { clean_html } else { None },
                subject: is_email.then_some(mail_subject),
                attachments: if is_email { attachments } else { vec![] },
                to: if is_email { explicit_to } else { vec![] },
                cc: if is_email { explicit_cc } else { vec![] },
                bcc: if is_email { explicit_bcc } else { vec![] },
                draft_id: if is_email {
                    conv.metadata
                        .get("email_draft_id")
                        .and_then(|v| v.as_str())
                        .filter(|id| !id.is_empty())
                        .map(str::to_string)
                } else {
                    None
                },
                delivery_receipt: is_email && delivery_receipt,
                read_receipt: is_email && read_receipt,
                expires_at: timing.map(|(start, _)| unix_millis_after(start)),
                from_name,
                from_address,
                recipient_names,
            },
        ) {
            self.forget_send(&msg.id);
            tracing::error!("[send_message] send_to_connector failed: {e}");
            let _ = self
                .db
                .update_message_status(conversation_id, &msg.id, MessageStatus::Failed);
            msg.status = MessageStatus::Failed;
            self.emit(
                "message.sent",
                serde_json::json!({
                    "account_id": account_id,
                    "conversation_id": conversation_id,
                    "conversation": conv,
                    "message": msg,
                }),
            );
            return Err(e);
        }

        // A plain send returns at once (the scheduler must not send it a second time); its
        // answer is still awaited, so a silent connector leaves it uncertain, not pending.
        let wait = match wait {
            Some((rx, wait)) if !wait_for_answer => {
                let this = self.clone();
                let (account, conversation, id) = (
                    account_id.to_string(),
                    conversation_id.to_string(),
                    msg.id.clone(),
                );
                tokio::spawn(async move {
                    let _ = this.await_send(&account, &conversation, &id, rx, wait).await;
                });
                None
            }
            wait => wait,
        };
        if let Some((rx, wait)) = wait {
            let outcome = self.await_send(account_id, conversation_id, &msg.id, rx, wait).await;
            if let Ok(stored) = self.db.get_message(conversation_id, &msg.id) {
                msg = stored;
            }
            if let Err(e) = outcome {
                self.emit(
                    "message.sent",
                    serde_json::json!({
                        "account_id": account_id,
                        "conversation_id": conversation_id,
                        "conversation": conv,
                        "message": msg,
                    }),
                );
                return Err(e);
            }
        }

        self.emit(
            "message.sent",
            serde_json::json!({
                "account_id": account_id,
                "conversation_id": conversation_id,
                "conversation": conv,
                "message": msg,
            }),
        );

        Ok(msg)
    }

    /// Wait for the connector's answer to an email send. No answer leaves the row failed and
    /// marked uncertain: the mail may still go out, and a late `ok` turns the row into sent.
    async fn await_send(
        &self,
        account_id: &str,
        conversation_id: &str,
        message_id: &str,
        rx: oneshot::Receiver<Result<String, String>>,
        wait: Duration,
    ) -> Result<(), String> {
        match tokio::time::timeout(wait, rx).await {
            Ok(Ok(result)) => result.map(drop),
            _ => {
                self.forget_send(message_id);
                if let Ok(failed) =
                    self.db
                        .reconcile_send_error(Some(account_id), message_id, true)
                {
                    emit_send_reconcile(&self.db, &self.event_tx, account_id, failed);
                }
                // An answer that arrived just as the wait ran out has settled the row.
                match self.db.get_message(conversation_id, message_id) {
                    Ok(m) if m.status == MessageStatus::Sent => Ok(()),
                    _ => Err(mail::NO_ANSWER.into()),
                }
            }
        }
    }

    /// Send a failed outbound message again, as the same row: the bubble goes back to pending
    /// and settles on the connector's reply, so nothing is duplicated and the order holds.
    pub async fn retry_message(
        self: &Arc<Self>,
        account_id: &str,
        conversation_id: &str,
        message_id: &str,
        resend_uncertain: bool,
    ) -> Result<Message, String> {
        let is_mail = self
            .db
            .get_message(conversation_id, message_id)
            .map_err(|e| e.to_string())?
            .metadata["email"]
            .as_bool()
            == Some(true);
        let _mail_order = if is_mail {
            self.mail.supersede(conversation_id);
            Some(self.mail.lock(conversation_id).lock_owned().await)
        } else {
            None
        };
        let mut msg = self
            .db
            .get_message(conversation_id, message_id)
            .map_err(|e| e.to_string())?;
        if msg.direction != MessageDirection::Outbound || msg.status != MessageStatus::Failed {
            return Err("Only a message that failed to send can be retried".into());
        }
        let uncertain = msg.metadata["email_send_uncertain"].as_bool() == Some(true);
        if uncertain && !resend_uncertain {
            return Err("send_uncertain: This message may already have been sent. Check your Sent \
                folder, then choose to send it again."
                .into());
        }
        // The connector sends each request id at most once, so only a send the person asked to
        // repeat gets a new one.
        let attempt = msg.metadata["email_send_attempt"].as_u64().unwrap_or(0) + u64::from(uncertain);
        let request_id = if attempt == 0 {
            msg.id.clone()
        } else {
            format!("{}#{attempt}", msg.id)
        };
        self.ensure_running(account_id)?;
        let conv = self
            .db
            .get_conversation(conversation_id)
            .map_err(|e| e.to_string())?;
        let text = |key: &str| {
            msg.metadata
                .get(key)
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };
        let raw_text = |key: &str| {
            msg.metadata
                .get(key)
                .and_then(|v| v.as_str())
                .map(str::to_string)
        };
        let reply_remote = msg
            .metadata
            .pointer("/reply_to/remote_id")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let reply_sender = msg
            .metadata
            .pointer("/reply_to/sender")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let forwarded = msg
            .metadata
            .get("forwarded")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let is_email_message = msg
            .metadata
            .get("email")
            .and_then(|v| v.as_bool())
            == Some(true);
        let email_recipients = |key: &str| -> Vec<String> {
            msg.metadata
                .get(key)
                .and_then(|v| v.as_array())
                .map(|list| {
                    list.iter()
                        .filter_map(|item| {
                            item.get("email")
                                .and_then(|v| v.as_str())
                                .or_else(|| item.as_str())
                                .map(|s| s.trim().to_string())
                                .filter(|s| !s.is_empty())
                        })
                        .collect()
                })
                .unwrap_or_default()
        };
        let email_to = email_recipients("email_to");
        let email_cc = email_recipients("email_cc");
        let email_bcc = email_recipients("email_bcc");
        let delivery_receipt = msg
            .metadata
            .get("email_delivery_receipt")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let read_receipt = msg
            .metadata
            .get("email_read_receipt")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let account = self
            .db
            .get_account(account_id)
            .map_err(|e| e.to_string())?;
        let from_address = if is_email_message {
            self.sender_address(&account, msg.metadata["email_from"][0]["email"].as_str())?
        } else {
            None
        };
        let mut recipient_names = BTreeMap::new();
        for key in ["email_to", "email_cc"] {
            for item in msg.metadata[key].as_array().into_iter().flatten() {
                if let (Some(email), Some(name)) = (item["email"].as_str(), item["name"].as_str()) {
                    recipient_names.insert(email.to_string(), name.to_string());
                }
            }
        }
        let recipient_names = mail::header_names(&recipient_names, &email_bcc);
        let stored_files = msg.metadata["email_attachments"].as_array();
        if is_email_message
            && stored_files.is_some_and(|list| list.iter().any(|f| !f["data_base64"].is_string()))
        {
            return Err("The attachments of this mail are no longer stored; write it again".into());
        }
        let email_attachments: Vec<crate::models::EmailAttachmentInput> = if is_email_message
        {
            msg.metadata
                .get("email_attachments")
                .and_then(|v| v.as_array())
                .map(|list| {
                    list.iter()
                        .filter_map(|item| {
                            let filename = item.get("filename")?.as_str()?.to_string();
                            let data_base64 =
                                item.get("data_base64")?.as_str()?.to_string();
                            Some(crate::models::EmailAttachmentInput {
                                filename,
                                mime: item
                                    .get("mime")
                                    .and_then(|v| v.as_str())
                                    .map(str::to_string),
                                data_base64,
                            })
                        })
                        .collect()
                })
                .unwrap_or_default()
        } else {
            vec![]
        };
        let request = match text("media_type") {
            None => ConnectorRequest::SendMessage {
                account_id: account_id.to_string(),
                conversation_id: conv.remote_id.clone(),
                text: msg.body.clone(),
                reply_to_id: reply_remote,
                reply_to_sender: reply_sender,
                request_id: Some(request_id),
                forwarded,
                html: raw_text("email_html"),
                subject: is_email_message.then(|| raw_text("email_subject").unwrap_or_default()),
                attachments: email_attachments,
                to: if is_email_message { email_to } else { vec![] },
                cc: if is_email_message { email_cc } else { vec![] },
                bcc: if is_email_message { email_bcc } else { vec![] },
                draft_id: if is_email_message {
                    conv.metadata
                        .get("email_draft_id")
                        .and_then(|v| v.as_str())
                        .filter(|id| !id.is_empty())
                        .map(str::to_string)
                } else {
                    None
                },
                delivery_receipt: is_email_message && delivery_receipt,
                read_receipt: is_email_message && read_receipt,
                expires_at: None,
                from_name: if is_email_message {
                    mail::from_name(&account)
                } else {
                    None
                },
                from_address,
                recipient_names,
            },
            Some(kind) => {
                // The body of a captionless attachment is a placeholder such as "[Audio]".
                let caption = Some(msg.body.clone())
                    .filter(|b| !(b.starts_with('[') && b.ends_with(']')) && !b.is_empty());
                let data_base64 = if msg.metadata["media_inline"].as_bool() == Some(true) {
                    self.db
                        .inline_message_media(conversation_id, message_id)
                        .map_err(|e| e.to_string())?
                        .and_then(|data| {
                            data.split_once(";base64,").map(|(_, b64)| b64.to_string())
                        })
                } else {
                    None
                };
                let options: Vec<String> = msg
                    .metadata
                    .get("options")
                    .and_then(|v| v.as_array())
                    .map(|a| a.iter().filter_map(|o| o.as_str().map(str::to_string)).collect())
                    .unwrap_or_default();
                ConnectorRequest::SendAttachment {
                    account_id: account_id.to_string(),
                    conversation_id: conv.remote_id.clone(),
                    kind,
                    text: caption.clone(),
                    caption,
                    filename: text("filename"),
                    mime: text("mime"),
                    data_base64,
                    path: text("media_path"),
                    latitude: msg.metadata.get("latitude").and_then(|v| v.as_f64()),
                    longitude: msg.metadata.get("longitude").and_then(|v| v.as_f64()),
                    question: text("question"),
                    options,
                    max_answer: None,
                    reply_to_id: reply_remote,
                    reply_to_sender: reply_sender,
                    request_id: Some(msg.id.clone()),
                    forwarded,
                }
            }
        };
        let mut request = request;
        let mut wait = None;
        if let ConnectorRequest::SendMessage {
            expires_at,
            attachments,
            html,
            ..
        } = &mut request
        {
            if is_email_message {
                let (start, total) = mail::send_timing(
                    attachments.iter().map(|a| a.data_base64.len()).sum::<usize>()
                        + html.as_ref().map_or(0, String::len),
                );
                *expires_at = Some(unix_millis_after(start));
                let (tx, rx) = oneshot::channel();
                self.pending_sends.lock().insert(msg.id.clone(), tx);
                wait = Some((rx, total));
            }
        }
        if is_email_message {
            self.db.mark_email_resending(conversation_id, &msg.id, attempt)
        } else {
            self.db
                .update_message_status(conversation_id, &msg.id, MessageStatus::Pending)
        }
        .map_err(|e| e.to_string())?;
        msg.status = MessageStatus::Pending;
        let mut outcome = self.send_to_connector(account_id, &request);
        if outcome.is_err() {
            self.forget_send(&msg.id);
            let _ = self
                .db
                .update_message_status(conversation_id, &msg.id, MessageStatus::Failed);
            msg.status = MessageStatus::Failed;
        } else if let Some((rx, total)) = wait {
            outcome = self.await_send(account_id, conversation_id, &msg.id, rx, total).await;
        }
        if is_email_message {
            if let Ok(stored) = self.db.get_message(conversation_id, &msg.id) {
                msg = stored;
            }
        }
        self.emit(
            "message.sent",
            serde_json::json!({
                "account_id": account_id,
                "conversation_id": conversation_id,
                "conversation": conv,
                "message": msg,
            }),
        );
        outcome.map(|_| msg)
    }

    pub async fn send_attachment(
        self: &Arc<Self>,
        account_id: &str,
        conversation_id: &str,
        kind: &str,
        caption: Option<&str>,
        filename: Option<&str>,
        mime: Option<&str>,
        data_base64: Option<&str>,
        latitude: Option<f64>,
        longitude: Option<f64>,
        question: Option<&str>,
        options: Vec<String>,
        max_answer: Option<i32>,
        reply_to_message_id: Option<&str>,
        path: Option<&str>,
        forwarded: bool,
    ) -> Result<Message, String> {
        if let Some(p) = path {
            let roots = crate::media_store::media_read_roots(&self.data_dir);
            crate::media_store::validated_media_path(std::path::Path::new(p), &roots)?;
        }
        self.ensure_running(account_id)?;
        let conv = self
            .db
            .get_conversation(conversation_id)
            .map_err(|e| e.to_string())?;
        let reply = self.reply_for_send(conversation_id, reply_to_message_id)?;
        let body = match kind {
            "location" => caption
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| "[Location]".into()),
            "poll" => question
                .filter(|s| !s.is_empty())
                .or(caption)
                .map(str::to_string)
                .unwrap_or_else(|| "[Poll]".into()),
            "ptt" | "audio" => caption
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| "[Audio]".into()),
            "image" | "gif" => caption
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| "[Image]".into()),
            "video" => caption
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| "[Video]".into()),
            "sticker" => "[Sticker]".into(),
            _ => caption
                .filter(|s| !s.is_empty())
                .or(filename)
                .map(str::to_string)
                .unwrap_or_else(|| "[Document]".into()),
        };
        let mut metadata = serde_json::json!({
            "media_type": kind,
        });
        let resolved_filename = filename
            .map(str::to_string)
            .or_else(|| mime.map(|m| format!("file{}", crate::media_store::mime_to_ext(m))));
        if let Some(name) = resolved_filename.as_deref() {
            metadata["filename"] = serde_json::Value::String(name.to_string());
        }
        if let Some(m) = mime {
            metadata["mime"] = serde_json::Value::String(m.to_string());
        }
        if let (Some(lat), Some(lng)) = (latitude, longitude) {
            metadata["latitude"] = serde_json::json!(lat);
            metadata["longitude"] = serde_json::json!(lng);
        }
        if kind == "poll" {
            if let Some(q) = question {
                metadata["question"] = serde_json::Value::String(q.to_string());
            }
            metadata["options"] = serde_json::json!(options.clone());
        }
        if let Some(b64) = data_base64.filter(|s| !s.is_empty()) {
            let mime_type = mime.unwrap_or("application/octet-stream");
            metadata["media_data"] =
                serde_json::Value::String(format!("data:{mime_type};base64,{b64}"));
        }
        if let Some(r) = &reply {
            metadata["reply_to"] = r.meta.clone();
        }
        if let Some(p) = path {
            metadata["media_path"] = serde_json::Value::String(p.to_string());
        }
        if forwarded {
            metadata["forwarded"] = serde_json::Value::Bool(true);
        }
        let mut msg = Message {
            id: Uuid::new_v4().to_string(),
            conversation_id: conversation_id.to_string(),
            remote_id: None,
            sender_id: None,
            sender_name: Some("You".into()),
            direction: MessageDirection::Outbound,
            body,
            timestamp: Utc::now(),
            status: MessageStatus::Pending,
            metadata,
            starred: false,
            pinned: false,
            reactions: Vec::new(),
            reply: None,
        };
        self.db.insert_message(&msg).map_err(|e| e.to_string())?;
        if msg.metadata.get("media_data").is_some() {
            msg = self.db.get_message(conversation_id, &msg.id).map_err(|e| e.to_string())?;
        }
        self.db.resolve_reply(&mut msg);
        self.touch_activity(account_id);
        let conv = self.db.get_conversation(conversation_id).unwrap_or(conv);

        let b64_len = data_base64.map(|s| s.len()).unwrap_or(0);
        tracing::info!(
            "[send_attachment] kind={kind} mime={} b64_len={b64_len} remote_id={}",
            mime.unwrap_or("none"),
            conv.remote_id
        );
        if let Err(e) = self.send_to_connector(
            account_id,
            &ConnectorRequest::SendAttachment {
                account_id: account_id.to_string(),
                conversation_id: conv.remote_id.clone(),
                kind: kind.to_string(),
                caption: caption.map(str::to_string),
                text: caption.map(str::to_string),
                filename: resolved_filename,
                mime: mime.map(str::to_string),
                data_base64: data_base64.map(str::to_string),
                path: path.map(str::to_string),
                latitude,
                longitude,
                question: question.map(str::to_string),
                options,
                max_answer,
                reply_to_id: reply.as_ref().map(|r| r.remote_id.clone()),
                reply_to_sender: reply.as_ref().and_then(|r| r.sender.clone()),
                request_id: Some(msg.id.clone()),
                forwarded,
            },
        ) {
            tracing::error!("[send_attachment] send_to_connector failed: {e}");
            let _ = self
                .db
                .update_message_status(conversation_id, &msg.id, MessageStatus::Failed);
            msg.status = MessageStatus::Failed;
            self.emit(
                "message.sent",
                serde_json::json!({
                    "account_id": account_id,
                    "conversation_id": conversation_id,
                    "conversation": conv,
                    "message": msg,
                }),
            );
            return Err(e);
        }

        self.emit(
            "message.sent",
            serde_json::json!({
                "account_id": account_id,
                "conversation_id": conversation_id,
                "conversation": conv,
                "message": msg,
            }),
        );

        Ok(msg)
    }

    /// Forward messages of one chat to chats on any account, now or (with `send_at`) later.
    /// Returns one result per (target, source message), targets in the given order and sources
    /// in chat order.
    pub async fn forward_messages(
        self: &Arc<Self>,
        source_conversation_id: &str,
        message_ids: &[String],
        targets: &[ForwardTarget],
        send_at: Option<&str>,
    ) -> Result<Vec<ForwardResult>, String> {
        let source = self
            .db
            .get_conversation(source_conversation_id)
            .map_err(|e| e.to_string())?;
        let sources = forward::resolve_sources(&self.db, source_conversation_id, message_ids);
        if let Some(at) = send_at {
            return Ok(forward::schedule_forward(
                &self.db,
                &source.account_id,
                source_conversation_id,
                &sources,
                targets,
                at,
            ));
        }
        Ok(self
            .run_forward(None, &source.account_id, sources, targets)
            .await)
    }

    /// Send a scheduled forward that is due: the source message as it is stored now.
    /// The row id a scheduled mail is sent under, so that it is never sent a second time.
    fn mail_send_id(&self, msg: &ScheduledMessage) -> Option<String> {
        let account = self.db.get_account(&msg.dest_account_id).ok()?;
        (account.connector_id == "email" && Uuid::parse_str(&msg.id).is_ok()).then(|| msg.id.clone())
    }

    /// A send that returns only once the connector has answered.
    async fn send_waiting(
        self: &Arc<Self>,
        account_id: &str,
        conversation_id: &str,
        text: &str,
        forwarded: bool,
        client_id: String,
    ) -> Result<Message, String> {
        if let Some(earlier) = self.earlier_send(account_id, &client_id) {
            return earlier;
        }
        let extras = EmailExtras {
            client_message_id: Some(client_id),
            ..Default::default()
        };
        self.send_message_inner(
            account_id,
            conversation_id,
            text,
            None,
            forwarded,
            None,
            None,
            None,
            None,
            None,
            Vec::new(),
            extras,
            false,
            false,
            true,
        )
        .await
    }

    /// Send what is due. Mail waits for the server's answer, which can take minutes, so each
    /// mail chat runs on its own; `busy` keeps the next tick off the chats still waiting.
    pub async fn send_due_scheduled(self: &Arc<Self>, busy: &Arc<Mutex<HashSet<String>>>) {
        // Read before the due list: a chat that finishes in between is skipped, not repeated.
        let waiting = busy.lock().clone();
        let Ok(due) = self.db.due_scheduled_messages() else {
            return;
        };
        let mut mail: HashMap<String, Vec<ScheduledMessage>> = HashMap::new();
        let mut other = Vec::new();
        for msg in due {
            if waiting.contains(&msg.dest_conversation_id) {
                continue;
            }
            let is_mail = self
                .db
                .get_account(&msg.dest_account_id)
                .is_ok_and(|a| a.connector_id == "email");
            if is_mail {
                mail.entry(msg.dest_conversation_id.clone())
                    .or_default()
                    .push(msg);
            } else {
                other.push(msg);
            }
        }
        for (conversation, messages) in mail {
            busy.lock().insert(conversation.clone());
            let (this, busy) = (self.clone(), busy.clone());
            tokio::spawn(async move {
                for msg in messages {
                    this.send_scheduled(&msg).await;
                }
                busy.lock().remove(&conversation);
            });
        }
        for msg in other {
            self.send_scheduled(&msg).await;
        }
    }

    /// Send one scheduled message and record what really happened to it.
    async fn send_scheduled(self: &Arc<Self>, msg: &ScheduledMessage) {
        // An earlier one can take minutes, in which this one may have been edited or cancelled.
        let Some(msg) = self
            .db
            .due_scheduled_messages()
            .ok()
            .and_then(|due| due.into_iter().find(|m| m.id == msg.id))
        else {
            return;
        };
        let msg = &msg;
        let client_id = self.mail_send_id(msg);
        let sent = if msg.forward {
            self.send_scheduled_forward(msg).await
        } else if let Some(id) = client_id.clone() {
            self.send_waiting(
                &msg.dest_account_id,
                &msg.dest_conversation_id,
                &msg.body,
                false,
                id,
            )
            .await
            .map(drop)
        } else {
            self.send_message(
                &msg.dest_account_id,
                &msg.dest_conversation_id,
                &msg.body,
                None,
                false,
            )
            .await
            .map(drop)
        };
        let mut payload = serde_json::json!({
            "scheduled_message_id": msg.id,
            "conversation_id": msg.dest_conversation_id,
            "account_id": msg.dest_account_id,
        });
        match sent {
            Ok(()) => {
                let _ = self.db.mark_scheduled_message_sent(&msg.id);
                self.emit("scheduled_message.sent", payload);
            }
            Err(e) => {
                // A mail that may have gone out, or that sits in the chat with its own Retry,
                // is never sent again on its own.
                let has_row = client_id.is_some_and(|id| {
                    matches!(
                        self.find_sent_message(&msg.dest_account_id, &id),
                        Ok(Some(_))
                    )
                });
                let give_up = has_row || e.contains("send_uncertain:");
                let _ = self.db.mark_scheduled_message_attempt(&msg.id, &e, give_up);
                payload["error"] = serde_json::json!(e);
                self.emit("scheduled_message.failed", payload);
            }
        }
    }

    pub async fn send_scheduled_forward(self: &Arc<Self>, msg: &ScheduledMessage) -> Result<(), String> {
        let (Some(account_id), Some(conversation_id), Some(message_id)) = (
            msg.source_account_id.as_deref(),
            msg.source_conversation_id.as_deref(),
            msg.source_message_id.as_deref(),
        ) else {
            return Err("The forwarded message is missing".into());
        };
        let sources =
            forward::resolve_sources(&self.db, conversation_id, &[message_id.to_string()]);
        let target = ForwardTarget {
            account_id: msg.dest_account_id.clone(),
            conversation_id: msg.dest_conversation_id.clone(),
        };
        let client_id = self.mail_send_id(msg);
        let results = self
            .run_forward(client_id, account_id, sources, &[target])
            .await;
        match results.into_iter().next().map(|r| r.outcome) {
            Some(forward::ForwardOutcome::Sent) => Ok(()),
            Some(forward::ForwardOutcome::NotForwardable { reason }) => Err(reason),
            Some(forward::ForwardOutcome::Failed { error }) => Err(error),
            _ => Err("The forwarded message is missing".into()),
        }
    }

    async fn run_forward(
        self: &Arc<Self>,
        client_id: Option<String>,
        source_account_id: &str,
        sources: Vec<(String, Result<(Message, forward::ForwardItem), String>)>,
        targets: &[ForwardTarget],
    ) -> Vec<ForwardResult> {
        forward::run_forward(
            sources,
            targets,
            |msg| {
                let (this, account_id) = (self.clone(), source_account_id.to_string());
                async move { this.cached_media_path(&account_id, &msg).await }
            },
            |target, item| {
                let (this, client_id) = (self.clone(), client_id.clone());
                async move { this.send_forward_item(&target, item, client_id).await }
            },
        )
        .await
    }

    async fn send_forward_item(
        self: &Arc<Self>,
        target: &ForwardTarget,
        item: forward::ForwardItem,
        client_id: Option<String>,
    ) -> Result<(), String> {
        let (account_id, conversation_id) = (&target.account_id, &target.conversation_id);
        match item {
            forward::ForwardItem::Text(text) => match client_id {
                Some(id) => self
                    .send_waiting(account_id, conversation_id, &text, true, id)
                    .await
                    .map(drop),
                None => self
                    .send_message(account_id, conversation_id, &text, None, true)
                    .await
                    .map(drop),
            },
            forward::ForwardItem::Email(mail) => {
                let target = self
                    .db
                    .get_account(account_id)
                    .map_err(|e| e.to_string())?;
                // Fetch the original attachments before sending anything so a failed download
                // fails the whole forward instead of leaving a half-forwarded message.
                let attachments = self.original_attachments(&mail, &[]).await?;
                if target.connector_id == "email" {
                    let conversation = self
                        .db
                        .get_conversation(conversation_id)
                        .map_err(|e| e.to_string())?;
                    let recipient = email_forward_recipient(
                        &self.db,
                        target.identity.as_deref().unwrap_or(""),
                        &conversation,
                    )?;
                    let files = Self::read_attachments(attachments).await?;
                    let subject = forward::forward_subject(&mail);
                    let html = forward::forward_email_html(&mail);
                    let text = forward::format_email_for_chat(&mail, "email");
                    self.send_email_message(
                        account_id,
                        conversation_id,
                        &text,
                        Some(&html),
                        Some(&subject),
                        None,
                        Some(vec![recipient]),
                        None,
                        None,
                        false,
                        false,
                        files,
                        EmailExtras {
                            client_message_id: client_id,
                            ..Default::default()
                        },
                        None,
                    )
                    .await
                    .map(drop)
                } else {
                    let text = forward::format_email_for_chat(&mail, &target.connector_id);
                    self.send_message(account_id, conversation_id, &text, None, true)
                        .await?;
                    for (attachment, path) in attachments {
                        let mime = if attachment.mime.is_empty() {
                            "application/octet-stream"
                        } else {
                            attachment.mime.as_str()
                        };
                        let lower = mime.to_ascii_lowercase();
                        let kind = if lower.starts_with("image/") {
                            "image"
                        } else if lower.starts_with("video/") {
                            "video"
                        } else {
                            "document"
                        };
                        self.send_attachment(
                            account_id,
                            conversation_id,
                            kind,
                            None,
                            Some(&attachment.filename),
                            Some(mime),
                            None,
                            None,
                            None,
                            None,
                            Vec::new(),
                            None,
                            None,
                            Some(&path),
                            true,
                        )
                        .await?;
                    }
                    Ok(())
                }
            }
            forward::ForwardItem::Media(m) => self
                .send_attachment(
                    account_id,
                    conversation_id,
                    &m.kind,
                    m.caption.as_deref(),
                    m.filename.as_deref(),
                    m.mime.as_deref(),
                    None,
                    None,
                    None,
                    None,
                    Vec::new(),
                    None,
                    None,
                    m.path.as_deref(),
                    true,
                )
                .await
                .map(drop),
        }
    }

    /// Download a message's media through the normal download path and wait for the file.
    async fn cached_media_path(self: &Arc<Self>, account_id: &str, msg: &Message) -> Result<String, String> {
        const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(120);
        let cached = |m: &Message| {
            m.metadata
                .get("media_path")
                .and_then(|v| v.as_str())
                .filter(|p| std::path::Path::new(p).is_file())
                .map(str::to_string)
        };
        let mut events = self.subscribe();
        self.ensure_running(account_id)?;
        self.download_message_media(account_id, &msg.conversation_id, &msg.id, false)?;
        let wait = async {
            loop {
                match events.recv().await {
                    Ok(ev) if ev.kind == "media.downloaded" => {
                        let Some(done) = ev
                            .payload
                            .get("message")
                            .and_then(|m| serde_json::from_value::<Message>(m.clone()).ok())
                            .filter(|m| m.id == msg.id)
                        else {
                            continue;
                        };
                        return cached(&done).ok_or_else(|| {
                            done.metadata
                                .get("media_error")
                                .and_then(|v| v.as_str())
                                .unwrap_or("no file was saved")
                                .to_string()
                        });
                    }
                    Ok(_) => {}
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        let stored = self.db.get_message(&msg.conversation_id, &msg.id);
                        if let Some(path) = stored.ok().as_ref().and_then(cached) {
                            return Ok(path);
                        }
                    }
                    Err(broadcast::error::RecvError::Closed) => {
                        return Err("the app is shutting down".to_string())
                    }
                }
            }
        };
        tokio::time::timeout(DOWNLOAD_TIMEOUT, wait)
            .await
            .map_err(|_| "the download timed out".to_string())?
    }

    pub fn set_mail_window(&self, account_id: &str, months: u32) {
        // Offline and sleeping accounts pick up the saved window on authentication.
        let _ = self.send_to_connector(account_id, &ConnectorRequest::SetMailWindow {
            account_id: account_id.to_owned(),
            months,
        });
    }

    pub fn mark_mail_unread(&self, account_id: &str, remote: String) -> Result<(), String> {
        self.send_to_connector(
            account_id,
            &ConnectorRequest::MarkUnread {
                account_id: account_id.to_string(),
                conversation_id: remote,
            },
        )
    }

    pub fn mark_read_remote(&self, account_id: &str, conversation_id: &str) -> Result<(), String> {
        let conv = self
            .db
            .get_conversation(conversation_id)
            .map_err(|e| e.to_string())?;
        let message_id = self
            .db
            .last_inbound_remote_id(conversation_id)
            .ok()
            .flatten();
        self.send_to_connector(
            account_id,
            &ConnectorRequest::MarkRead {
                account_id: account_id.to_string(),
                conversation_id: conv.remote_id,
                message_id,
            },
        )
    }

    /// Apply one action to messages of one chat and report each message's outcome. Every message
    /// is checked against its network's action table first. The stored result arrives through
    /// the connector's facts, the same way a change made on the phone does.
    pub async fn apply_message_op(
        self: &Arc<Self>,
        conversation_id: &str,
        message_ids: &[String],
        op: MessageOp,
    ) -> Result<Vec<MessageOpResult>, String> {
        let conv = self
            .db
            .get_conversation(conversation_id)
            .map_err(|e| e.to_string())?;
        let account = self
            .db
            .get_account(&conv.account_id)
            .map_err(|e| e.to_string())?;
        let actions = message_actions(&account.connector_id);
        self.ensure_running(&account.id)?;
        self.touch_activity(&account.id);
        let now = Utc::now();
        let one = |message_id: String| {
            let (account_id, conv, op) = (&account.id, &conv, &op);
            async move {
                let outcome = async {
                    let msg = self
                        .db
                        .get_message(&conv.id, &message_id)
                        .map_err(|e| e.to_string())?;
                    message_ops::check_op(&actions, &msg, op, now).map_err(|r| r.to_string())?;
                    self.request_op(
                        account_id,
                        &conv.remote_id,
                        msg.remote_id.as_deref().unwrap_or_default(),
                        op,
                    )
                    .await
                }
                .await;
                MessageOpResult {
                    message_id,
                    error: outcome.err(),
                }
            }
        };
        Ok(futures_util::future::join_all(message_ids.iter().cloned().map(one)).await)
    }

    async fn request_op(
        &self,
        account_id: &str,
        conversation_remote: &str,
        message_remote: &str,
        op: &MessageOp,
    ) -> Result<(), String> {
        const OP_TIMEOUT: Duration = Duration::from_secs(30);
        let request_id = Uuid::new_v4().to_string();
        let (tx, rx) = oneshot::channel();
        self.pending_ops.lock().insert(request_id.clone(), tx);
        let sent = self.send_to_connector(
            account_id,
            &ConnectorRequest::MessageOp {
                account_id: account_id.to_string(),
                conversation_id: conversation_remote.to_string(),
                message_id: message_remote.to_string(),
                op: op.clone(),
                request_id: request_id.clone(),
            },
        );
        let reply = match sent {
            Ok(()) => tokio::time::timeout(OP_TIMEOUT, rx).await,
            Err(e) => {
                self.pending_ops.lock().remove(&request_id);
                return Err(e);
            }
        };
        self.pending_ops.lock().remove(&request_id);
        match reply {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(_)) => Err("The connector stopped before answering".into()),
            Err(_) => Err("The network did not answer in time".into()),
        }
    }

    async fn request_reply(
        &self,
        account_id: &str,
        request_id: String,
        req: ConnectorRequest,
        timeout: Duration,
    ) -> Result<Option<String>, String> {
        let (tx, rx) = oneshot::channel();
        self.pending_ops.lock().insert(request_id.clone(), tx);
        let sent = self.send_to_connector(account_id, &req);
        let reply = match sent {
            Ok(()) => match tokio::time::timeout(timeout, rx).await {
                Ok(Ok(result)) => result,
                Ok(Err(_)) => Err("The connector stopped before answering".into()),
                Err(_) => Err(NO_REPLY.into()),
            },
            Err(e) => Err(e),
        };
        self.pending_ops.lock().remove(&request_id);
        reply
    }

    /// Apply a provider-backed mailbox action to email messages; returns one outcome per id.
    pub async fn apply_mail_action(
        self: &Arc<Self>,
        conversation_id: &str,
        message_ids: &[String],
        action: &str,
        folder_id: Option<&str>,
    ) -> Result<Vec<MessageOpResult>, String> {
        if !matches!(
            action,
            "archive"
                | "trash"
                | "delete"
                | "spam"
                | "move"
                | "read"
                | "unread"
                | "star"
                | "unstar"
                | "add_label"
                | "remove_label"
        ) {
            return Err("Unknown mail action".into());
        }
        if matches!(action, "move" | "add_label" | "remove_label")
            && folder_id.is_none_or(|id| id.trim().is_empty())
        {
            return Err("Choose a mail folder first".into());
        }
        let conv = self
            .db
            .get_conversation(conversation_id)
            .map_err(|e| e.to_string())?;
        let account = self
            .db
            .get_account(&conv.account_id)
            .map_err(|e| e.to_string())?;
        if account.connector_id != "email" {
            return Err("Mail actions are only for email accounts".into());
        }
        self.ensure_running(&account.id)?;
        self.touch_activity(&account.id);
        let mut results = Vec::with_capacity(message_ids.len());
        for message_id in message_ids {
            let outcome = async {
                let msg = self
                    .db
                    .get_message(conversation_id, message_id)
                    .map_err(|e| e.to_string())?;
                let remote = msg
                    .remote_id
                    .clone()
                    .filter(|id| !id.is_empty())
                    .ok_or_else(|| "The message has not synced yet".to_string())?;
                let request_id = Uuid::new_v4().to_string();
                let req = ConnectorRequest::MailAction {
                    account_id: account.id.clone(),
                    conversation_id: conv.remote_id.clone(),
                    message_id: remote,
                    action: action.to_string(),
                    folder_id: folder_id
                        .filter(|id| !id.trim().is_empty())
                        .map(str::to_string),
                    request_id: request_id.clone(),
                };
                self.request_reply(
                    &account.id,
                    request_id,
                    req,
                    Duration::from_secs(45),
                )
                .await?;
                if action == "star" || action == "unstar" {
                    self.db
                        .set_message_starred(message_id, action == "star")
                        .map_err(|e| e.to_string())?;
                }
                Ok::<(), String>(())
            }
            .await;
            results.push(MessageOpResult {
                message_id: message_id.clone(),
                error: outcome.err(),
            });
        }
        Ok(results)
    }

    /// Save an email draft to the provider and remember its id on the conversation.
    /// `attachments: None` means the ones of this chat's last save.
    #[allow(clippy::too_many_arguments)]
    pub async fn save_email_draft(
        self: &Arc<Self>,
        account_id: &str,
        conversation_id: &str,
        draft_id: Option<&str>,
        to: Option<Vec<String>>,
        cc: Option<Vec<String>>,
        bcc: Option<Vec<String>>,
        subject: Option<&str>,
        text: &str,
        html: Option<&str>,
        reply_to_id: Option<&str>,
        attachments: Option<Vec<crate::models::EmailAttachmentInput>>,
        extras: EmailExtras,
        forward: Option<(&str, &[usize])>,
    ) -> Result<Option<String>, String> {
        const SAVE_TIMEOUT: Duration = Duration::from_secs(45);
        let account = self
            .db
            .get_account(account_id)
            .map_err(|e| e.to_string())?;
        if account.connector_id != "email" {
            return Err("Drafts are only for email accounts".into());
        }
        let epoch = self.mail.epoch(conversation_id);
        // Fetched before the lock, so that a slow download never holds back a send.
        let forwarded = match forward {
            Some((original, skip)) => {
                let files = self.draft_forward_files(account_id, conversation_id, original, skip, epoch);
                match files.await {
                    Some(files) => files,
                    None => return Ok(None),
                }
            }
            None => Vec::new(),
        };
        let _mail_order = self.mail.lock(conversation_id).lock_owned().await;
        if self.mail.epoch(conversation_id) != epoch {
            return Ok(None);
        }
        let attachments = match attachments {
            Some(files) => {
                self.mail
                    .keep_attachments(account_id, conversation_id, &files);
                files
            }
            None => self.mail.attachments(conversation_id).ok_or(
                "attachments_needed: Send the attachments again to save this draft",
            )?,
        };
        let mut attachments = attachments;
        attachments.extend(forwarded);
        self.ensure_running(account_id)?;
        let conv = self
            .db
            .get_conversation(conversation_id)
            .map_err(|e| e.to_string())?;
        let existing = draft_id
            .filter(|id| !id.is_empty())
            .map(str::to_string)
            .or_else(|| {
                conv.metadata
                    .get("email_draft_id")
                    .and_then(|v| v.as_str())
                    .filter(|id| !id.is_empty())
                    .map(str::to_string)
            });
        let request_id = Uuid::new_v4().to_string();
        let bcc = bcc.unwrap_or_default();
        let req = ConnectorRequest::SaveDraft {
            account_id: account_id.to_string(),
            conversation_id: conv.remote_id.clone(),
            draft_id: existing,
            to: to.unwrap_or_default(),
            cc: cc.unwrap_or_default(),
            recipient_names: mail::header_names(&extras.recipient_names, &bcc),
            bcc,
            // An empty subject is sent as such, so the connector never takes one from the body.
            subject: Some(subject.map(str::trim).unwrap_or_default().to_string()),
            text: text.to_string(),
            html: html.filter(|s| !s.trim().is_empty()).map(str::to_string),
            attachments,
            reply_to_id: reply_to_id
                .filter(|id| !id.is_empty())
                .map(str::to_string),
            request_id: request_id.clone(),
            from_name: mail::from_name(&account),
            from_address: self.sender_address(&account, extras.from_address.as_deref())?,
        };
        self.mail.late_drafts.lock().insert(
            request_id.clone(),
            (account_id.to_string(), conversation_id.to_string(), epoch),
        );
        let saved = self
            .request_reply(account_id, request_id.clone(), req, SAVE_TIMEOUT)
            .await;
        if saved.as_ref().err().map(String::as_str) != Some(NO_REPLY) {
            self.mail.late_drafts.lock().remove(&request_id);
        }
        let saved = saved?;
        if let Some(id) = saved.as_deref().filter(|id| !id.is_empty()) {
            self.remember_draft(account_id, &conv.remote_id, id);
        }
        Ok(saved)
    }

    fn remember_draft(&self, account_id: &str, remote_id: &str, draft_id: &str) {
        if let Ok(Some(conv)) = self.db.merge_conversation_metadata(
            account_id,
            remote_id,
            &serde_json::json!({ "email_draft_id": draft_id }),
        ) {
            self.emit(
                "conversation.updated",
                serde_json::json!({ "account_id": account_id, "conversation": conv }),
            );
        }
    }

    /// The provider made a draft for a save that was already given up on.
    fn settle_late_draft(&self, account_id: &str, conversation_id: &str, epoch: u64, id: &str) {
        let superseded = self.mail.epoch(conversation_id) != epoch;
        match self.db.get_conversation(conversation_id) {
            Ok(conv) if !superseded => self.remember_draft(account_id, &conv.remote_id, id),
            _ => {
                let _ = self.send_to_connector(
                    account_id,
                    &ConnectorRequest::DeleteDraft {
                        account_id: account_id.to_string(),
                        draft_id: id.to_string(),
                        request_id: Uuid::new_v4().to_string(),
                    },
                );
            }
        }
    }

    pub async fn delete_email_draft(
        self: &Arc<Self>,
        account_id: &str,
        conversation_id: &str,
    ) -> Result<(), String> {
        self.mail.supersede(conversation_id);
        let _mail_order = self.mail.lock(conversation_id).lock_owned().await;
        let conv = self
            .db
            .get_conversation(conversation_id)
            .map_err(|e| e.to_string())?;
        let draft_id = conv
            .metadata
            .get("email_draft_id")
            .and_then(|v| v.as_str())
            .filter(|id| !id.is_empty())
            .map(str::to_string);
        if let Some(draft_id) = draft_id {
            let request_id = Uuid::new_v4().to_string();
            let req = ConnectorRequest::DeleteDraft {
                account_id: account_id.to_string(),
                draft_id,
                request_id: request_id.clone(),
            };
            let _ = self.ensure_running(account_id);
            let _ = self
                .request_reply(account_id, request_id, req, Duration::from_secs(20))
                .await;
            self.remember_draft(account_id, &conv.remote_id, "");
        }
        Ok(())
    }

    /// Running email accounts among `ids` (all when `None`): the ones whose server can search.
    pub fn searchable_mail_accounts(&self, ids: Option<&[String]>) -> Vec<String> {
        self.db
            .list_accounts()
            .unwrap_or_default()
            .into_iter()
            .filter(|a| a.connector_id == "email" && !a.disabled)
            .map(|a| a.id)
            .filter(|id| ids.is_none_or(|ids| ids.contains(id)) && self.is_running(id))
            .collect()
    }

    /// Search one mail account on its server. Matching messages arrive through the normal
    /// history events before this returns, so the caller can then read them from the inbox.
    /// False when the server gave no answer.
    pub async fn search_mail_server(&self, account_id: &str, query: &str) -> bool {
        let request_id = Uuid::new_v4().to_string();
        let req = ConnectorRequest::SearchMail {
            account_id: account_id.to_string(),
            query: query.trim().to_string(),
            request_id: request_id.clone(),
        };
        self.request_reply(account_id, request_id, req, Duration::from_secs(25))
            .await
            .is_ok()
    }

    /// A connector's answer that no message op is waiting for: account status and send results.
    fn handle_reply(&self, resp: ConnectorResponse, default_account: &str) {
        let (db, event_tx) = (&self.db, &self.event_tx);
        match resp {
            ConnectorResponse::Status {
                account_id,
                status,
                identity,
            } => {
                let st = match status.as_str() {
                    "connected" => AccountStatus::Connected,
                    "connecting" => AccountStatus::Connecting,
                    "error" => AccountStatus::Error,
                    "awaiting_auth" => AccountStatus::AwaitingAuth,
                    "sleeping" => AccountStatus::Sleeping,
                    _ => AccountStatus::Disconnected,
                };
                let _ = db.update_account_status(&account_id, st);
                if let Some(id) = identity.as_deref() {
                    let _ = db.update_account_identity(&account_id, id);
                }
                self.emit(
                    "account.status",
                    serde_json::json!({
                        "account_id": account_id,
                        "status": status,
                        "identity": identity,
                    }),
                );
            }
            ConnectorResponse::Ok {
                request_id: Some(rid),
                message_id,
                account_id: resp_account,
                conversation_id,
            } => {
                let late = self.mail.late_drafts.lock().remove(&rid);
                if let Some((account, conversation, epoch)) = late {
                    if let Some(id) = message_id.filter(|id| !id.is_empty()) {
                        self.settle_late_draft(&account, &conversation, epoch, &id);
                    }
                    return;
                }
                let row = mail::row_of(&rid);
                let account = resp_account.as_deref();
                let reconciled = match (&message_id, &conversation_id) {
                    (Some(mid), _) => db.reconcile_send_ok(account, row, mid),
                    // A send reply (it names the chat) without a message id: the send went
                    // through, the id comes later with the echo.
                    (None, Some(_)) => db.mark_send_accepted(account, row),
                    (None, None) => return,
                };
                match reconciled {
                    Ok(r) => emit_send_reconcile(db, event_tx, account.unwrap_or(default_account), r),
                    Err(e) => tracing::warn!("send reply {rid}: {e}"),
                }
                self.settle_send(row, Ok(message_id.unwrap_or_default()));
            }
            ConnectorResponse::Error {
                message,
                account_id: resp_account,
                request_id: Some(rid),
                code,
            } => {
                if self.mail.late_drafts.lock().remove(&rid).is_some() {
                    return;
                }
                // Answers one send: fail that row, leave the account status alone.
                tracing::warn!("send {rid} failed: {message}");
                let row = mail::row_of(&rid);
                let account = resp_account.as_deref();
                if self.is_earlier_attempt(account.unwrap_or(default_account), row, &rid) {
                    return;
                }
                let uncertain = code.as_deref() == Some("send_uncertain");
                match db.reconcile_send_error(account, row, uncertain) {
                    Ok(r) => emit_send_reconcile(db, event_tx, account.unwrap_or(default_account), r),
                    Err(e) => tracing::warn!("send error reply {rid}: {e}"),
                }
                let message = if uncertain {
                    format!("send_uncertain: {message}")
                } else {
                    message
                };
                self.settle_send(row, Err(message));
            }
            ConnectorResponse::Error {
                message,
                account_id: resp_account,
                ..
            } => {
                let aid = resp_account.unwrap_or_else(|| default_account.to_string());
                let _ = db.update_account_status(&aid, AccountStatus::Error);
                self.emit(
                    "account.error",
                    serde_json::json!({ "account_id": aid, "message": message }),
                );
            }
            _ => {}
        }
    }

    /// A resend of an uncertain mail has its own request id; a late error of the attempt
    /// before it says nothing about the one now waiting.
    fn is_earlier_attempt(&self, account_id: &str, row: &str, rid: &str) -> bool {
        let attempt = rid
            .get(row.len() + 1..)
            .and_then(|n| n.parse::<u64>().ok())
            .unwrap_or(0);
        let current = self
            .db
            .conversation_of_message(account_id, row)
            .ok()
            .flatten()
            .and_then(|conv| self.db.get_message(&conv, row).ok())
            .and_then(|m| m.metadata["email_send_attempt"].as_u64())
            .unwrap_or(0);
        attempt < current
    }

    fn settle_send(&self, rid: &str, result: Result<String, String>) {
        if let Some(tx) = self.forget_send(rid) {
            let _ = tx.send(result);
        }
    }

    /// Stop waiting for a send, and do what had to wait for it.
    fn forget_send(&self, rid: &str) -> Option<oneshot::Sender<Result<String, String>>> {
        let waiter = self.pending_sends.lock().remove(rid);
        if let Err(e) = self.push_stale_aliases() {
            tracing::warn!("could not give the mail connector the new aliases: {e}");
        }
        waiter
    }

    /// Hand a connector reply to the message op waiting for it. False when none is waiting.
    fn settle_op(&self, resp: &ConnectorResponse) -> bool {
        let (rid, result) = match resp {
            ConnectorResponse::Ok {
                request_id: Some(rid),
                message_id,
                ..
            } => (rid, Ok(message_id.clone())),
            ConnectorResponse::Error {
                request_id: Some(rid),
                message,
                ..
            } => (rid, Err(message.clone())),
            _ => return false,
        };
        match self.pending_ops.lock().remove(rid) {
            Some(tx) => {
                let _ = tx.send(result);
                true
            }
            None => false,
        }
    }

    /// Wait for one account's `session_revoked`. A second sign-out for the same account is
    /// refused, so it cannot take the reply the first one is waiting for.
    fn register_revoke(
        &self,
        account_id: &str,
    ) -> Result<oneshot::Receiver<SessionRevokeOutcome>, String> {
        let mut pending = self.pending_revokes.lock();
        if pending.contains_key(account_id) {
            return Err("A sign-out is already running for this account.".into());
        }
        let (tx, rx) = oneshot::channel();
        pending.insert(account_id.to_string(), tx);
        Ok(rx)
    }

    /// Hand a `session_revoked` reply to the sign-out waiting for it. False when none is waiting.
    fn settle_revoke(&self, resp: &ConnectorResponse) -> bool {
        let ConnectorResponse::SessionRevoked {
            account_id,
            status,
            message,
            call_device,
        } = resp
        else {
            return false;
        };
        let Some(tx) = self.pending_revokes.lock().remove(account_id) else {
            return false;
        };
        let call_note = match call_device.as_deref() {
            Some("may_remain_linked") | Some("unknown") => {
                " WhatsApp calls use a separate linked device; remove it from Linked devices on your phone."
            }
            _ => "",
        };
        let outcome = SessionRevokeOutcome {
            status: *status,
            message: message.clone().unwrap_or_else(|| match status {
                SessionRevokeStatus::Revoked => "The session no longer works.".into(),
                SessionRevokeStatus::Requested => {
                    "The sign-out was accepted; the network cannot confirm it.".into()
                }
                SessionRevokeStatus::Failed => "The network did not end the session.".into(),
                SessionRevokeStatus::Unsupported => {
                    "This network has no session Fedchat can end.".into()
                }
            }),
        };
        let mut outcome = outcome;
        if !call_note.is_empty() && !outcome.message.contains("Linked devices") {
            outcome.message.push_str(call_note);
        }
        let _ = tx.send(outcome);
        true
    }

    /// Sign out of one account everywhere: ask the connector to invalidate the session on the
    /// network's side, then wipe this computer's copy.
    ///
    /// The local wipe always runs, so the app cannot keep using a session whose server-side copy
    /// may still live somewhere. `delete_chats` also drops the account's stored history; the
    /// account row and its settings stay.
    pub async fn revoke_session(
        self: &Arc<Self>,
        account_id: &str,
        terminate_other_sessions: bool,
        delete_chats: bool,
    ) -> Result<SessionRevokeOutcome, String> {
        const REVOKE_TIMEOUT: Duration = Duration::from_secs(60);
        let account = self.db.get_account(account_id).map_err(|e| e.to_string())?;

        // WhatsApp keeps its session in GOWA's shared store, so the device has to be removed
        // through the connector even when the account is detached; leaving it there would sign
        // the same device straight back in. The other networks store their session in the
        // account folder and keyring the core wipes below, so they are never started here.
        let needs_whatsapp_start =
            !self.is_running(account_id) && account.connector_id == "whatsapp";
        if needs_whatsapp_start {
            if let Err(e) = self.ensure_running(account_id) {
                tracing::warn!("revoke {account_id}: the WhatsApp connector could not start: {e}");
            }
        }
        let outcome = if !connector_can_revoke(&account.connector_id) {
            SessionRevokeOutcome {
                status: SessionRevokeStatus::Unsupported,
                message: "This network has no session Fedchat can end from here. Its local \
                          login was removed from this computer."
                    .into(),
            }
        } else if self.is_running(account_id) {
            let rx = self.register_revoke(account_id)?;
            let sent = self.send_to_connector(
                account_id,
                &ConnectorRequest::RevokeSession {
                    account_id: account_id.to_string(),
                    terminate_other_sessions,
                },
            );
            let reply = match sent {
                Ok(()) => tokio::time::timeout(REVOKE_TIMEOUT, rx).await,
                Err(e) => {
                    self.pending_revokes.lock().remove(account_id);
                    return Err(e);
                }
            };
            self.pending_revokes.lock().remove(account_id);
            match reply {
                Ok(Ok(outcome)) => outcome,
                Ok(Err(_)) => SessionRevokeOutcome {
                    status: SessionRevokeStatus::Failed,
                    message: "The connector stopped before it answered.".into(),
                },
                Err(_) => SessionRevokeOutcome {
                    status: SessionRevokeStatus::Failed,
                    message: "The network did not answer in time.".into(),
                },
            }
        } else {
            SessionRevokeOutcome {
                status: SessionRevokeStatus::Failed,
                message: "This account is not connected here, so the network was not asked to \
                          end the session. Its stored login was still removed from this computer."
                    .into(),
            }
        };

        self.stop_connector(account_id);
        let mut failures = wipe_account_files(&self.data_dir, account_id, &account.connector_id);
        if !failures.is_empty() {
            // The stopped sidecar may still hold a file open for a moment (Windows refuses to
            // delete an open file).
            tokio::time::sleep(Duration::from_secs(1)).await;
            failures = wipe_account_files(&self.data_dir, account_id, &account.connector_id);
        }
        let mut outcome = outcome;
        if !failures.is_empty() {
            outcome.message = format!(
                "{} This computer's copy was only partly removed: {}.",
                outcome.message,
                failures.join("; ")
            );
        }
        if delete_chats {
            self.db
                .delete_account_chats(account_id)
                .map_err(|e| e.to_string())?;
        }
        let _ = self.db.update_account_status(account_id, AccountStatus::Disconnected);
        let _ = self.event_tx.send(AppEvent {
            kind: "account.session.revoked".into(),
            payload: serde_json::json!({
                "account_id": account_id,
                "status": outcome.status,
                "message": outcome.message,
                "chats_deleted": delete_chats,
            }),
        });
        Ok(outcome)
    }

    /// Ask the connector to download one message's media into the cache.
    ///
    /// `auto` marks a download nobody asked for (rendering a thread): it only goes ahead when the
    /// effective auto-download setting (chat override, else account default, else built-in)
    /// allows that kind. User-initiated downloads (`auto == false`) always run. Returns whether
    /// a download was requested.
    pub fn download_message_media(
        &self,
        account_id: &str,
        conversation_id: &str,
        message_id: &str,
        auto: bool,
    ) -> Result<bool, String> {
        let conv = self
            .db
            .get_conversation(conversation_id)
            .map_err(|e| e.to_string())?;
        let msg = self
            .db
            .get_message(conversation_id, message_id)
            .map_err(|e| e.to_string())?;
        if auto {
            let account = self.db.get_account(account_id).map_err(|e| e.to_string())?;
            let kind = msg
                .metadata
                .get("media_type")
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            if !crate::models::AutoDownloadPrefs::allows_auto(
                kind,
                &conv.auto_download,
                &account.auto_download,
            ) {
                return Ok(false);
            }
        }
        let remote_id = msg
            .remote_id
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "Message has no remote id".to_string())?;
        if self
            .send_to_connector(
                account_id,
                &ConnectorRequest::DownloadMedia {
                    account_id: account_id.to_string(),
                    conversation_id: conv.remote_id.clone(),
                    message_id: remote_id.clone(),
                },
            )
            .is_err()
        {
            let _ =
                self.db
                    .mark_message_media_error(conversation_id, &msg.id, "connector unavailable");
            return Err("Connector is not running for this account".into());
        }
        Ok(true)
    }

    /// Ask for a shared post's counts, or act on it. `share` targets are Shuttle conversation
    /// ids of the same account.
    pub fn media_social(
        &self,
        account_id: &str,
        conversation_id: &str,
        message_id: &str,
        mut op: serde_json::Value,
        request_id: &str,
    ) -> Result<(), String> {
        let conv = self
            .db
            .get_conversation(conversation_id)
            .map_err(|e| e.to_string())?;
        let account = self.db.get_account(account_id).map_err(|e| e.to_string())?;
        if account.connector_id != "instagram" || conv.account_id != account_id {
            return Err("This network does not support that action".into());
        }
        let msg = self
            .db
            .get_message(conversation_id, message_id)
            .map_err(|e| e.to_string())?;
        let remote_id = msg
            .remote_id
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "Message has no remote id".to_string())?;
        if let Some(targets) = op.get_mut("to").and_then(|v| v.as_array_mut()) {
            for target in targets {
                let chat = self
                    .db
                    .get_conversation(target.as_str().unwrap_or_default())
                    .map_err(|e| e.to_string())?;
                if chat.account_id != account_id {
                    return Err("That chat belongs to another account".into());
                }
                *target = serde_json::Value::String(chat.remote_id);
            }
        }
        self.send_to_connector(
            account_id,
            &ConnectorRequest::MediaSocial {
                account_id: account_id.to_string(),
                conversation_id: conv.remote_id,
                message_id: remote_id,
                op,
                request_id: request_id.to_string(),
            },
        )
    }

    pub fn download_status_media(&self, account_id: &str, message_id: &str) -> Result<(), String> {
        if message_id.trim().is_empty() {
            return Err("Missing status message id".into());
        }
        self.send_to_connector(
            account_id,
            &ConnectorRequest::DownloadStatusMedia {
                account_id: account_id.to_string(),
                message_id: message_id.to_string(),
            },
        )
    }

    pub fn fetch_conversation_avatar(
        &self,
        account_id: &str,
        conversation_id: &str,
    ) -> Result<(), String> {
        let conv = self
            .db
            .get_conversation(conversation_id)
            .map_err(|e| e.to_string())?;
        self.send_to_connector(
            account_id,
            &ConnectorRequest::FetchAvatar {
                account_id: account_id.to_string(),
                conversation_id: conv.remote_id,
            },
        )
    }

    pub fn sync_conversation(&self, account_id: &str, conversation_id: &str) -> Result<(), String> {
        let conv = self
            .db
            .get_conversation(conversation_id)
            .map_err(|e| e.to_string())?;
        let since_message_id = self
            .db
            .last_inbound_remote_id(conversation_id)
            .ok()
            .flatten();
        self.send_to_connector(
            account_id,
            &ConnectorRequest::SyncChat {
                account_id: account_id.to_string(),
                conversation_id: conv.remote_id,
                since_message_id,
            },
        )
    }

    pub fn fetch_contact_profile(
        &self,
        account_id: &str,
        conversation_id: &str,
    ) -> Result<(), String> {
        let conv = self
            .db
            .get_conversation(conversation_id)
            .map_err(|e| e.to_string())?;
        self.send_to_connector(
            account_id,
            &ConnectorRequest::FetchContactProfile {
                account_id: account_id.to_string(),
                conversation_id: conv.remote_id,
            },
        )
    }

    pub fn start_call(
        &self,
        account_id: &str,
        conversation_id: &str,
        mode: &str,
        share_screen: bool,
    ) -> Result<CallState, String> {
        let conv = self
            .db
            .get_conversation(conversation_id)
            .map_err(|e| e.to_string())?;
        let call_id = Uuid::new_v4().to_string();
        {
            let mut links = self.calls.lock();
            links.retain(|link| {
                !(link.account_id == account_id
                    && link.remote_conversation_id == conv.remote_id
                    && link.connector_call_id.is_none())
            });
            links.push(CallLink {
                account_id: account_id.to_string(),
                call_id: call_id.clone(),
                connector_call_id: None,
                conversation_id: conversation_id.to_string(),
                remote_conversation_id: conv.remote_id.clone(),
            });
        }
        let started = self.send_to_connector(
            account_id,
            &ConnectorRequest::StartCall {
                account_id: account_id.to_string(),
                conversation_id: conv.remote_id.clone(),
                mode: mode.to_string(),
                share_screen,
                call_id: call_id.clone(),
            },
        );
        if let Err(e) = started {
            self.calls
                .lock()
                .retain(|link| link.call_id != call_id);
            return Err(e);
        }
        let state = CallState {
            call_id,
            conversation_id: conversation_id.to_string(),
            account_id: account_id.to_string(),
            direction: "outbound".into(),
            mode: mode.to_string(),
            status: "ringing".into(),
            remote_name: Some(conv.title.clone()),
            message: None,
            media_url: None,
        };
        self.emit(
            "call.ringing",
            serde_json::to_value(&state).unwrap_or_default(),
        );
        Ok(state)
    }

    pub fn accept_call(&self, account_id: &str, call_id: &str) -> Result<(), String> {
        self.send_to_connector(
            account_id,
            &ConnectorRequest::AcceptCall {
                account_id: account_id.to_string(),
                call_id: connector_call_id(&self.calls.lock(), call_id),
            },
        )
    }

    pub fn reject_call(&self, account_id: &str, call_id: &str) -> Result<(), String> {
        self.send_to_connector(
            account_id,
            &ConnectorRequest::RejectCall {
                account_id: account_id.to_string(),
                call_id: connector_call_id(&self.calls.lock(), call_id),
            },
        )
    }

    pub fn hangup_call(&self, account_id: &str, call_id: &str) -> Result<(), String> {
        self.send_to_connector(
            account_id,
            &ConnectorRequest::HangupCall {
                account_id: account_id.to_string(),
                call_id: connector_call_id(&self.calls.lock(), call_id),
            },
        )
    }

    pub fn set_call_muted(
        &self,
        account_id: &str,
        call_id: &str,
        muted: bool,
    ) -> Result<(), String> {
        self.send_to_connector(
            account_id,
            &ConnectorRequest::SetCallMuted {
                account_id: account_id.to_string(),
                call_id: connector_call_id(&self.calls.lock(), call_id),
                muted,
            },
        )
    }

    pub fn set_call_video(
        &self,
        account_id: &str,
        call_id: &str,
        action: &str,
    ) -> Result<(), String> {
        self.send_to_connector(
            account_id,
            &ConnectorRequest::SetCallVideo {
                account_id: account_id.to_string(),
                call_id: connector_call_id(&self.calls.lock(), call_id),
                action: action.to_string(),
            },
        )
    }

    pub fn set_call_screen_share(
        &self,
        account_id: &str,
        call_id: &str,
        active: bool,
    ) -> Result<(), String> {
        self.send_to_connector(
            account_id,
            &ConnectorRequest::SetCallScreenShare {
                account_id: account_id.to_string(),
                call_id: connector_call_id(&self.calls.lock(), call_id),
                active,
            },
        )
    }

    pub fn create_group(
        &self,
        account_id: &str,
        title: &str,
        participants: Vec<String>,
    ) -> Result<(), String> {
        self.send_to_connector(
            account_id,
            &ConnectorRequest::CreateGroup {
                account_id: account_id.to_string(),
                title: title.to_string(),
                participants,
            },
        )
    }

    /// Fire a `check_number` request; the connector answers with a `number.checked` event.
    pub fn check_number(
        &self,
        account_id: &str,
        phone: &str,
        request_id: &str,
    ) -> Result<(), String> {
        self.send_to_connector(
            account_id,
            &ConnectorRequest::CheckNumber {
                account_id: account_id.to_string(),
                phone: phone.to_string(),
                request_id: request_id.to_string(),
            },
        )
    }

    pub fn start_conversation(
        &self,
        account_id: &str,
        remote_id: &str,
        title: &str,
    ) -> Result<Conversation, String> {
        let remote = normalize_remote_id(remote_id)?;
        let ctype = if remote.ends_with("@g.us") {
            ConversationType::Group
        } else {
            ConversationType::Direct
        };
        let label = if title.trim().is_empty() {
            remote.clone()
        } else {
            title.trim().to_string()
        };
        self.db
            .ensure_conversation(account_id, &remote, &label, ctype)
            .map_err(|e| e.to_string())
    }

    pub fn stop_connector(&self, account_id: &str) {
        self.do_not_restart.lock().insert(account_id.to_string());
        self.sleeping.lock().remove(account_id);
        self.detach_account(account_id, true);
    }

    fn stop_child(child: &mut Child) {
        if let Some(pid) = child.id() {
            process_lock::kill_process(pid as i32);
        }
    }

    /// Tear down every sidecar (and recorded GOWA) — call on app quit.
    pub fn shutdown_all(&self) {
        let mut map = self.processes.lock();
        for (connector_id, mut running) in map.drain() {
            self.do_not_restart
                .lock()
                .extend(running.accounts.iter().cloned());
            let _ = running.tx.send(
                encode_line(&ConnectorRequest::Shutdown)
                    .unwrap_or_else(|_| "{\"type\":\"shutdown\"}\n".into()),
            );
            Self::stop_child(&mut running.child);
            process_lock::clear_pid(&self.data_dir, &connector_id);
        }
        drop(map);
        process_lock::stop_gowa(&self.data_dir);
    }

    /// Drop one account from a shared sidecar. If it was the last account, kill the process.
    fn detach_account(&self, account_id: &str, send_shutdown_if_last: bool) {
        let mut map = self.processes.lock();
        let Some(key) = map
            .iter()
            .find(|(_, p)| p.accounts.contains(account_id))
            .map(|(k, _)| k.clone())
        else {
            return;
        };
        let empty = {
            let Some(running) = map.get_mut(&key) else {
                return;
            };
            running.accounts.remove(account_id);
            let _ = running.tx.send(
                encode_line(&ConnectorRequest::Disconnect {
                    account_id: account_id.to_string(),
                })
                .unwrap_or_else(|_| {
                    format!("{{\"type\":\"disconnect\",\"account_id\":\"{account_id}\"}}\n")
                }),
            );
            running.accounts.is_empty()
        };
        self.end_calls_of(&[account_id.to_string()]);
        if empty {
            if let Some(mut running) = map.remove(&key) {
                if send_shutdown_if_last {
                    let _ = running.tx.send(
                        encode_line(&ConnectorRequest::Shutdown)
                            .unwrap_or_else(|_| "{\"type\":\"shutdown\"}\n".into()),
                    );
                }
                Self::stop_child(&mut running.child);
                process_lock::clear_pid(&self.data_dir, &key);
            }
        }
    }

    /// A call dies with the connector that carried it, and nobody else will report its end. The
    /// call panel, the ring tone and the window kept open for the call all wait for that event.
    fn end_calls_of(&self, accounts: &[String]) {
        let ended: Vec<CallLink> = {
            let mut links = self.calls.lock();
            let (ended, live) = links
                .drain(..)
                .partition(|link| accounts.contains(&link.account_id));
            *links = live;
            ended
        };
        for link in ended {
            self.emit(
                "call.error",
                serde_json::json!({
                    "call_id": link.call_id,
                    "conversation_id": link.conversation_id,
                    "account_id": link.account_id,
                    "direction": "outbound",
                    "mode": "audio",
                    "status": "error",
                    "message": "The account's connection stopped, so the call ended.",
                }),
            );
        }
    }

    async fn on_connector_exit(self: &Arc<Self>, connector_id: &str, generation: u64) {
        let accounts: Vec<String> = {
            let mut map = self.processes.lock();
            match map.get(connector_id) {
                Some(running) if running.generation == generation => {
                    let ids: Vec<String> = running.accounts.iter().cloned().collect();
                    map.remove(connector_id);
                    process_lock::clear_pid(&self.data_dir, connector_id);
                    ids
                }
                _ => return,
            }
        };
        self.end_calls_of(&accounts);
        let restart: Vec<String> = accounts
            .into_iter()
            .filter(|id| {
                !self.do_not_restart.lock().contains(id)
                    && !self.sleeping.lock().contains(id)
                    && self.db.get_account(id).ok().is_some_and(|a| !a.disabled)
            })
            .collect();
        if restart.is_empty() {
            return;
        }
        let streak = {
            let mut map = self.crash_streak.lock();
            let now = Instant::now();
            let streak = match map.get(connector_id) {
                Some((last, n)) if now.duration_since(*last) < CRASH_WINDOW => n + 1,
                _ => 1,
            };
            map.insert(connector_id.to_string(), (now, streak));
            streak
        };
        if streak > MAX_QUICK_EXITS {
            tracing::error!(
                "sidecar {connector_id} exited {streak} times in a row; not restarting it"
            );
            for account_id in restart {
                let _ = self
                    .db
                    .update_account_status(&account_id, AccountStatus::Error);
                self.emit(
                    "account.error",
                    serde_json::json!({
                        "account_id": account_id,
                        "message": format!(
                            "The {connector_id} connector keeps stopping right after it starts, so Fedchat gave up. Wait a minute and reconnect the account, or restart Fedchat."
                        ),
                    }),
                );
            }
            return;
        }
        let delay = restart_delay(streak);
        tracing::warn!(
            "sidecar {} exited; restarting {} account(s) in {}s",
            connector_id,
            restart.len(),
            delay.as_secs()
        );
        tokio::time::sleep(delay).await;
        for account_id in restart {
            if self.do_not_restart.lock().contains(&account_id)
                || self.sleeping.lock().contains(&account_id)
            {
                continue;
            }
            if self.is_running(&account_id) {
                continue;
            }
            let _ = self
                .db
                .update_account_status(&account_id, AccountStatus::Connecting);
            self.emit(
                "account.status",
                serde_json::json!({
                    "account_id": account_id,
                    "status": "connecting",
                }),
            );
            let creds = crate::secrets::load(&self.data_dir, &account_id);
            if let Err(e) = self.start_connector(connector_id, &account_id, creds) {
                tracing::warn!("restart {account_id}: {e}");
                let _ = self
                    .db
                    .update_account_status(&account_id, AccountStatus::Error);
                self.emit(
                    "account.error",
                    serde_json::json!({
                        "account_id": account_id,
                        "message": e,
                    }),
                );
            }
        }
    }
}

/// A saved session is a login, so it gets the same sealing as a password. Only these
/// connectors hand their session to Shuttle; the others keep their own store.
fn session_purpose(connector_id: &str, account_id: &str) -> Option<String> {
    match connector_id {
        "instagram" | "messenger" | "zalo" | "email" | "workai" => Some(format!("session:{connector_id}:{account_id}")),
        _ => None,
    }
}

/// The account folder a connector owns.
fn connector_account_dir(data_dir: &Path, connector_id: &str, account_id: &str) -> PathBuf {
    data_dir.join("connectors").join(connector_id).join(account_id)
}

/// Connectors that answer `RevokeSession` with a server-side sign-out. Signal has no such
/// request, so asking it would only wait for a timeout.
fn connector_can_revoke(connector_id: &str) -> bool {
    matches!(
        connector_id,
        "whatsapp" | "telegram" | "instagram" | "messenger" | "zalo" | "email" | "workai"
    )
}

/// Everything this computer stores for one account's login: the keyring secrets, the connector's
/// own folder, and the linked WhatsApp Web profile. Shared by "remove account" and "sign out
/// everywhere"; the stored chats live in the inbox and are dropped separately. Returns what
/// could not be removed, so nobody is told a login is gone when it is not.
fn wipe_account_files(data_dir: &Path, account_id: &str, connector_id: &str) -> Vec<String> {
    // The keyring entry and every chunk it names, plus the plaintext fallback file: a wipe that
    // cannot reach one of them must not be reported as a clean sign-out.
    let mut failures = crate::secrets::delete(data_dir, account_id);
    // The linked WhatsApp Web session belongs to the account, so losing the login loses it too.
    // Leaving it behind would keep a signed-in browser profile on disk.
    let folders = [
        connector_account_dir(data_dir, connector_id, account_id),
        data_dir
            .join("whatsapp-web")
            .join(crate::media_store::safe_dir_name(account_id)),
    ];
    for folder in folders {
        match std::fs::remove_dir_all(&folder) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => failures.push(format!("{} could not be removed ({e})", folder.display())),
        }
    }
    // macOS keeps the call window's WebKit data under an identifier, not in the profile folder.
    #[cfg(target_os = "macos")]
    if let Some(home) = std::env::var_os("HOME") {
        use sha2::{Digest, Sha256};
        let d = Sha256::digest(account_id.as_bytes());
        let h: String = d[..16].iter().map(|b| format!("{b:02X}")).collect();
        let uuid = format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32]);
        let store = Path::new(&home)
            .join("Library/WebKit/com.shuttle.app/WebsiteData/Default")
            .join(uuid);
        if let Err(e) = std::fs::remove_dir_all(&store) {
            if e.kind() != std::io::ErrorKind::NotFound {
                failures.push(format!("{} could not be removed ({e})", store.display()));
            }
        }
    }
    // The account's TDLib database went with its folder. GOWA's store is shared by every
    // WhatsApp account, so one account leaving does not settle it.
    if failures.is_empty() && matches!(connector_id, "telegram" | "messenger" | "zalo" | "instagram") {
        if let Some((_, purpose)) = database_key_purpose(connector_id, account_id) {
            if let Err(e) = restore_key::settle(data_dir, &purpose) {
                failures.push(format!("the restored backup's key could not be settled: {e}"));
            }
        }
    }
    failures
}

/// A plaintext session file from an older build.
fn legacy_session_path(data_dir: &Path, connector_id: &str, account_id: &str) -> Option<PathBuf> {
    match connector_id {
        "instagram" | "messenger" => Some(
            connector_account_dir(data_dir, connector_id, account_id).join("session.json"),
        ),
        _ => None,
    }
}

fn sealed_session_path(data_dir: &Path, connector_id: &str, account_id: &str) -> PathBuf {
    connector_account_dir(data_dir, connector_id, account_id).join("session.enc")
}

const SEND_JOURNAL_LIMIT: usize = 1024 * 1024;

/// The email connector's send ledger, sealed beside its session so that a send does not have to
/// rewrite the whole session.
fn send_journal_path(data_dir: &Path, account_id: &str) -> PathBuf {
    connector_account_dir(data_dir, "email", account_id).join("send-journal.enc")
}

fn send_journal_purpose(account_id: &str) -> String {
    format!("send-journal:email:{account_id}")
}

/// The saved journal as base64, or empty when there is none.
fn load_send_journal(data_dir: &Path, account_id: &str) -> String {
    let path = send_journal_path(data_dir, account_id);
    match crate::crypto::open_file(&path, &send_journal_purpose(account_id)) {
        Ok(plain) => crate::crypto::encode_base64(&plain),
        Err(e) => {
            if path.exists() {
                tracing::warn!(account = account_id, "the send journal could not be unsealed: {e}");
            }
            String::new()
        }
    }
}

/// Overwrite a plaintext session in place before removing it: a copy taken earlier still reads
/// it, but a backup made after this does not. Best effort: copy-on-write filesystems and SSD
/// wear levelling can keep the old blocks anyway.
fn shred(path: &Path) {
    use std::io::Write as _;
    if let Ok(meta) = std::fs::metadata(path) {
        // Opened without truncation, so the zeros land on the file's own blocks.
        if let Ok(mut file) = std::fs::OpenOptions::new().write(true).open(path) {
            let zeros = vec![0u8; meta.len().min(1 << 20) as usize];
            let mut left = meta.len();
            while left > 0 {
                let chunk = zeros.len().min(left as usize);
                if file.write_all(&zeros[..chunk]).is_err() {
                    break;
                }
                left -= chunk as u64;
            }
            let _ = file.sync_all();
        }
    }
    let _ = std::fs::remove_file(path);
}

/// The saved session for a connector, sealed at rest. A legacy plaintext file is sealed once and
/// its plaintext removed.
fn load_session(
    data_dir: &Path,
    connector_id: &str,
    account_id: &str,
) -> Option<zeroize::Zeroizing<Vec<u8>>> {
    let Some(purpose) = session_purpose(connector_id, account_id) else {
        return None;
    };
    if connector_id == "messenger" {
        // Loading a pickle runs its code, so a legacy one is shredded unread.
        shred(&connector_account_dir(data_dir, connector_id, account_id).join("session.pkl"));
    }
    let sealed = sealed_session_path(data_dir, connector_id, account_id);
    match crate::crypto::open_file(&sealed, &purpose) {
        Ok(plain) => {
            // A plaintext file left by an interrupted migration is stale, and must still go.
            if let Some(legacy) = legacy_session_path(data_dir, connector_id, account_id) {
                if legacy.is_file() {
                    shred(&legacy);
                }
            }
            return Some(plain);
        }
        Err(e) => {
            if sealed.exists() {
                tracing::warn!(
                    account = account_id,
                    "the saved {connector_id} session could not be unsealed: {e}"
                );
            }
        }
    }
    let legacy = legacy_session_path(data_dir, connector_id, account_id)?;
    if !legacy.is_file() {
        return None;
    }
    let plain = zeroize::Zeroizing::new(std::fs::read(&legacy).ok()?);
    match crate::crypto::seal_file(&sealed, &purpose, &plain) {
        Ok(()) => {
            shred(&legacy);
            tracing::info!(account = account_id, "sealed the saved {connector_id} session");
            Some(plain)
        }
        Err(e) => {
            // Without a sealed copy the plaintext must stay readable, so the login is not lost.
            tracing::warn!(account = account_id, "could not seal the {connector_id} session: {e}");
            Some(plain)
        }
    }
}

/// A connector's refreshed session, sealed for the core. It never reaches the disk in the clear.
fn store_session(
    data_dir: &Path,
    connector_id: &str,
    account_id: &str,
    plain: &[u8],
) -> Result<(), String> {
    let Some(purpose) = session_purpose(connector_id, account_id) else {
        return Ok(());
    };
    crate::crypto::seal_file(
        &sealed_session_path(data_dir, connector_id, account_id),
        &purpose,
        plain,
    )
}

/// A typed number or a JID, as a JID. A bare number loses spaces, dashes, brackets, a leading `+`
/// and the `00` international prefix, and must then be a plausible E.164 length (7 to 15 digits).
fn normalize_remote_id(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    // Email compose drafts use `compose:<uuid>:<address>`; attachment-only forwards can omit the
    // address, so pass those through before the WhatsApp JID fallback inspects the digits.
    if trimmed.starts_with("compose:") || trimmed.contains('@') {
        return Ok(trimmed.to_string());
    }
    let digits: String = trimmed.chars().filter(|c| c.is_ascii_digit()).collect();
    let digits = digits.strip_prefix("00").unwrap_or(&digits);
    if !(7..=15).contains(&digits.len()) {
        return Err("Enter the full number with country code, e.g. +974 8899 8899".to_string());
    }
    Ok(format!("{digits}@s.whatsapp.net"))
}

fn value_to_string(value: Option<&serde_json::Value>) -> Option<String> {
    match value {
        Some(serde_json::Value::String(s)) => {
            let t = s.trim();
            if t.is_empty() {
                None
            } else {
                Some(t.to_string())
            }
        }
        Some(serde_json::Value::Number(n)) => Some(n.to_string()),
        _ => None,
    }
}

fn parse_ts_opt(value: Option<&serde_json::Value>) -> Option<DateTime<Utc>> {
    let dt = match value {
        Some(serde_json::Value::String(s)) => match s.trim().parse::<i64>() {
            Ok(n) => unix_to_utc(n),
            Err(_) => crate::db::parse_stored_datetime(s),
        },
        Some(serde_json::Value::Number(n)) => n.as_i64().and_then(unix_to_utc),
        _ => None,
    };
    dt.filter(|t| t.timestamp() > 0)
}

fn unix_to_utc(n: i64) -> Option<DateTime<Utc>> {
    if n <= 0 {
        return None;
    }
    let secs = if n > 10_000_000_000 { n / 1000 } else { n };
    DateTime::from_timestamp(secs, 0)
}

fn string_list(value: Option<&serde_json::Value>) -> Vec<String> {
    value
        .and_then(|v| v.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|v| value_to_string(Some(v)))
                .collect()
        })
        .unwrap_or_default()
}

fn emit_merges(
    db: &Database,
    event_tx: &broadcast::Sender<AppEvent>,
    account_id: &str,
    merged: &[crate::db::MergedAway],
) {
    for m in merged {
        let _ = event_tx.send(AppEvent {
            kind: "conversation.removed".into(),
            payload: serde_json::json!({
                "account_id": account_id,
                "conversation_id": m.removed_id,
                "into_conversation_id": m.into_id,
            }),
        });
    }
    let mut seen = HashSet::new();
    for m in merged {
        if !seen.insert(m.into_id.clone()) {
            continue;
        }
        if let Ok(conv) = db.get_conversation(&m.into_id) {
            let _ = event_tx.send(AppEvent {
                kind: "conversation.updated".into(),
                payload: serde_json::json!({ "account_id": account_id, "conversation": conv }),
            });
        }
    }
}

fn emit_send_reconcile(
    db: &Database,
    event_tx: &broadcast::Sender<AppEvent>,
    account_id: &str,
    result: crate::db::SendReconcile,
) {
    use crate::db::SendReconcile;
    let account_of = |conversation_id: &str| {
        db.conversation_account(conversation_id)
            .unwrap_or_else(|_| account_id.to_string())
    };
    match result {
        SendReconcile::Updated {
            conversation_id,
            message,
        } => {
            let _ = event_tx.send(AppEvent {
                kind: "message.updated".into(),
                payload: serde_json::json!({
                    "account_id": account_of(&conversation_id),
                    "conversation_id": conversation_id,
                    "message": message,
                }),
            });
        }
        SendReconcile::Removed {
            conversation_id,
            message_id,
        } => {
            let _ = event_tx.send(AppEvent {
                kind: "message.removed".into(),
                payload: serde_json::json!({
                    "account_id": account_of(&conversation_id),
                    "conversation_id": conversation_id,
                    "message_id": message_id,
                }),
            });
        }
        SendReconcile::Nothing => {}
    }
}

fn handle_conversation_event(
    db: &Database,
    event_tx: &broadcast::Sender<AppEvent>,
    account_id: &str,
    payload: &serde_json::Value,
) {
    let remote_id = value_to_string(payload.get("remote_id")).unwrap_or_default();
    if remote_id.is_empty() || remote_id.starts_with("status@") {
        return;
    }
    let history = payload
        .get("history")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let ev = crate::db::ConversationEvent {
        remote_id,
        alt_remote_ids: string_list(payload.get("alt_remote_ids")),
        names: payload.get("names").and_then(|v| v.as_object()).cloned(),
        is_self: payload
            .get("is_self")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        legacy_title: payload
            .get("title")
            .and_then(|v| v.as_str())
            .map(String::from),
        conversation_type: match payload.get("conversation_type").and_then(|v| v.as_str()) {
            Some("group") => Some(ConversationType::Group),
            Some("channel") => Some(ConversationType::Channel),
            Some("direct") => Some(ConversationType::Direct),
            _ => None,
        },
        last_message_at: parse_ts_opt(payload.get("last_message_at")),
        preview: payload
            .get("preview")
            .and_then(|v| v.as_str())
            .map(String::from),
        archived: payload.get("archived").and_then(|v| v.as_bool()),
        pinned: payload.get("pinned").and_then(|v| v.as_bool()),
        announce_only: payload.get("announce_only").and_then(|v| v.as_bool()),
        self_is_admin: payload.get("self_is_admin").and_then(|v| v.as_bool()),
        retitle: payload.get("retitle").and_then(|v| v.as_bool()).unwrap_or(false),
        history,
    };
    match db.apply_conversation_event(account_id, &ev) {
        Ok(out) => {
            emit_merges(db, event_tx, account_id, &out.merged);
            if out.changed && out.merged.is_empty() && !history {
                if let Some(conv) = out.conversation {
                    let _ = event_tx.send(AppEvent {
                        kind: "conversation.updated".into(),
                        payload: serde_json::json!({ "account_id": account_id, "conversation": conv }),
                    });
                }
            }
        }
        Err(e) => tracing::warn!("conversation event: {e}"),
    }
}

fn handle_message_event(
    db: &Database,
    config: &ConfigStore,
    event_tx: &broadcast::Sender<AppEvent>,
    event: &str,
    account_id: &str,
    payload: &serde_json::Value,
) {
    let remote_jid = value_to_string(payload.get("conversation_id"))
        .or_else(|| value_to_string(payload.get("remote_id")))
        .unwrap_or_default();
    if remote_jid.is_empty() || remote_jid.starts_with("status@") {
        return;
    }
    let msg_obj = payload.get("message").cloned().unwrap_or(payload.clone());
    let from_me = msg_obj
        .get("from_me")
        .and_then(|v| v.as_bool())
        .unwrap_or(event == "message.sent");
    let body = msg_obj
        .get("text")
        .and_then(|t| t.as_str())
        .or_else(|| msg_obj.get("body").and_then(|t| t.as_str()))
        .unwrap_or("")
        .to_string();
    let history = payload
        .get("history")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let has_media = msg_obj
        .get("media_type")
        .and_then(|v| v.as_str())
        .map(|s| !s.is_empty() && s != "text")
        .unwrap_or(false);
    let is_email = msg_obj
        .get("email")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    // Skip protocol stubs / empty rows: they would create blank threads.
    if body.trim().is_empty() && !has_media && !is_email {
        return;
    }
    // R1: bulk-sync rows need a real time; live rows without one are stamped now.
    let ts = match parse_ts_opt(msg_obj.get("timestamp")) {
        Some(t) => t,
        None if history => {
            tracing::warn!("dropping history message without a valid timestamp in {remote_jid}");
            return;
        }
        None => Utc::now(),
    };
    let preview = msg_obj
        .get("preview")
        .and_then(|v| v.as_str())
        .map(String::from)
        .unwrap_or_else(|| {
            let mut meta = msg_obj.clone();
            if meta.get("media_type").is_none() {
                if let Some(obj) = meta.as_object_mut() {
                    if let Some(t) = obj.get("text").and_then(|v| v.as_str()) {
                        if t.starts_with('[') && t.ends_with(']') {
                            obj.insert(
                                "media_type".into(),
                                serde_json::Value::String(t[1..t.len() - 1].to_string()),
                            );
                        }
                    }
                }
            }
            crate::db::message_preview(&body, &meta)
        });
    let fallback_title = if is_email {
        msg_obj
            .get("email_subject")
            .and_then(|v| v.as_str())
            .map(mail_thread_title)
            .filter(|t| t != "(no subject)")
    } else {
        None
    }
    .or_else(|| {
        msg_obj
            .get("sender_name")
            .and_then(|v| v.as_str())
            .map(str::to_string)
    })
    .unwrap_or_else(|| remote_jid.clone());
    let msg = Message {
        id: Uuid::new_v4().to_string(),
        conversation_id: String::new(),
        remote_id: value_to_string(msg_obj.get("id")),
        sender_id: value_to_string(msg_obj.get("sender_id")),
        sender_name: msg_obj
            .get("sender_name")
            .and_then(|v| v.as_str())
            .map(String::from),
        direction: if from_me {
            MessageDirection::Outbound
        } else {
            MessageDirection::Inbound
        },
        body,
        timestamp: ts,
        status: if from_me {
            MessageStatus::Sent
        } else {
            MessageStatus::Delivered
        },
        metadata: msg_obj.clone(),
        starred: false,
        pinned: false,
        reactions: Vec::new(),
        reply: None,
    };
    let alts = string_list(payload.get("alt_remote_ids"));
    let outcome = match db.ingest_message(
        account_id,
        &remote_jid,
        &alts,
        history,
        msg,
        &preview,
        &fallback_title,
    ) {
        Ok(o) => o,
        Err(e) => {
            tracing::warn!("ingest message: {e}");
            return;
        }
    };
    emit_merges(db, event_tx, account_id, &outcome.merged);
    match outcome.kind {
        crate::db::IngestKind::Inserted => {
            let (Some(conv), Some(mut msg)) = (outcome.conversation, outcome.message) else {
                return;
            };
            db.resolve_reply(&mut msg);
            // A reaction can be stored before its message arrives; show it from the start.
            if let Some(rid) = msg.remote_id.clone() {
                if let Ok(mut map) = db.reactions_for_targets(&conv.id, std::slice::from_ref(&rid)) {
                    if let Some(groups) = map.remove(&rid) {
                        msg.reactions = groups;
                    }
                }
            }
            if !from_me {
                if outcome.notify_eligible && !crate::main_window::on_screen() {
                    let cfg = config.get();
                    if notifications::should_notify_ids(db, &cfg, account_id, &conv.id) {
                        if let Ok(account) = db.get_account(account_id) {
                            // A bare media placeholder like `[image]` reads better as its preview.
                            let placeholder = msg.body.starts_with('[') && msg.body.ends_with(']');
                            notifications::notify_message(
                                &account,
                                &conv,
                                msg.sender_name.as_deref(),
                                if placeholder { &preview } else { &msg.body },
                            );
                        }
                    }
                }
                if !history {
                    apply_forward_rules(db, &conv, &msg);
                }
            }
            // Old bulk-sync rows stay silent; catch-up duplicates never reach this point.
            if outcome.emit_new {
                let unread_total = db.total_unread().unwrap_or(0);
                let _ = event_tx.send(AppEvent {
                    kind: event.to_string(),
                    payload: serde_json::json!({
                        "account_id": account_id,
                        "conversation_id": conv.id,
                        "conversation": conv,
                        "message": msg,
                        "unread_total": unread_total,
                    }),
                });
            }
        }
        crate::db::IngestKind::Adopted => {
            if let Some(conv) = outcome.conversation {
                let _ = event_tx.send(AppEvent {
                    kind: "conversation.updated".into(),
                    payload: serde_json::json!({
                        "account_id": account_id,
                        "conversation": conv,
                        "unread_total": db.total_unread().unwrap_or(0),
                    }),
                });
            }
            if let Some(msg) = outcome.message {
                let _ = event_tx.send(AppEvent {
                    kind: "message.updated".into(),
                    payload: serde_json::json!({
                        "account_id": account_id,
                        "conversation_id": msg.conversation_id,
                        "message": msg,
                    }),
                });
            }
        }
        crate::db::IngestKind::Duplicate => {
            if let (Some(conv), true) = (outcome.conversation, outcome.merged.is_empty()) {
                let _ = event_tx.send(AppEvent {
                    kind: "conversation.updated".into(),
                    payload: serde_json::json!({ "account_id": account_id, "conversation": conv }),
                });
            }
        }
    }
}

/// `reaction`: store the facts. Never touches the chat row (time, preview, unread); the UI is
/// told which messages now carry different reactions so an open thread updates in place.
fn handle_reaction_event(
    db: &Database,
    event_tx: &broadcast::Sender<AppEvent>,
    account_id: &str,
    payload: &serde_json::Value,
) {
    let remote_id = value_to_string(payload.get("remote_id"))
        .or_else(|| value_to_string(payload.get("conversation_id")))
        .unwrap_or_default();
    if remote_id.is_empty() || remote_id.starts_with("status@") {
        return;
    }
    let facts: Vec<crate::db::ReactionFact> = payload
        .get("reactions")
        .and_then(|v| v.as_array())
        .map(|rows| {
            rows.iter()
                .filter_map(|r| {
                    let target = value_to_string(r.get("target_message_id"))?;
                    let reactor = value_to_string(r.get("reactor_id"))?;
                    Some(crate::db::ReactionFact {
                        target_remote_id: target,
                        reactor_id: reactor,
                        reactor_name: value_to_string(r.get("reactor_name")),
                        emoji: r
                            .get("emoji")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                        at: parse_ts_opt(r.get("timestamp")).unwrap_or_else(Utc::now),
                        from_me: r.get("from_me").and_then(|v| v.as_bool()).unwrap_or(false),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    if facts.is_empty() {
        return;
    }
    let alts = string_list(payload.get("alt_remote_ids"));
    let history = payload
        .get("history")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let out = match db.apply_reactions(account_id, &remote_id, &alts, &facts) {
        Ok(o) => o,
        Err(e) => {
            tracing::warn!("reaction: {e}");
            return;
        }
    };
    let Some(conversation_id) = out.conversation_id else {
        return;
    };
    if out.changed_targets.is_empty() || (history && out.changed_targets.len() > 200) {
        // Bulk history imports are picked up by the next message-list load.
        return;
    }
    let updates = match db.reactions_for_targets(&conversation_id, &out.changed_targets) {
        Ok(map) => out
            .changed_targets
            .iter()
            .map(|t| {
                serde_json::json!({
                    "remote_id": t,
                    "reactions": map.get(t).cloned().unwrap_or_default(),
                })
            })
            .collect::<Vec<_>>(),
        Err(e) => {
            tracing::warn!("reaction readback: {e}");
            return;
        }
    };
    let _ = event_tx.send(AppEvent {
        kind: "message.reactions".into(),
        payload: serde_json::json!({
            "account_id": account_id,
            "conversation_id": conversation_id,
            "updates": updates,
        }),
    });
}

/// `poll.changed`: a vote, an edited question or an added option, folded into the poll message
/// that already exists. Never creates a message, so a vote never lands in the thread as text.
fn handle_poll_event(
    db: &Database,
    event_tx: &broadcast::Sender<AppEvent>,
    account_id: &str,
    payload: &serde_json::Value,
) {
    let remote = value_to_string(payload.get("remote_id"))
        .or_else(|| value_to_string(payload.get("conversation_id")))
        .unwrap_or_default();
    let poll_id = value_to_string(payload.get("poll_id")).unwrap_or_default();
    if remote.is_empty() || remote.starts_with("status@") || poll_id.is_empty() {
        return;
    }
    let definition = payload
        .get("poll")
        .and_then(|v| serde_json::from_value::<crate::models::PollData>(v.clone()).ok())
        .filter(|d| !d.question.trim().is_empty() || !d.options.is_empty());
    let vote = payload.get("vote").map(|v| crate::db::PollVoteFact {
        voter_id: value_to_string(v.get("voter_id")).unwrap_or_default(),
        voter_name: value_to_string(v.get("voter_name")),
        selected: string_list(v.get("selected")),
    });
    if definition.is_none() && vote.is_none() {
        return;
    }
    let alts = string_list(payload.get("alt_remote_ids"));
    let out = match db.apply_poll_change(
        account_id,
        &remote,
        &alts,
        &poll_id,
        definition.as_ref(),
        vote.as_ref(),
    ) {
        Ok(o) => o,
        Err(e) => {
            tracing::warn!("poll.changed: {e}");
            return;
        }
    };
    if !out.changed {
        if out.message.is_none() && out.conversation_id.is_some() {
            tracing::debug!("poll.changed: poll message {poll_id} is not stored yet, dropping");
        }
        return;
    }
    let Some(conversation_id) = out.conversation_id else {
        return;
    };
    if let Some(msg) = out.message {
        let _ = event_tx.send(AppEvent {
            kind: "message.updated".into(),
            payload: serde_json::json!({
                "account_id": account_id,
                "conversation_id": conversation_id,
                "message": msg,
            }),
        });
    }
    if let Some(conv) = out.conversation {
        let _ = event_tx.send(AppEvent {
            kind: "conversation.updated".into(),
            payload: serde_json::json!({ "account_id": account_id, "conversation": conv }),
        });
    }
}

/// `message.changed`: a stored message was edited, deleted for everyone, or deleted for me.
fn handle_message_change_event(
    db: &Database,
    event_tx: &broadcast::Sender<AppEvent>,
    account_id: &str,
    payload: &serde_json::Value,
) {
    let remote_id = value_to_string(payload.get("remote_id"))
        .or_else(|| value_to_string(payload.get("conversation_id")))
        .unwrap_or_default();
    let target = value_to_string(payload.get("message_id")).unwrap_or_default();
    if remote_id.is_empty() || remote_id.starts_with("status@") || target.is_empty() {
        return;
    }
    let change: crate::db::MessageChange =
        match serde_json::from_value(payload.get("change").cloned().unwrap_or_default()) {
            Ok(c) => c,
            Err(e) => {
                tracing::warn!("message.changed: {e}");
                return;
            }
        };
    let alts = string_list(payload.get("alt_remote_ids"));
    match db.apply_message_change(account_id, &remote_id, &alts, &target, &change) {
        Ok(out) => {
            emit_send_reconcile(db, event_tx, account_id, out.message);
            if let Some(conv) = out.conversation {
                let _ = event_tx.send(AppEvent {
                    kind: "conversation.updated".into(),
                    payload: serde_json::json!({ "account_id": account_id, "conversation": conv }),
                });
            }
        }
        Err(e) => tracing::warn!("message.changed: {e}"),
    }
}

fn handle_chat_read(
    db: &Database,
    event_tx: &broadcast::Sender<AppEvent>,
    account_id: &str,
    payload: &serde_json::Value,
) {
    let remote_id = value_to_string(payload.get("remote_id")).unwrap_or_default();
    let Some(read_through) = parse_ts_opt(payload.get("read_through")) else {
        return;
    };
    if remote_id.is_empty() || remote_id.starts_with("status@") {
        return;
    }
    let alts = string_list(payload.get("alt_remote_ids"));
    match db.apply_chat_read(account_id, &remote_id, &alts, read_through) {
        Ok(out) => {
            emit_merges(db, event_tx, account_id, &out.merged);
            if out.changed && out.merged.is_empty() {
                if let Some(conv) = out.conversation {
                    let unread_total = db.total_unread().unwrap_or(0);
                    let _ = event_tx.send(AppEvent {
                        kind: "conversation.updated".into(),
                        payload: serde_json::json!({
                            "account_id": account_id,
                            "conversation": conv,
                            "unread_total": unread_total,
                        }),
                    });
                }
            }
        }
        Err(e) => tracing::warn!("chat.read: {e}"),
    }
}

/// `message.status`: the other side received or read what we sent.
fn handle_message_status_event(
    db: &Database,
    event_tx: &broadcast::Sender<AppEvent>,
    account_id: &str,
    payload: &serde_json::Value,
) {
    let remote_id = value_to_string(payload.get("remote_id")).unwrap_or_default();
    if remote_id.is_empty() || remote_id.starts_with("status@") {
        return;
    }
    let status = match value_to_string(payload.get("status")).as_deref() {
        Some("delivered") => MessageStatus::Delivered,
        Some("read") => MessageStatus::Read,
        _ => return,
    };
    let ids = string_list(payload.get("message_ids"));
    let through = parse_ts_opt(payload.get("through"));
    if ids.is_empty() && through.is_none() {
        return;
    }
    let alts = string_list(payload.get("alt_remote_ids"));
    match db.apply_outbound_receipt(account_id, &remote_id, &alts, &ids, through, &status) {
        Ok(messages) => {
            for msg in messages {
                let _ = event_tx.send(AppEvent {
                    kind: "message.updated".into(),
                    payload: serde_json::json!({
                        "account_id": account_id,
                        "conversation_id": msg.conversation_id,
                        "message": msg,
                    }),
                });
            }
        }
        Err(e) => tracing::warn!("message.status: {e}"),
    }
}

async fn handle_connector_event(
    db: &Database,
    config: &ConfigStore,
    event_tx: &broadcast::Sender<AppEvent>,
    event: &str,
    account_id: &str,
    payload: serde_json::Value,
    calls: &Mutex<Vec<CallLink>>,
) {
    match event {
        "conversation.updated" => handle_conversation_event(db, event_tx, account_id, &payload),
        "message.received" | "message.sent" => {
            handle_message_event(db, config, event_tx, event, account_id, &payload)
        }
        "mail.draft_cleared" => {
            if let Some(remote) = payload.get("conversation_id").and_then(|v| v.as_str()) {
                if let Ok(Some(conv)) = db.merge_conversation_metadata(
                    account_id,
                    remote,
                    &serde_json::json!({ "email_draft_id": "" }),
                ) {
                    let _ = event_tx.send(AppEvent {
                        kind: "conversation.updated".into(),
                        payload: serde_json::json!({ "account_id": account_id, "conversation": conv }),
                    });
                }
            }
        }
        "mail.state" => {
            if let (Some(remote), Some(unread), Some(folders)) = (
                payload["remote_id"].as_str(),
                payload["unread"].as_u64(),
                payload["folders"].as_array(),
            ) {
                if let Ok(Some(conv)) =
                    db.apply_mail_state(account_id, remote, &serde_json::json!(folders), unread)
                {
                    let _ = event_tx.send(AppEvent {
                        kind: "conversation.updated".into(),
                        payload: serde_json::json!({
                            "account_id": account_id,
                            "conversation": conv,
                            "unread_total": db.total_unread().unwrap_or(0)
                        }),
                    });
                }
            }
        }
        "chat.read" => handle_chat_read(db, event_tx, account_id, &payload),
        "message.status" => handle_message_status_event(db, event_tx, account_id, &payload),
        "reaction" => handle_reaction_event(db, event_tx, account_id, &payload),
        "poll.changed" => handle_poll_event(db, event_tx, account_id, &payload),
        "message.changed" => handle_message_change_event(db, event_tx, account_id, &payload),
        "inbox.catchup" => {
            let _ = event_tx.send(AppEvent {
                kind: "inbox.catchup".into(),
                payload: serde_json::json!({ "account_id": account_id }),
            });
        }
        "chat.synced" => {
            let _ = event_tx.send(AppEvent {
                kind: "chat.synced".into(),
                payload: serde_json::json!({
                    "account_id": account_id,
                    "remote_id": payload.get("remote_id"),
                    "has_more": payload.get("has_more"),
                }),
            });
        }
        "chat.muted" => {
            let remote = value_to_string(payload.get("remote_id")).unwrap_or_default();
            if let Some(muted) = payload.get("muted").and_then(|v| v.as_bool()) {
                match db.set_muted_by_remote(account_id, &remote, muted) {
                    Ok(Some(conv)) => {
                        let _ = event_tx.send(AppEvent {
                            kind: "conversation.updated".into(),
                            payload: serde_json::json!({
                                "account_id": account_id,
                                "conversation": conv,
                                "unread_total": db.total_unread().unwrap_or(0),
                            }),
                        });
                    }
                    Ok(None) => {}
                    Err(e) => tracing::warn!("chat.muted: {e}"),
                }
            }
        }
        "chat.theme" => {
            let remote = value_to_string(payload.get("remote_id")).unwrap_or_default();
            // A merge ignores null, so false is what takes a theme off.
            let theme = payload
                .get("theme")
                .filter(|theme| theme.is_object())
                .cloned()
                .unwrap_or(serde_json::Value::Bool(false));
            match db.merge_conversation_metadata(
                account_id,
                &remote,
                &serde_json::json!({ "theme": theme }),
            ) {
                Ok(Some(conv)) => {
                    let _ = event_tx.send(AppEvent {
                        kind: "conversation.updated".into(),
                        payload: serde_json::json!({ "account_id": account_id, "conversation": conv }),
                    });
                }
                Ok(None) => {}
                Err(e) => tracing::warn!("chat.theme: {e}"),
            }
        }
        "sender.renamed" => {
            let text = |name: &str| value_to_string(payload.get(name)).unwrap_or_default();
            if let Err(e) =
                db.rename_sender(account_id, &text("remote_id"), &text("sender_id"), &text("name"))
            {
                tracing::warn!("sender.renamed: {e}");
            }
        }
        "history.state" => {
            let _ = event_tx.send(AppEvent {
                kind: "history.state".into(),
                payload: serde_json::json!({
                    "account_id": account_id,
                    "remote_id": payload.get("remote_id"),
                    "state": payload.get("state"),
                    "error": payload.get("error"),
                }),
            });
        }
        "status.feed" => {
            let _ = event_tx.send(AppEvent {
                kind: "status.feed".into(),
                payload: serde_json::json!({
                    "account_id": account_id,
                    "items": payload.get("items"),
                    "upsert": payload.get("upsert"),
                }),
            });
        }
        "status.media" => {
            let _ = event_tx.send(AppEvent {
                kind: "status.media".into(),
                payload: serde_json::json!({
                    "account_id": account_id,
                    "message_id": payload.get("message_id"),
                    "media_type": payload.get("media_type"),
                    "media_path": payload.get("media_path"),
                    "filename": payload.get("filename"),
                    "error": payload.get("error"),
                }),
            });
        }
        "account.connected" => {
            let _ = db.update_account_status(account_id, AccountStatus::Connected);
            if let Some(identity) = payload.get("identity").and_then(|v| v.as_str()) {
                let _ = db.update_account_identity(account_id, identity);
            }
            let _ = event_tx.send(AppEvent {
                kind: "account.connected".into(),
                payload: serde_json::json!({ "account_id": account_id }),
            });
            let _ = event_tx.send(AppEvent {
                kind: "history.sync.started".into(),
                payload: serde_json::json!({ "account_id": account_id }),
            });
        }
        // The connector saw another client use this account's session, or the network ended it.
        "account.session.alert" => handle_session_alert(db, event_tx, account_id, &payload),
        "history.sync.completed" => {
            let _ = db.refresh_conversation_previews(account_id);
            let _ = db.refresh_titles(account_id);
            let _ = event_tx.send(AppEvent {
                kind: "history.sync.completed".into(),
                payload: serde_json::json!({ "account_id": account_id }),
            });
        }
        "avatar.updated" => {
            let remote_id = value_to_string(payload.get("remote_id")).unwrap_or_default();
            if remote_id.is_empty() {
                return;
            }
            let mut patch = serde_json::Map::new();
            if let Some(data) = payload.get("avatar_data").and_then(|v| v.as_str()) {
                if !data.is_empty() {
                    patch.insert(
                        "avatar_data".into(),
                        serde_json::Value::String(data.to_string()),
                    );
                }
            }
            if patch.is_empty() {
                return;
            }
            if let Ok(Some(conv)) = db.merge_conversation_metadata(
                account_id,
                &remote_id,
                &serde_json::Value::Object(patch),
            ) {
                let _ = event_tx.send(AppEvent {
                    kind: "avatar.updated".into(),
                    payload: serde_json::json!({
                        "account_id": account_id,
                        "conversation_id": conv.id,
                        "remote_id": remote_id,
                        "avatar_data": conv.metadata.get("avatar_data"),
                    }),
                });
            }
        }
        "mail.folders" => {
            // Email mailbox/folder catalogue (ids, hierarchy, roles, counts) for the account.
            let folders = payload
                .get("folders")
                .cloned()
                .unwrap_or_else(|| serde_json::json!([]));
            if let Ok(account) =
                db.merge_account_metadata(account_id, &serde_json::json!({ "mail_folders": folders }))
            {
                let _ = event_tx.send(AppEvent {
                    kind: "account.mail_folders".into(),
                    payload: serde_json::json!({
                        "account_id": account_id,
                        "folders": account.metadata.get("mail_folders"),
                    }),
                });
            }
        }
        "folders.updated" => {
            // Telegram chat folders: the account keeps their names for the row above the chat list.
            let folders = payload
                .get("folders")
                .cloned()
                .unwrap_or_else(|| serde_json::json!([]));
            if let Ok(account) =
                db.merge_account_metadata(account_id, &serde_json::json!({ "folders": folders }))
            {
                let _ = event_tx.send(AppEvent {
                    kind: "account.folders".into(),
                    payload: serde_json::json!({
                        "account_id": account_id,
                        "folders": account.metadata.get("folders"),
                    }),
                });
            }
        }
        "chat.folders" => {
            // Which folders one chat belongs to. Kept as metadata; the list query reads it.
            let remote_id = value_to_string(payload.get("remote_id")).unwrap_or_default();
            if remote_id.is_empty() {
                return;
            }
            let ids = payload
                .get("folder_ids")
                .cloned()
                .unwrap_or_else(|| serde_json::json!([]));
            let _ = db.merge_conversation_metadata(
                account_id,
                &remote_id,
                &serde_json::json!({ "folder_ids": ids }),
            );
        }
        "folder.synced" => {
            // A whole folder was read: the open list can reload once instead of once per chat.
            let _ = event_tx.send(AppEvent {
                kind: "folder.synced".into(),
                payload: serde_json::json!({
                    "account_id": account_id,
                    "folder_id": value_to_string(payload.get("folder_id")),
                }),
            });
        }
        "account.avatar" => {
            let mut patch = serde_json::Map::new();
            if let Some(data) = payload.get("avatar_data").and_then(|v| v.as_str()) {
                if !data.is_empty() {
                    patch.insert(
                        "avatar_data".into(),
                        serde_json::Value::String(data.to_string()),
                    );
                }
            }
            if patch.is_empty() {
                return;
            }
            if let Ok(account) =
                db.merge_account_metadata(account_id, &serde_json::Value::Object(patch))
            {
                let _ = event_tx.send(AppEvent {
                    kind: "account.avatar".into(),
                    payload: serde_json::json!({
                        "account_id": account_id,
                        "avatar_data": account.metadata.get("avatar_data"),
                    }),
                });
            }
        }
        "media.social" => {
            let jid = value_to_string(payload.get("conversation_id")).unwrap_or_default();
            let message_id = value_to_string(payload.get("message_id")).unwrap_or_default();
            if jid.is_empty() || message_id.is_empty() {
                return;
            }
            let patch = match payload.get("social") {
                Some(social) => serde_json::json!({ "social": social }),
                None => serde_json::json!({}),
            };
            let msg = db
                .merge_message_metadata_by_remote(account_id, &jid, &message_id, &patch)
                .ok()
                .flatten();
            // The rest of the answer (comments, collections, cursor, error) goes through as is.
            let mut reply = payload.as_object().cloned().unwrap_or_default();
            reply.insert("account_id".into(), account_id.into());
            reply.insert("message".into(), serde_json::json!(msg));
            let _ = event_tx.send(AppEvent {
                kind: "media.social".into(),
                payload: serde_json::Value::Object(reply),
            });
        }
        "media.downloaded" => {
            let jid = value_to_string(payload.get("conversation_id")).unwrap_or_default();
            let message_id = value_to_string(payload.get("message_id")).unwrap_or_default();
            if message_id.is_empty() {
                return;
            }
            let mut patch = serde_json::Map::new();
            if let Some(mt) = payload.get("media_type").cloned() {
                patch.insert("media_type".into(), mt);
            }
            if let Some(path) = payload.get("media_path").and_then(|v| v.as_str()) {
                if !path.is_empty() {
                    patch.insert(
                        "media_path".into(),
                        serde_json::Value::String(path.to_string()),
                    );
                    patch.insert("media_error".into(), serde_json::Value::Null);
                }
            }
            if let Some(data) = payload.get("media_data").cloned() {
                patch.insert("media_data".into(), data);
            }
            if let Some(err) = payload.get("error").cloned() {
                patch.insert("media_error".into(), err);
            }
            let merged = serde_json::Value::Object(patch);
            let msg = if !jid.is_empty() {
                db.merge_message_metadata_by_remote(account_id, &jid, &message_id, &merged)
                    .ok()
                    .flatten()
            } else {
                None
            };
            let msg = if msg.is_some() {
                msg
            } else {
                db.merge_message_metadata_by_remote_id(account_id, &message_id, &merged)
                    .ok()
                    .flatten()
            };
            if let Some(msg) = msg {
                let _ = event_tx.send(AppEvent {
                    kind: "media.downloaded".into(),
                    payload: serde_json::json!({
                        "account_id": account_id,
                        "conversation_id": msg.conversation_id,
                        "message": msg,
                    }),
                });
            }
        }
        "media.thumbnails" => {
            // Previews the connector extracted for messages it already reported (facts only).
            let mut touched = false;
            for item in payload
                .get("items")
                .and_then(|v| v.as_array())
                .into_iter()
                .flatten()
            {
                let jid = value_to_string(item.get("conversation_id")).unwrap_or_default();
                let message_id = value_to_string(item.get("message_id")).unwrap_or_default();
                let path = item
                    .get("thumbnail_path")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default();
                if message_id.is_empty() || path.is_empty() {
                    continue;
                }
                let patch = serde_json::json!({ "thumbnail_path": path });
                let hit = (!jid.is_empty())
                    .then(|| {
                        db.merge_message_metadata_by_remote(account_id, &jid, &message_id, &patch)
                            .ok()
                            .flatten()
                    })
                    .flatten()
                    .or_else(|| {
                        db.merge_message_metadata_by_remote_id(account_id, &message_id, &patch)
                            .ok()
                            .flatten()
                    });
                touched |= hit.is_some();
            }
            if touched {
                let _ = event_tx.send(AppEvent {
                    kind: "media.thumbnails".into(),
                    payload: serde_json::json!({ "account_id": account_id }),
                });
            }
        }
        "contacts.synced" => {
            if let Some(rows) = payload.get("contacts").and_then(|v| v.as_array()) {
                for row in rows {
                    let remote_id = value_to_string(row.get("remote_id")).unwrap_or_default();
                    let name = row
                        .get("display_name")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    if remote_id.is_empty() || name.is_empty() {
                        continue;
                    }
                    let saved = row.get("saved").and_then(|v| v.as_bool());
                    let _ = db.upsert_contact_flagged(account_id, &remote_id, name, saved);
                }
            }
            let _ = db.refresh_titles(account_id);
            // A mention in an old preview gains its name as soon as the address book lands.
            let _ = db.refresh_conversation_previews(account_id);
            let _ = event_tx.send(AppEvent {
                kind: "contacts.synced".into(),
                payload: serde_json::json!({ "account_id": account_id }),
            });
            let _ = event_tx.send(AppEvent {
                kind: "inbox.catchup".into(),
                payload: serde_json::json!({ "account_id": account_id }),
            });
        }
        e if e.starts_with("call.") => {
            // A call event names the account it belongs to even when the connector omits it, so
            // one account's end can never clear another account's call.
            let mut payload = payload;
            if payload.get("account_id").is_none() && !account_id.is_empty() {
                if let Some(fields) = payload.as_object_mut() {
                    fields.insert("account_id".into(), serde_json::json!(account_id));
                }
            }
            let adopted = {
                let mut links = calls.lock();
                adopt_call_ids(&mut links, account_id, &mut payload)
            };
            match (e, adopted) {
                ("call.ended" | "call.error", Some(call_id)) => {
                    calls.lock().retain(|link| link.call_id != call_id);
                }
                ("call.ringing" | "call.connected", None) => {
                    remember_call(&mut calls.lock(), account_id, &payload);
                }
                _ => {}
            }
            let _ = event_tx.send(AppEvent {
                kind: e.to_string(),
                payload,
            });
        }
        _ => {
            let _ = event_tx.send(AppEvent {
                kind: event.to_string(),
                payload: serde_json::json!({ "account_id": account_id, "data": payload }),
            });
        }
    }
}

/// `account.session.alert`: another client used this account's keys, or the network ended the
/// session. A desktop notification is the point, so it fires even when the window is hidden.
fn handle_session_alert(
    db: &Database,
    event_tx: &broadcast::Sender<AppEvent>,
    account_id: &str,
    payload: &serde_json::Value,
) {
    let kind = payload
        .get("kind")
        .and_then(|v| v.as_str())
        .unwrap_or("session_alert");
    let message = payload
        .get("message")
        .and_then(|v| v.as_str())
        .unwrap_or("Another client used this account's session.");
    if let Ok(account) = db.get_account(account_id) {
        notifications::notify(
            &format!("{}: check this account", account.name),
            message,
        );
    }
    let _ = event_tx.send(AppEvent {
        kind: "account.session.alert".into(),
        payload: serde_json::json!({
            "account_id": account_id,
            "alert": kind,
            "message": message,
        }),
    });
}

fn apply_forward_rules(db: &Database, conv: &Conversation, msg: &Message) {
    let Ok(rules) = db.list_forward_rules() else {
        return;
    };
    let account = db.get_account(&conv.account_id).ok();
    let workspace = conv
        .workspace_id
        .as_deref()
        .or_else(|| account.as_ref().and_then(|a| a.workspace_id.as_deref()))
        .unwrap_or("default");
    let already_forwarded = msg.metadata.get("forwarded_from").is_some();

    for rule in rules {
        if !rule.enabled {
            continue;
        }
        if rule.inbound_only && msg.direction != MessageDirection::Inbound {
            continue;
        }
        if !rule.include_self
            && rule.dest_account_id == conv.account_id
            && rule.dest_conversation_id == conv.id
        {
            continue;
        }
        if let Some(source_account_id) = &rule.source_account_id {
            if source_account_id != &conv.account_id {
                continue;
            }
        }
        if let Some(source_conversation_id) = &rule.source_conversation_id {
            if source_conversation_id != &conv.id {
                continue;
            }
        }
        if let Some(source_workspace_id) = &rule.source_workspace_id {
            if source_workspace_id != workspace {
                continue;
            }
        }
        if let Some(keyword) = &rule.keyword {
            if !msg.body.to_lowercase().contains(&keyword.to_lowercase()) {
                continue;
            }
        }
        if rule.skip_if_forwarded && already_forwarded {
            continue;
        }

        let sender_prefix = if rule.strip_sender {
            String::new()
        } else {
            msg.sender_name
                .as_deref()
                .map(|name| format!("{name}: "))
                .unwrap_or_default()
        };
        let mut body = String::new();
        if let Some(prefix) = &rule.prefix {
            if !prefix.is_empty() {
                body.push_str(prefix);
                body.push('\n');
            }
        }
        body.push_str(&sender_prefix);
        body.push_str(&msg.body);
        if let Some(suffix) = &rule.suffix {
            if !suffix.is_empty() {
                body.push('\n');
                body.push_str(suffix);
            }
        }

        let send_at =
            (Utc::now() + chrono::TimeDelta::seconds(rule.delay_seconds.max(0))).to_rfc3339();
        let _ = db.schedule_message(&ScheduleMessageDraft {
            source_account_id: Some(conv.account_id.clone()),
            source_conversation_id: Some(conv.id.clone()),
            source_message_id: Some(msg.id.clone()),
            dest_account_id: rule.dest_account_id.clone(),
            dest_conversation_id: rule.dest_conversation_id.clone(),
            body,
            send_at,
            forward: false,
        });
    }
}

#[cfg(test)]
mod remote_id_tests {
    use super::normalize_remote_id;

    #[test]
    fn typed_numbers_become_phone_jids() {
        for raw in ["+974 8899 8899", "00974-8899-8899", " (974) 88998899 ", "97488998899"] {
            assert_eq!(normalize_remote_id(raw).unwrap(), "97488998899@s.whatsapp.net", "{raw}");
        }
    }

    #[test]
    fn jids_pass_through() {
        assert_eq!(normalize_remote_id("123@lid").unwrap(), "123@lid");
        assert_eq!(normalize_remote_id("120363@g.us").unwrap(), "120363@g.us");
        assert_eq!(normalize_remote_id("compose:abc:").unwrap(), "compose:abc:");
        assert_eq!(normalize_remote_id("compose:abc:sam@example.org").unwrap(), "compose:abc:sam@example.org");
    }

    #[test]
    fn implausible_numbers_are_rejected() {
        for raw in ["", "abc", "12345", "1234567890123456", "+00"] {
            assert!(normalize_remote_id(raw).is_err(), "{raw}");
        }
    }

    #[test]
    fn forwarding_to_an_email_chat_resolves_its_recipient() {
        use super::email_forward_recipient;
        use crate::db::Database;
        use crate::models::{
            ConversationType, Message, MessageDirection, MessageStatus,
        };
        use chrono::Utc;
        use serde_json::json;

        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(dir.path()).unwrap();
        let account = db.create_account("email", "Mail").unwrap().id;
        let compose = db
            .ensure_conversation(
                &account,
                "compose:draft:sam@example.org",
                "New email",
                ConversationType::Direct,
            )
            .unwrap();
        assert_eq!(
            email_forward_recipient(&db, "me@example.org", &compose).unwrap(),
            "sam@example.org"
        );

        let thread = db
            .ensure_conversation(&account, "mail:thread-1", "Subject", ConversationType::Direct)
            .unwrap();
        assert!(email_forward_recipient(&db, "me@example.org", &thread).is_err());

        let push = |id: &str, conversation_id: &str, direction: MessageDirection, metadata: serde_json::Value| {
            db.insert_message(&Message {
                id: id.to_string(),
                conversation_id: conversation_id.to_string(),
                remote_id: Some(id.to_string()),
                sender_id: None,
                sender_name: None,
                direction,
                body: "hello".into(),
                timestamp: Utc::now(),
                status: MessageStatus::Delivered,
                metadata,
                starred: false,
                pinned: false,
                reactions: Vec::new(),
                reply: None,
            })
            .unwrap();
        };
        push(
            "m1",
            &thread.id,
            MessageDirection::Inbound,
            json!({
                "email_from": [{"name": "Alice", "email": "alice@example.org"}],
                "email_reply_to": [{"name": "Reply desk", "email": "reply@example.org"}],
                "email_to": [{"name": "Me", "email": "me@example.org"}]
            }),
        );
        assert_eq!(
            email_forward_recipient(&db, "me@example.org", &thread).unwrap(),
            "reply@example.org"
        );

        let fresh = db
            .ensure_conversation(&account, "mail:thread-2", "Outbound", ConversationType::Direct)
            .unwrap();
        push(
            "m2",
            &fresh.id,
            MessageDirection::Outbound,
            json!({
                "email_from": [{"name": "Me", "email": "me@example.org"}],
                "email_to": [{"name": "Me", "email": "me@example.org"}, {"name": "Bob", "email": "bob@example.org"}]
            }),
        );
        assert_eq!(
            email_forward_recipient(&db, "me@example.org", &fresh).unwrap(),
            "bob@example.org"
        );
    }
}

/// The credentials field and key purpose of a connector's own database. One GOWA serves every
/// WhatsApp account, so its key is per install, not per account.
fn database_key_purpose(connector_id: &str, account_id: &str) -> Option<(&'static str, String)> {
    match connector_id {
        "telegram" => Some(("database_encryption_key", format!("telegram-db:{account_id}"))),
        "messenger" => Some(("database_encryption_key", format!("messenger-db:{account_id}"))),
        "zalo" => Some(("database_encryption_key", format!("zalo-db:{account_id}"))),
        "instagram" => Some(("database_encryption_key", format!("instagram-db:{account_id}"))),
        "whatsapp" => Some(("gowa_db_key", "gowa-db".to_string())),
        _ => None,
    }
}

/// The key a connector encrypts its local database with, derived from the data key, and the
/// restored backup's key for the same store while it still waits for a re-key.
fn add_database_key(
    data_dir: &Path,
    connector_id: &str,
    account_id: &str,
    credentials: &mut serde_json::Value,
) -> Result<(), String> {
    let Some((field, purpose)) = database_key_purpose(connector_id, account_id) else {
        return Ok(());
    };
    let key = crate::crypto::subkey(&purpose)?;
    let mut fields = vec![(field.to_string(), crate::crypto::encode_base64(&key[..]))];
    match restore_key::previous_subkey(data_dir, &purpose) {
        Ok(Some(previous)) => fields.push((
            format!("{field}_previous"),
            crate::crypto::encode_base64(&previous[..]),
        )),
        Ok(None) => {}
        // The stored fallback key is damaged. Starting the connector without the old key would
        // leave its store unopened on every attempt with only a generic failure, so say what is
        // wrong and where the entry is instead.
        Err(e) => return Err(e),
    }
    if !credentials.is_object() {
        *credentials = serde_json::json!({});
    }
    if let Some(obj) = credentials.as_object_mut() {
        for (name, value) in fields {
            obj.insert(name, serde_json::Value::String(value));
        }
    }
    Ok(())
}

#[cfg(test)]
mod session_tests {
    use super::*;

    fn account_dir_for(connector_id: &str, account_id: &str) -> (tempfile::TempDir, PathBuf) {
        crate::crypto::use_test_key();
        let data_dir = tempfile::tempdir().unwrap();
        let sealed = sealed_session_path(data_dir.path(), connector_id, account_id);
        std::fs::create_dir_all(sealed.parent().unwrap()).unwrap();
        (data_dir, sealed)
    }

    #[test]
    fn whatsapp_gets_one_gowa_key_for_every_account() {
        crate::crypto::use_test_key();
        let data_dir = tempfile::tempdir().unwrap();
        let mut first = serde_json::Value::Null;
        add_database_key(data_dir.path(), "whatsapp", "acc-1", &mut first).unwrap();
        let mut second = serde_json::json!({ "other": 1 });
        add_database_key(data_dir.path(), "whatsapp", "acc-2", &mut second).unwrap();
        let key = first["gowa_db_key"].as_str().expect("a key");
        assert_eq!(crate::crypto::decode_base64(key).unwrap().len(), 32);
        assert_eq!(second["gowa_db_key"], first["gowa_db_key"]);
        assert_eq!(second["other"], 1);
        let mut signal = serde_json::json!({});
        add_database_key(data_dir.path(), "signal", "acc-1", &mut signal).unwrap();
        assert!(signal.get("gowa_db_key").is_none());
        assert!(
            first.get("gowa_db_key_previous").is_none(),
            "no restore, no old key"
        );
    }

    #[test]
    fn a_damaged_stored_key_stops_the_connector_with_the_reason_in_its_error() {
        crate::crypto::use_test_key();
        let data_dir = tempfile::tempdir().unwrap();
        let local = *crate::crypto::data_key().unwrap().clone();
        std::fs::create_dir_all(data_dir.path().join("gowa/storages")).unwrap();
        std::fs::write(data_dir.path().join("gowa/storages/whatsapp.db"), b"x").unwrap();
        restore_key::keep(data_dir.path(), &[5u8; 32], &local).unwrap();
        let entry = restore_key::entry_path(data_dir.path());
        let mut raw = std::fs::read(&entry).unwrap();
        let last = raw.len() - 1;
        raw[last] ^= 0xff;
        std::fs::write(&entry, raw).unwrap();

        let err = add_database_key(data_dir.path(), "whatsapp", "acc-1", &mut serde_json::json!({}))
            .unwrap_err();

        assert!(err.contains("cannot be unsealed"), "{err}");
        assert!(
            err.contains("restore-previous-key.enc"),
            "the person is told which file to look at: {err}"
        );
    }

    #[test]
    fn a_restored_store_gets_the_backups_key_until_it_reports_the_current_one() {
        crate::crypto::use_test_key();
        let data_dir = tempfile::tempdir().unwrap();
        let local = *crate::crypto::data_key().unwrap().clone();
        let backup_key = [5u8; 32];
        std::fs::create_dir_all(data_dir.path().join("gowa/storages")).unwrap();
        std::fs::write(data_dir.path().join("gowa/storages/whatsapp.db"), b"x").unwrap();
        std::fs::create_dir_all(data_dir.path().join("connectors/telegram/acc-1/td.bin")).unwrap();
        restore_key::keep(data_dir.path(), &backup_key, &local).unwrap();

        let mut wa = serde_json::json!({});
        add_database_key(data_dir.path(), "whatsapp", "acc-9", &mut wa).unwrap();
        let expected = crate::crypto::subkey_with(&backup_key, "gowa-db").unwrap();
        assert_eq!(
            wa["gowa_db_key_previous"],
            crate::crypto::encode_base64(&expected[..])
        );
        assert_ne!(wa["gowa_db_key_previous"], wa["gowa_db_key"]);
        let mut tg = serde_json::json!({});
        add_database_key(data_dir.path(), "telegram", "acc-1", &mut tg).unwrap();
        let expected = crate::crypto::subkey_with(&backup_key, "telegram-db:acc-1").unwrap();
        assert_eq!(
            tg["database_encryption_key_previous"],
            crate::crypto::encode_base64(&expected[..])
        );

        // The Messenger store holds the keys of the encrypted chats.
        let mut ms = serde_json::json!({});
        add_database_key(data_dir.path(), "messenger", "acc-2", &mut ms).unwrap();
        let expected = crate::crypto::subkey("messenger-db:acc-2").unwrap();
        assert_eq!(ms["database_encryption_key"], crate::crypto::encode_base64(&expected[..]));
        assert!(ms.get("database_encryption_key_previous").is_none());

        restore_key::settle(data_dir.path(), "gowa-db").unwrap();
        let mut wa = serde_json::json!({});
        add_database_key(data_dir.path(), "whatsapp", "acc-9", &mut wa).unwrap();
        assert!(wa.get("gowa_db_key_previous").is_none(), "a re-keyed store gets no old key");
    }

    #[test]
    fn a_legacy_plaintext_session_is_sealed_once_and_removed() {
        let (data_dir, sealed) = account_dir_for("messenger", "acc-1");
        let legacy = sealed.with_file_name("session.json");
        std::fs::write(&legacy, br#"{"c_user":"42","xs":"token"}"#).unwrap();

        let first = load_session(data_dir.path(), "messenger", "acc-1").expect("loaded");
        assert_eq!(&first[..], br#"{"c_user":"42","xs":"token"}"#);
        assert!(!legacy.exists(), "the plaintext session is removed");
        let blob = std::fs::read(&sealed).unwrap();
        assert!(
            !blob.windows(6).any(|w| w == b"c_user"),
            "the session is not readable on disk"
        );

        let again = load_session(data_dir.path(), "messenger", "acc-1").expect("restart");
        assert_eq!(&again[..], &first[..], "a restart reads the same session");
    }

    #[test]
    fn a_plaintext_file_left_by_an_interrupted_migration_is_still_removed() {
        let (data_dir, sealed) = account_dir_for("messenger", "acc-1");
        store_session(data_dir.path(), "messenger", "acc-1", b"{\"c_user\":\"42\"}").unwrap();
        let legacy = sealed.with_file_name("session.json");
        std::fs::write(&legacy, br#"{"c_user":"42"}"#).unwrap();

        assert!(load_session(data_dir.path(), "messenger", "acc-1").is_some());
        assert!(!legacy.exists(), "the stale plaintext copy is gone");
    }

    #[test]
    fn a_legacy_pickle_is_removed_without_being_used() {
        let (data_dir, sealed) = account_dir_for("messenger", "acc-1");
        let pickle = sealed.with_file_name("session.pkl");
        std::fs::write(&pickle, b"not really a pickle").unwrap();
        assert!(load_session(data_dir.path(), "messenger", "acc-1").is_none());
        assert!(!pickle.exists(), "the unreadable legacy session is gone");
    }

    #[test]
    fn a_session_only_opens_for_the_account_it_was_sealed_for() {
        let (data_dir, sealed) = account_dir_for("instagram", "acc-1");
        store_session(data_dir.path(), "instagram", "acc-1", b"{\"sessionid\":\"s\"}").unwrap();

        let other = sealed_session_path(data_dir.path(), "instagram", "acc-2");
        std::fs::create_dir_all(other.parent().unwrap()).unwrap();
        std::fs::copy(&sealed, &other).unwrap();
        assert!(
            load_session(data_dir.path(), "instagram", "acc-2").is_none(),
            "a blob moved to another account does not open"
        );
    }

    #[test]
    fn a_tampered_session_is_not_passed_to_the_connector() {
        let (data_dir, sealed) = account_dir_for("instagram", "acc-1");
        store_session(data_dir.path(), "instagram", "acc-1", b"{\"sessionid\":\"s\"}").unwrap();
        let mut blob = std::fs::read(&sealed).unwrap();
        *blob.last_mut().unwrap() ^= 0x01;
        std::fs::write(&sealed, blob).unwrap();
        assert!(load_session(data_dir.path(), "instagram", "acc-1").is_none());
    }

    #[test]
    fn a_connector_that_keeps_its_own_store_gets_no_session_blob() {
        let data_dir = tempfile::tempdir().unwrap();
        assert!(load_session(data_dir.path(), "telegram", "acc-1").is_none());
        assert!(store_session(data_dir.path(), "whatsapp", "acc-1", b"x").is_ok());
        assert!(!sealed_session_path(data_dir.path(), "whatsapp", "acc-1").exists());
    }
}

#[cfg(test)]
mod restart_delay_tests {
    use super::restart_delay;

    #[test]
    fn backs_off_then_caps() {
        let secs: Vec<u64> = (1..=7).map(|n| restart_delay(n).as_secs()).collect();
        assert_eq!(secs, [2, 4, 8, 16, 30, 30, 30]);
    }
}

#[cfg(test)]
mod revoke_tests {
    use super::*;

    fn manager(data_dir: &Path) -> Arc<ConnectorManager> {
        crate::crypto::use_test_key();
        let db = Arc::new(Database::open(data_dir).unwrap());
        let config = Arc::new(ConfigStore::open(data_dir, db.clone()));
        let (event_tx, _) = broadcast::channel(16);
        Arc::new(ConnectorManager::new(
            db.clone(),
            config.clone(),
            data_dir.to_path_buf(),
            crate::telemetry::TelemetryManager::new("test", config, db),
            Arc::new(ComponentManager::new(data_dir, event_tx.clone())),
            event_tx,
        ))
    }

    /// An account whose login left a sealed session, keyring secrets and a connector folder.
    fn signed_in_account(dir: &Path, manager: &ConnectorManager, connector_id: &str) -> String {
        let account = manager.db.create_account(connector_id, "Work").unwrap();
        // The plaintext fallback is where the OS keyring would hold this; writing it directly
        // keeps the test off a real keyring, which a test machine may not have.
        crate::secrets::write_secret_file(
            &crate::secrets::secret_dir(dir).join(format!("{}.json", account.id)),
            br#"{"email":"a@b","password":"secret"}"#,
        )
        .unwrap();
        let folder = connector_account_dir(dir, connector_id, &account.id);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("state.bin"), b"session state").unwrap();
        store_session(dir, connector_id, &account.id, br#"{"cookies":"abc"}"#).unwrap();
        account.id
    }

    #[tokio::test]
    async fn a_revoke_wipes_the_session_secrets_and_connector_folder() {
        let dir = tempfile::tempdir().unwrap();
        let connectors = manager(dir.path());
        let account = signed_in_account(dir.path(), &connectors, "instagram");

        let outcome = connectors.revoke_session(&account, false, false).await.unwrap();

        // No connector process is running here, so the network step is reported, not claimed.
        assert_eq!(outcome.status, SessionRevokeStatus::Failed);
        assert!(!outcome.message.is_empty());
        assert!(
            !crate::secrets::secret_dir(dir.path())
                .join(format!("{account}.json"))
                .exists(),
            "the saved secret is gone"
        );
        assert!(load_session(dir.path(), "instagram", &account).is_none());
        assert!(!connector_account_dir(dir.path(), "instagram", &account).exists());
    }

    #[tokio::test]
    async fn stored_chats_survive_unless_the_person_asks_for_them_to_go() {
        let dir = tempfile::tempdir().unwrap();
        let connectors = manager(dir.path());
        // Messenger keeps its session in the account folder, so no connector process starts.
        let account = signed_in_account(dir.path(), &connectors, "messenger");
        let conv = connectors
            .db
            .ensure_conversation(&account, "1@s.whatsapp.net", "Sam", ConversationType::Direct)
            .unwrap();

        connectors.revoke_session(&account, false, false).await.unwrap();
        assert!(connectors.db.get_conversation(&conv.id).is_ok(), "chats stay");

        connectors.revoke_session(&account, false, true).await.unwrap();
        assert!(
            connectors.db.get_conversation(&conv.id).is_err(),
            "chats go when asked"
        );
        assert!(connectors.db.get_account(&account).is_ok(), "the account row stays");
    }

    #[tokio::test]
    async fn a_revoke_emits_one_account_scoped_event() {
        let dir = tempfile::tempdir().unwrap();
        let connectors = manager(dir.path());
        let account = signed_in_account(dir.path(), &connectors, "telegram");
        let mut events = connectors.subscribe();

        connectors.revoke_session(&account, true, false).await.unwrap();

        // Starting a connector can announce a status first; the revoke event is the one that
        // names its answer.
        let mut revoked = None;
        while let Ok(event) = events.try_recv() {
            if event.kind == "account.session.revoked" {
                revoked = Some(event);
                break;
            }
        }
        let event = revoked.expect("a revoke event");
        assert_eq!(event.payload["account_id"], account);
        assert_eq!(event.payload["status"], "failed");
    }

    #[tokio::test]
    async fn a_network_without_a_sign_out_request_is_not_asked_and_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let connectors = manager(dir.path());
        let account = signed_in_account(dir.path(), &connectors, "signal");

        let outcome = connectors.revoke_session(&account, false, false).await.unwrap();

        assert_eq!(outcome.status, SessionRevokeStatus::Unsupported);
        assert!(outcome.message.contains("no session"), "{}", outcome.message);
        assert!(!connector_account_dir(dir.path(), "signal", &account).exists());
    }

    #[test]
    fn a_second_sign_out_cannot_take_the_first_ones_reply() {
        let dir = tempfile::tempdir().unwrap();
        let connectors = manager(dir.path());
        let mut first = connectors.register_revoke("acc-1").unwrap();
        assert!(connectors.register_revoke("acc-1").is_err());

        let settled = connectors.settle_revoke(&ConnectorResponse::SessionRevoked {
            account_id: "acc-1".into(),
            status: SessionRevokeStatus::Revoked,
            message: None,
            call_device: None,
        });
        assert!(settled);
        assert_eq!(
            first.try_recv().unwrap().status,
            SessionRevokeStatus::Revoked,
            "the first caller still gets the connector's answer"
        );
    }

    #[tokio::test]
    async fn a_login_file_that_could_not_be_removed_is_reported_by_name_and_reason() {
        let dir = tempfile::tempdir().unwrap();
        let connectors = manager(dir.path());
        let account = signed_in_account(dir.path(), &connectors, "instagram");
        // Something sits at the fallback path that `remove_file` cannot remove, which is what a
        // refused delete looks like to `secrets::delete`.
        let fallback = crate::secrets::secret_dir(dir.path()).join(format!("{account}.json"));
        std::fs::remove_file(&fallback).unwrap();
        std::fs::create_dir(&fallback).unwrap();

        let outcome = connectors.revoke_session(&account, false, false).await.unwrap();

        assert!(
            outcome.message.contains("only partly removed"),
            "{}",
            outcome.message
        );
        assert!(
            outcome.message.contains("could not be removed"),
            "the reason is named, not just the leftover: {}",
            outcome.message
        );
        assert!(
            outcome.message.contains(&format!("{account}.json")),
            "the file that stayed is named: {}",
            outcome.message
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_login_that_could_not_be_removed_is_not_reported_as_removed() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let connectors = manager(dir.path());
        let account = signed_in_account(dir.path(), &connectors, "instagram");
        let parent = dir.path().join("connectors/instagram");
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o500)).unwrap();

        let outcome = connectors.revoke_session(&account, false, false).await;
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o700)).unwrap();

        let outcome = outcome.unwrap();
        assert!(
            outcome.message.contains("only partly removed"),
            "{}",
            outcome.message
        );
        assert!(outcome.message.contains("could not be removed"), "{}", outcome.message);
        assert!(connector_account_dir(dir.path(), "instagram", &account).exists());
    }

    #[test]
    fn every_network_offered_can_hold_an_account() {
        let dir = tempfile::tempdir().unwrap();
        let connectors = manager(dir.path());
        for info in connectors.list_connectors() {
            let made = connectors.db.create_account(&info.id, &info.name);
            assert!(made.is_ok(), "{}: {:?}", info.id, made.err());
        }
    }

    #[test]
    fn a_session_is_saved_only_for_a_known_account_of_that_connector() {
        let dir = tempfile::tempdir().unwrap();
        let connectors = manager(dir.path());
        let mine = connectors.db.create_account("instagram", "Mine").unwrap().id;
        let other = connectors.db.create_account("messenger", "Other").unwrap().id;

        assert_eq!(connectors.session_owner("instagram", Some(&mine), &mine).unwrap(), mine);
        assert_eq!(connectors.session_owner("instagram", None, &mine).unwrap(), mine);
        for claimed in ["../../secrets", "acc-1", &Uuid::new_v4().to_string(), &other] {
            assert!(
                connectors.session_owner("instagram", Some(claimed), &mine).is_err(),
                "{claimed}"
            );
        }
    }

    #[test]
    fn a_shredded_file_is_zeroed_in_place_then_removed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.json");
        std::fs::write(&path, br#"{"c_user":"42"}"#).unwrap();
        let link = dir.path().join("other-name");
        std::fs::hard_link(&path, &link).unwrap();

        shred(&path);

        assert!(!path.exists());
        assert_eq!(std::fs::read(&link).unwrap(), vec![0u8; 15], "the same file was zeroed");
    }

    #[test]
    fn a_session_alert_becomes_a_core_event_for_that_account_only() {
        let dir = tempfile::tempdir().unwrap();
        let connectors = manager(dir.path());
        let mine = connectors.db.create_account("whatsapp", "Mine").unwrap();
        let other = connectors.db.create_account("whatsapp", "Other").unwrap();
        let (tx, _) = broadcast::channel(16);
        let mut events = tx.subscribe();

        handle_session_alert(
            &connectors.db,
            &tx,
            &mine.id,
            &serde_json::json!({
                "kind": "whatsapp_stream_replaced",
                "message": "opened somewhere else",
            }),
        );

        let event = events.try_recv().unwrap();
        assert_eq!(event.kind, "account.session.alert");
        assert_eq!(event.payload["account_id"], mine.id);
        assert_eq!(event.payload["alert"], "whatsapp_stream_replaced");
        assert_eq!(event.payload["message"], "opened somewhere else");
        assert_ne!(mine.id, other.id);
    }
}

#[cfg(test)]
mod call_id_tests {
    use super::{adopt_call_ids, connector_call_id, remember_call, CallLink};
    use serde_json::json;

    fn outbound() -> Vec<CallLink> {
        vec![CallLink {
            account_id: "acc-a".into(),
            call_id: "core-1".into(),
            connector_call_id: None,
            conversation_id: "conv-1".into(),
            remote_conversation_id: "555@s.whatsapp.net".into(),
        }]
    }

    #[test]
    fn a_connector_naming_its_own_call_is_rewritten_to_the_ui_ids() {
        let mut links = outbound();
        let mut event = json!({
            "call_id": "peer-7",
            "conversation_id": "555@s.whatsapp.net",
            "direction": "outbound",
            "status": "connected"
        });
        assert_eq!(
            adopt_call_ids(&mut links, "acc-a", &mut event),
            Some("core-1".into())
        );
        assert_eq!(event["call_id"], "core-1");
        assert_eq!(event["conversation_id"], "conv-1");
        // A hangup from the UI now reaches the connector under the id it knows.
        assert_eq!(connector_call_id(&links, "core-1"), "peer-7");
        assert_eq!(event["direction"], "outbound");
    }

    #[test]
    fn the_connectors_later_events_still_land_on_the_same_call() {
        let mut links = outbound();
        let mut first = json!({ "call_id": "peer-7", "conversation_id": "555@s.whatsapp.net" });
        adopt_call_ids(&mut links, "acc-a", &mut first);
        let mut ended = json!({ "call_id": "peer-7", "status": "ended" });
        assert_eq!(
            adopt_call_ids(&mut links, "acc-a", &mut ended),
            Some("core-1".into())
        );
        assert_eq!(ended["call_id"], "core-1");
        assert_eq!(ended["conversation_id"], "conv-1");
    }

    #[test]
    fn a_connector_echoing_the_ui_id_needs_no_rewrite() {
        let mut links = outbound();
        let mut event = json!({ "call_id": "core-1", "conversation_id": "conv-1" });
        assert_eq!(
            adopt_call_ids(&mut links, "acc-a", &mut event),
            Some("core-1".into())
        );
        assert_eq!(connector_call_id(&links, "core-1"), "core-1");
    }

    #[test]
    fn a_late_event_about_the_previous_call_in_a_chat_does_not_touch_the_new_one() {
        let mut links = outbound();
        links[0].connector_call_id = Some("peer-1".into());
        links.push(CallLink {
            call_id: "core-2".into(),
            connector_call_id: None,
            ..links[0].clone()
        });
        let mut late = json!({ "call_id": "peer-1", "conversation_id": "555@s.whatsapp.net" });
        assert_eq!(
            adopt_call_ids(&mut links, "acc-a", &mut late),
            Some("core-1".into())
        );
        // The same event once the first call is gone, and one that names its core id.
        links.remove(0);
        let mut named = json!({
            "call_id": "peer-1",
            "client_call_id": "core-1",
            "conversation_id": "555@s.whatsapp.net"
        });
        assert_eq!(adopt_call_ids(&mut links, "acc-a", &mut named), None);
        let mut ringing = json!({
            "call_id": "peer-3",
            "conversation_id": "555@s.whatsapp.net",
            "direction": "inbound"
        });
        assert_eq!(adopt_call_ids(&mut links, "acc-a", &mut ringing), None);
        assert_eq!(links[0].connector_call_id, None);
        let mut new = json!({ "call_id": "peer-2", "client_call_id": "core-2" });
        assert_eq!(
            adopt_call_ids(&mut links, "acc-a", &mut new),
            Some("core-2".into())
        );
    }

    #[test]
    fn an_inbound_call_is_remembered_under_its_own_id() {
        let mut links = Vec::new();
        let ringing = json!({ "call_id": "peer-9", "conversation_id": "999@s.whatsapp.net" });
        remember_call(&mut links, "acc-a", &ringing);
        remember_call(&mut links, "acc-a", &json!({ "conversation_id": "x" }));
        assert_eq!(links.len(), 1);
        let mut ended = json!({ "call_id": "peer-9", "direction": "inbound" });
        assert_eq!(
            adopt_call_ids(&mut links, "acc-a", &mut ended),
            Some("peer-9".into())
        );
        assert_eq!(ended["conversation_id"], "999@s.whatsapp.net");
    }

    #[test]
    fn another_account_and_an_inbound_call_pass_through_untouched() {
        let mut links = outbound();
        let mut inbound = json!({
            "call_id": "peer-9",
            "conversation_id": "999@s.whatsapp.net",
            "direction": "inbound"
        });
        let before = inbound.clone();
        assert_eq!(adopt_call_ids(&mut links, "acc-a", &mut inbound), None);
        assert_eq!(inbound, before);
        let mut other_account = json!({ "call_id": "peer-7", "conversation_id": "conv-1" });
        assert_eq!(
            adopt_call_ids(&mut links, "acc-b", &mut other_account),
            None
        );
        // An unlinked call keeps the id the connector gave it, which is what accept and
        // reject send back.
        assert_eq!(connector_call_id(&links, "peer-9"), "peer-9");
    }
}
