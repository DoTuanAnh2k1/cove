use crate::calendar::{CalendarService, CalendarStore, KeyringCredentials};
use crate::components::ComponentManager;
use crate::config::{AppConfig, ConfigStore};
use crate::connectors::{AppEvent, ConnectorManager};
use crate::db::Database;
use crate::models::*;
use crate::notifications;
use crate::telemetry::TelemetryManager;
use crate::updates::{UpdateCheck, UpdateManager};
use age::secrecy::SecretString;
use age::{Decryptor, Encryptor};
use parking_lot::Mutex;
use std::fs;
use std::io::Read;
use std::iter;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;
use tempfile::tempdir;

use tokio::sync::broadcast;

pub struct AppState {
    pub db: Arc<Database>,
    pub connectors: Arc<ConnectorManager>,
    pub components: Arc<ComponentManager>,
    pub config: Arc<ConfigStore>,
    pub telemetry: Arc<TelemetryManager>,
    pub updates: Arc<UpdateManager>,
    pub calendar: Arc<CalendarService>,
    pub started_at: std::time::Instant,
    /// Number of the newest inbox search; an older one stops when it sees this has moved on.
    pub inbox_search: Arc<std::sync::atomic::AtomicU64>,
}

#[tauri::command(async)]
pub fn list_accounts(state: State<'_, AppState>) -> Result<Vec<Account>, String> {
    let mut accounts = state.db.list_accounts().map_err(|e| e.to_string())?;
    for account in &mut accounts {
        if account.metadata.get("avatar_data").is_none() {
            if let Ok(Some(avatar)) = state.db.self_avatar(account) {
                if let Some(metadata) = account.metadata.as_object_mut() {
                    metadata.insert("avatar_data".into(), serde_json::Value::String(avatar));
                }
            }
        }
    }
    Ok(accounts)
}

#[tauri::command]
pub fn reorder_accounts(state: State<'_, AppState>, ids: Vec<String>) -> Result<(), String> {
    state.db.reorder_accounts(&ids).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_connector_requirements(
    state: State<'_, AppState>,
    connector_id: String,
) -> Result<crate::components::ConnectorRequirements, String> {
    state.components.get_connector_requirements(&connector_id)
}

#[tauri::command]
pub fn get_installed_components(
    state: State<'_, AppState>,
) -> Vec<crate::components::InstalledComponent> {
    state.components.installed_components()
}

/// Version and platform facts the About page shows and the feedback diagnostics line uses.
#[derive(Debug, Clone, serde::Serialize)]
pub struct AppInfo {
    pub version: String,
    pub os: String,
    pub platform: String,
}

#[tauri::command]
pub fn app_info() -> AppInfo {
    AppInfo {
        version: env!("CARGO_PKG_VERSION").to_string(),
        os: std::env::consts::OS.to_string(),
        platform: crate::components::platform_key().to_string(),
    }
}

#[tauri::command]
pub async fn components_overview(
    state: State<'_, AppState>,
) -> Result<crate::components::ComponentsOverview, String> {
    Ok(state.components.components_overview().await)
}

#[tauri::command]
pub async fn check_for_update(
    state: State<'_, AppState>,
    force: bool,
) -> Result<UpdateCheck, String> {
    state.updates.check(force).await
}

#[tauri::command]
pub async fn download_update(app: AppHandle, state: State<'_, AppState>) -> Result<String, String> {
    state.updates.download(&app).await
}

#[tauri::command]
pub fn run_update_installer(state: State<'_, AppState>) -> Result<(), String> {
    state.updates.run_installer()
}

#[tauri::command]
pub async fn ensure_connector_components(
    state: State<'_, AppState>,
    connector_id: String,
) -> Result<(), String> {
    state.components.clear_cancel();
    state
        .components
        .ensure_connector_installed_async(&connector_id)
        .await
}

#[tauri::command]
pub fn cancel_component_install(state: State<'_, AppState>) -> Result<(), String> {
    state.components.cancel_install();
    Ok(())
}

#[tauri::command]
pub fn list_connectors(state: State<'_, AppState>) -> Vec<ConnectorInfo> {
    state.connectors.list_connectors()
}

#[tauri::command]
pub fn create_account(
    state: State<'_, AppState>,
    connector_id: String,
    name: String,
) -> Result<Account, String> {
    let account = state
        .db
        .create_account(&connector_id, &name)
        .map_err(|e| e.to_string())?;
    // Kept only once the login succeeds: see `discard_pending_account`.
    let account = state
        .db
        .mark_setup_pending(&account.id)
        .map_err(|e| e.to_string())?;
    let mut props = serde_json::Map::new();
    props.insert("connector_type".into(), serde_json::json!(connector_id));
    state.telemetry.track("account_add_completed", props);
    Ok(account)
}

/// Drops an account whose login never succeeded (setup cancelled or failed). An account that
/// has logged in before is never touched. Returns whether anything was removed.
#[tauri::command]
pub fn discard_pending_account(
    app: AppHandle,
    state: State<'_, AppState>,
    account_id: String,
) -> Result<bool, String> {
    let Ok(account) = state.db.get_account(&account_id) else {
        return Ok(false);
    };
    if account
        .metadata
        .get(crate::db::SETUP_PENDING)
        .and_then(|v| v.as_bool())
        != Some(true)
    {
        return Ok(false);
    }
    crate::web_login::close(&app, &account_id);
    state
        .connectors
        .wipe_account(&account_id, &account.connector_id);
    state
        .db
        .delete_account(&account_id)
        .map_err(|e| e.to_string())?;
    Ok(true)
}

#[tauri::command]
pub fn delete_account(
    app: AppHandle,
    state: State<'_, AppState>,
    account_id: String,
) -> Result<(), String> {
    crate::web_login::close(&app, &account_id);
    let connector_id = state
        .db
        .get_account(&account_id)
        .map(|a| a.connector_id)
        .unwrap_or_default();
    state.connectors.wipe_account(&account_id, &connector_id);
    state
        .db
        .delete_account(&account_id)
        .map_err(|e| e.to_string())?;
    crate::media_store::drop_account_backgrounds(state.db.data_dir(), &account_id);
    let mut props = serde_json::Map::new();
    props.insert("connector_type".into(), serde_json::json!(connector_id));
    state.telemetry.track("account_removed", props);
    Ok(())
}

#[tauri::command]
pub fn update_account(
    state: State<'_, AppState>,
    account_id: String,
    patch: AccountPatch,
) -> Result<Account, String> {
    if patch.disabled == Some(true) {
        state.connectors.stop_connector(&account_id);
        let _ = state
            .db
            .update_account_status(&account_id, AccountStatus::Disconnected);
    }
    let account = state
        .db
        .patch_account(&account_id, &patch)
        .map_err(|e| e.to_string())?;
    if let Some(months) = patch.mail_sync_months {
        state.connectors.set_mail_window(&account_id, months);
    }
    if patch.disabled == Some(false) {
        let creds = crate::secrets::load(state.connectors.data_dir(), &account_id);
        let connectors = state.connectors.clone();
        let connector_id = account.connector_id.clone();
        let id = account_id.clone();
        tauri::async_runtime::spawn(async move {
            let _ = connectors.start_connector(&connector_id, &id, creds);
        });
    }
    Ok(account)
}

#[tauri::command]
pub fn wake_account(state: State<'_, AppState>, account_id: String) -> Result<String, String> {
    state.connectors.wake_account(&account_id)
}

/// Sign out of one account everywhere: ask the network to invalidate the session, then remove
/// this computer's copy. `delete_chats` also drops the account's stored history; the account
/// row, its settings and its name stay.
#[tauri::command]
pub async fn revoke_account_session(
    state: State<'_, AppState>,
    account_id: String,
    terminate_other_sessions: Option<bool>,
    delete_chats: Option<bool>,
) -> Result<crate::connectors::SessionRevokeOutcome, String> {
    let outcome = state
        .connectors
        .revoke_session(
            &account_id,
            terminate_other_sessions.unwrap_or(false),
            delete_chats.unwrap_or(false),
        )
        .await?;
    let mut props = serde_json::Map::new();
    props.insert("status".into(), serde_json::json!(outcome.status));
    props.insert(
        "terminate_other_sessions".into(),
        serde_json::json!(terminate_other_sessions.unwrap_or(false)),
    );
    props.insert(
        "chats_deleted".into(),
        serde_json::json!(delete_chats.unwrap_or(false)),
    );
    if let Ok(account) = state.db.get_account(&account_id) {
        props.insert("connector_type".into(), serde_json::json!(account.connector_id));
    }
    state.telemetry.track("account_session_revoked", props);
    Ok(outcome)
}

#[tauri::command(async)]
pub fn set_active_account(
    state: State<'_, AppState>,
    account_id: Option<String>,
) -> Result<(), String> {
    state.connectors.set_active_account(account_id);
    Ok(())
}

#[tauri::command(async)]
pub fn list_conversations(
    state: State<'_, AppState>,
    account_id: Option<String>,
    workspace_id: Option<String>,
    priority_group: Option<String>,
    folder_id: Option<String>,
    archived_only: Option<bool>,
    offset: Option<i64>,
    limit: Option<i64>,
    connector_ids: Option<Vec<String>>,
) -> Result<Vec<Conversation>, String> {
    let started = std::time::Instant::now();
    let result = state
        .db
        .list_conversations_in(
            account_id.as_deref(),
            workspace_id.as_deref(),
            priority_group.as_deref(),
            folder_id.as_deref(),
            archived_only.unwrap_or(false),
            offset.unwrap_or(0),
            limit.unwrap_or(30),
            connector_ids.as_deref().unwrap_or(&[]),
        )
        .map_err(|e| e.to_string());
    state.telemetry.time("chat_list", started);
    result
}

#[tauri::command]
pub fn count_conversations(
    state: State<'_, AppState>,
    account_id: Option<String>,
    workspace_id: Option<String>,
    priority_group: Option<String>,
    folder_id: Option<String>,
    archived_only: Option<bool>,
    connector_ids: Option<Vec<String>>,
) -> Result<i64, String> {
    state
        .db
        .count_conversations_in(
            account_id.as_deref(),
            workspace_id.as_deref(),
            priority_group.as_deref(),
            folder_id.as_deref(),
            archived_only.unwrap_or(false),
            connector_ids.as_deref().unwrap_or(&[]),
        )
        .map_err(|e| e.to_string())
}

/// One page of a chat's messages, oldest first, with whether the chat has more on each side.
#[tauri::command(async)]
pub fn get_messages(
    state: State<'_, AppState>,
    conversation_id: String,
    limit: Option<i64>,
    anchor: Option<MessageAnchor>,
) -> Result<MessagePage, String> {
    let started = std::time::Instant::now();
    let result = state
        .db
        .message_page(
            &conversation_id,
            anchor.as_ref().unwrap_or(&MessageAnchor::Newest),
            limit.unwrap_or(MESSAGE_PAGE_ROWS),
        )
        .map_err(|e| e.to_string());
    state.telemetry.time("chat_open", started);
    result
}

/// The default page a chat opens with.
pub const MESSAGE_PAGE_ROWS: i64 = 50;

#[tauri::command]
pub async fn read_inline_message_media(
    state: State<'_, AppState>,
    conversation_id: String,
    message_id: String,
) -> Result<String, String> {
    let db = state.db.clone();
    tauri::async_runtime::spawn_blocking(move || {
        db.inline_message_media(&conversation_id, &message_id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "Attachment data is unavailable".to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn send_message(
    state: State<'_, AppState>,
    account_id: String,
    conversation_id: String,
    text: String,
    reply_to_message_id: Option<String>,
) -> Result<Message, String> {
    state
        .connectors
        .send_message(
            &account_id,
            &conversation_id,
            &text,
            reply_to_message_id.as_deref(),
            false,
        )
        .await
}

/// Send an email from the rich composer with its HTML body, optional subject and attachments.
#[tauri::command]
pub async fn send_email_message(
    state: State<'_, AppState>,
    account_id: String,
    conversation_id: String,
    text: String,
    html: Option<String>,
    subject: Option<String>,
    reply_to_message_id: Option<String>,
    to: Option<Vec<String>>,
    cc: Option<Vec<String>>,
    bcc: Option<Vec<String>>,
    delivery_receipt: Option<bool>,
    read_receipt: Option<bool>,
    attachments: Option<Vec<EmailAttachmentInput>>,
    from_address: Option<String>,
    recipient_names: Option<std::collections::BTreeMap<String, String>>,
    forward_message_id: Option<String>,
    forward_skip_attachments: Option<Vec<usize>>,
    client_message_id: Option<String>,
) -> Result<Message, String> {
    let skipped = forward_skip_attachments.unwrap_or_default();
    state
        .connectors
        .send_email_message(
            &account_id,
            &conversation_id,
            &text,
            html.as_deref(),
            subject.as_deref(),
            reply_to_message_id.as_deref(),
            to,
            cc,
            bcc,
            delivery_receipt.unwrap_or(false),
            read_receipt.unwrap_or(false),
            attachments.unwrap_or_default(),
            crate::connectors::EmailExtras {
                from_address,
                recipient_names: recipient_names.unwrap_or_default(),
                client_message_id,
            },
            forward_message_id
                .as_deref()
                .map(|id| (id, skipped.as_slice())),
        )
        .await
}

/// The mail row a send asked for under `message_id` became, if it got that far.
#[tauri::command]
pub async fn find_sent_message(
    state: State<'_, AppState>,
    account_id: String,
    message_id: String,
) -> Result<Option<Message>, String> {
    state
        .connectors
        .find_sent_message(&account_id, &message_id)
}

/// Apply a provider-backed mailbox action to one or more messages in an email chat.
#[tauri::command]
pub async fn apply_mail_action(
    state: State<'_, AppState>,
    conversation_id: String,
    message_ids: Vec<String>,
    action: String,
    folder_id: Option<String>,
) -> Result<Vec<crate::connectors::MessageOpResult>, String> {
    state
        .connectors
        .apply_mail_action(&conversation_id, &message_ids, &action, folder_id.as_deref())
        .await
}

/// Save an email compose draft on the provider; returns the provider draft id when one was made.
#[tauri::command]
pub async fn save_email_draft(
    state: State<'_, AppState>,
    account_id: String,
    conversation_id: String,
    draft_id: Option<String>,
    to: Option<Vec<String>>,
    cc: Option<Vec<String>>,
    bcc: Option<Vec<String>>,
    subject: Option<String>,
    text: String,
    html: Option<String>,
    reply_to_message_id: Option<String>,
    attachments: Option<Vec<EmailAttachmentInput>>,
    from_address: Option<String>,
    recipient_names: Option<std::collections::BTreeMap<String, String>>,
    forward_message_id: Option<String>,
    forward_skip_attachments: Option<Vec<usize>>,
) -> Result<Option<String>, String> {
    let skipped = forward_skip_attachments.unwrap_or_default();
    state
        .connectors
        .save_email_draft(
            &account_id,
            &conversation_id,
            draft_id.as_deref(),
            to,
            cc,
            bcc,
            subject.as_deref(),
            &text,
            html.as_deref(),
            reply_to_message_id.as_deref(),
            attachments,
            crate::connectors::EmailExtras {
                from_address,
                recipient_names: recipient_names.unwrap_or_default(),
                client_message_id: None,
            },
            forward_message_id
                .as_deref()
                .map(|id| (id, skipped.as_slice())),
        )
        .await
}

#[tauri::command]
pub async fn delete_email_draft(
    state: State<'_, AppState>,
    account_id: String,
    conversation_id: String,
) -> Result<(), String> {
    state
        .connectors
        .delete_email_draft(&account_id, &conversation_id)
        .await
}

/// Discard an email compose draft: remove the provider copy and, when this is a local empty
/// new-message chat, delete that conversation too.
#[tauri::command]
pub async fn discard_email_compose(
    state: State<'_, AppState>,
    account_id: String,
    conversation_id: String,
) -> Result<bool, String> {
    let _ = state
        .connectors
        .delete_email_draft(&account_id, &conversation_id)
        .await;
    state
        .db
        .delete_empty_compose_conversation(&account_id, &conversation_id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn email_contacts(
    state: State<'_, AppState>,
    account_id: String,
    query: String,
) -> Result<Vec<crate::models::EmailContact>, String> {
    let db = state.db.clone();
    tauri::async_runtime::spawn_blocking(move || {
        db.email_contacts(&account_id, &query, 10)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

const COMPOSE_DRAFTS_FILE: &str = "compose-drafts.enc";
const COMPOSE_DRAFTS_PURPOSE: &str = "compose-drafts";
const COMPOSE_DRAFTS_LIMIT: usize = 16 * 1024 * 1024;

/// A file that cannot be read, or a keyring that cannot be reached, is a plain error worth
/// retrying. `drafts_damaged:` means the bytes themselves are bad and never will open.
fn read_compose_drafts(data_dir: &Path) -> Result<Option<String>, String> {
    let path = data_dir.join(COMPOSE_DRAFTS_FILE);
    if !path.is_file() {
        return Ok(None);
    }
    let sealed = fs::read(&path).map_err(|e| format!("could not read the saved drafts: {e}"))?;
    crate::crypto::subkey(COMPOSE_DRAFTS_PURPOSE)?;
    let plain = crate::crypto::open(COMPOSE_DRAFTS_PURPOSE, &sealed)
        .map_err(|e| format!("drafts_damaged: {e}"))?;
    String::from_utf8(plain.to_vec())
        .map(Some)
        .map_err(|_| "drafts_damaged: the saved drafts are not readable text".into())
}

/// Keep a damaged drafts file under another name, so that saving can go on and nothing is lost.
/// Returns the new name, or nothing when there was no file.
fn set_aside_drafts(data_dir: &Path) -> Result<String, String> {
    let path = data_dir.join(COMPOSE_DRAFTS_FILE);
    if !path.is_file() {
        return Ok(String::new());
    }
    let stamp = chrono::Utc::now().format("%Y%m%d%H%M%S%3f");
    let name = format!("{COMPOSE_DRAFTS_FILE}.damaged-{stamp}");
    fs::rename(&path, data_dir.join(&name))
        .map_err(|e| format!("could not set the damaged drafts aside: {e}"))?;
    Ok(name)
}

#[tauri::command]
pub async fn set_aside_compose_drafts(state: State<'_, AppState>) -> Result<String, String> {
    let data_dir = state.db.data_dir().to_path_buf();
    tauri::async_runtime::spawn_blocking(move || set_aside_drafts(&data_dir))
        .await
        .map_err(|e| e.to_string())?
}

fn write_compose_drafts(data_dir: &Path, json: &str) -> Result<(), String> {
    if json.len() > COMPOSE_DRAFTS_LIMIT {
        return Err("The drafts are too large to save".into());
    }
    // One writer at a time: the atomic replace uses one temporary name per file.
    static WRITING: parking_lot::Mutex<()> = parking_lot::Mutex::new(());
    let _writing = WRITING.lock();
    crate::crypto::seal_file(
        &data_dir.join(COMPOSE_DRAFTS_FILE),
        COMPOSE_DRAFTS_PURPOSE,
        json.as_bytes(),
    )
}

/// Unsent compose drafts, sealed like the rest of the app's data.
#[tauri::command]
pub async fn load_compose_drafts(state: State<'_, AppState>) -> Result<Option<String>, String> {
    let data_dir = state.db.data_dir().to_path_buf();
    tauri::async_runtime::spawn_blocking(move || read_compose_drafts(&data_dir))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn save_compose_drafts(state: State<'_, AppState>, json: String) -> Result<(), String> {
    let data_dir = state.db.data_dir().to_path_buf();
    tauri::async_runtime::spawn_blocking(move || write_compose_drafts(&data_dir, &json))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn get_email_account_settings(
    state: State<'_, AppState>,
    account_id: String,
) -> Result<crate::models::EmailAccountSettings, String> {
    state.connectors.get_email_account_settings(&account_id)
}

#[tauri::command]
pub async fn set_email_account_settings(
    state: State<'_, AppState>,
    account_id: String,
    settings: crate::models::EmailAccountSettings,
) -> Result<(), String> {
    state
        .connectors
        .set_email_account_settings(&account_id, settings)
}

#[tauri::command]
pub async fn respond_email_invite(
    state: State<'_, AppState>,
    conversation_id: String,
    message_id: String,
    response: String,
) -> Result<(), String> {
    state
        .connectors
        .respond_email_invite(&conversation_id, &message_id, &response)
        .await
}

#[tauri::command]
pub async fn unsubscribe_email(
    state: State<'_, AppState>,
    conversation_id: String,
    message_id: String,
) -> Result<crate::models::UnsubscribeOutcome, String> {
    state
        .connectors
        .unsubscribe_email(&conversation_id, &message_id)
        .await
}

/// React to, edit or delete messages of one chat. Returns one outcome per message id.
#[tauri::command]
pub async fn apply_message_op(
    state: State<'_, AppState>,
    conversation_id: String,
    message_ids: Vec<String>,
    op: crate::connectors::MessageOp,
) -> Result<Vec<crate::connectors::MessageOpResult>, String> {
    state
        .connectors
        .apply_message_op(&conversation_id, &message_ids, op)
        .await
}

/// Translate messages of one chat into `target` (a language code) with the user's OpenRouter model.
#[tauri::command]
pub async fn translate_text(
    state: State<'_, AppState>,
    conversation_id: String,
    message_ids: Vec<String>,
    target: String,
) -> Result<Vec<crate::translate::Translation>, crate::translate::TranslateError> {
    use crate::translate::{translate, TranslateError, Translation};
    let cfg = state.config.get().ai;
    if cfg.openrouter_api_key.trim().is_empty() {
        return Err(TranslateError::NotConfigured);
    }
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(45))
        .build()
        .map_err(|e| TranslateError::Failed {
            message: e.to_string(),
        })?;
    let one = |message_id: String| {
        let (db, client, cfg, conversation_id, target) =
            (&state.db, &client, &cfg, &conversation_id, &target);
        async move {
            let text = db
                .get_message(conversation_id, &message_id)
                .map(|m| m.body)
                .unwrap_or_default();
            let outcome = if text.trim().is_empty() {
                Err("Nothing to translate".to_string())
            } else {
                translate(client, cfg, &text, target)
                    .await
                    .map_err(|e| match e {
                        TranslateError::NotConfigured => "Translation is not set up".to_string(),
                        TranslateError::Failed { message } => message,
                    })
            };
            Translation {
                message_id,
                text: outcome.as_ref().ok().cloned(),
                error: outcome.err(),
            }
        }
    };
    Ok(futures_util::future::join_all(message_ids.into_iter().map(one)).await)
}

#[tauri::command]
pub async fn retry_message(
    state: State<'_, AppState>,
    account_id: String,
    conversation_id: String,
    message_id: String,
    resend_uncertain: Option<bool>,
) -> Result<Message, String> {
    state
        .connectors
        .retry_message(
            &account_id,
            &conversation_id,
            &message_id,
            resend_uncertain.unwrap_or(false),
        )
        .await
}

#[tauri::command]
pub async fn send_attachment(
    state: State<'_, AppState>,
    account_id: String,
    conversation_id: String,
    kind: String,
    caption: Option<String>,
    filename: Option<String>,
    mime: Option<String>,
    data_base64: Option<String>,
    latitude: Option<f64>,
    longitude: Option<f64>,
    question: Option<String>,
    options: Option<Vec<String>>,
    max_answer: Option<i32>,
    reply_to_message_id: Option<String>,
) -> Result<Message, String> {
    state
        .connectors
        .send_attachment(
            &account_id,
            &conversation_id,
            &kind,
            caption.as_deref(),
            filename.as_deref(),
            mime.as_deref(),
            data_base64.as_deref(),
            latitude,
            longitude,
            question.as_deref(),
            options.unwrap_or_default(),
            max_answer,
            reply_to_message_id.as_deref(),
            None,
            false,
        )
        .await
}

#[tauri::command(async)]
pub fn mark_read(
    state: State<'_, AppState>,
    conversation_id: String,
    send_remote: Option<bool>,
) -> Result<(), String> {
    let conv = state
        .db
        .get_conversation(&conversation_id)
        .map_err(|e| e.to_string())?;
    let account = state
        .db
        .get_account(&conv.account_id)
        .map_err(|e| e.to_string())?;
    state
        .db
        .mark_conversation_read(&conversation_id)
        .map_err(|e| e.to_string())?;
    let remote = send_remote.unwrap_or_else(|| notifications::should_send_receipt(&account, &conv));
    if remote || account.connector_id == "email" {
        let _ = state
            .connectors
            .mark_read_remote(&conv.account_id, &conversation_id);
    }
    Ok(())
}

#[tauri::command]
pub fn mark_unread(state: State<'_, AppState>, conversation_id: String) -> Result<(), String> {
    let conv = state.db.get_conversation(&conversation_id).map_err(|e| e.to_string())?;
    let account = state.db.get_account(&conv.account_id).map_err(|e| e.to_string())?;
    if account.connector_id == "email" {
        return state.connectors.mark_mail_unread(&conv.account_id, conv.remote_id);
    }
    state
        .db
        .mark_unread(&conversation_id)
        .map_err(|e| e.to_string())
}

#[tauri::command(async)]
pub fn update_conversation(
    state: State<'_, AppState>,
    conversation_id: String,
    patch: ConversationPatch,
) -> Result<Conversation, String> {
    state
        .db
        .patch_conversation(&conversation_id, &patch)
        .map_err(|e| e.to_string())
}

/// Give a chat a background of its own in this app: two colours, a picture, or both. `picture` is
/// a new one (base64), `keep_picture` leaves the current one. No colour and no picture brings the
/// network's own look back.
#[tauri::command(async)]
pub fn set_chat_background(
    state: State<'_, AppState>,
    conversation_id: String,
    color: String,
    end: String,
    picture: Option<String>,
    keep_picture: bool,
) -> Result<Conversation, String> {
    let is_color = |c: &str| c.len() == 7 && c.starts_with('#') && c[1..].bytes().all(|b| b.is_ascii_hexdigit());
    if ![&color, &end].iter().all(|c| c.is_empty() || is_color(c)) {
        return Err("That is not a colour".into());
    }
    let data_dir = state.db.data_dir();
    let conv = state.db.get_conversation(&conversation_id).map_err(|e| e.to_string())?;
    let old = conv.metadata["background"]["picture"].as_str().unwrap_or_default().to_string();
    let path = match picture {
        Some(data) => {
            use base64::Engine as _;
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(data)
                .map_err(|e| e.to_string())?;
            crate::media_store::store_background(data_dir, &conv.account_id, &bytes)?
                .to_string_lossy()
                .into_owned()
        }
        None if keep_picture => old.clone(),
        None => String::new(),
    };
    // A merge ignores null, so false is what takes a background off.
    let background = if color.is_empty() && path.is_empty() {
        serde_json::Value::Bool(false)
    } else {
        serde_json::json!({ "color": color, "end": end, "picture": path })
    };
    let saved = state
        .db
        .merge_conversation_metadata(
            &conv.account_id,
            &conv.remote_id,
            &serde_json::json!({ "background": background }),
        )
        .map_err(|e| e.to_string())?
        .ok_or("This chat is gone")?;
    if !old.is_empty() && old != path {
        crate::media_store::drop_background(data_dir, &old);
    }
    Ok(saved)
}

/// The page holds something a rebuild would lose (a login, a recording, files not sent yet), so
/// the hidden window stays loaded for now.
#[tauri::command]
pub fn hold_window(hold: bool) {
    crate::main_window::hold(hold);
}

#[tauri::command(async)]
pub fn list_contacts(
    state: State<'_, AppState>,
    account_id: String,
) -> Result<Vec<Contact>, String> {
    state
        .db
        .list_contacts(&account_id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn start_conversation(
    state: State<'_, AppState>,
    account_id: String,
    remote_id: String,
    title: String,
) -> Result<Conversation, String> {
    state
        .connectors
        .start_conversation(&account_id, &remote_id, &title)
}

/// Ask the connector whether a typed number is on WhatsApp. Returns once the request is queued;
/// the answer arrives as a `number.checked` event with the same `request_id`.
#[tauri::command]
pub fn check_whatsapp_number(
    state: State<'_, AppState>,
    account_id: String,
    phone: String,
    request_id: String,
) -> Result<(), String> {
    state
        .connectors
        .check_number(&account_id, &phone, &request_id)
}

#[tauri::command]
pub fn create_group(
    state: State<'_, AppState>,
    account_id: String,
    title: String,
    participants: Vec<String>,
) -> Result<(), String> {
    state
        .connectors
        .create_group(&account_id, &title, participants)
}

/// Download one message's media into the app cache. `auto` marks a download nobody asked for
/// (a thread rendering); it is skipped unless the chat/account auto-download setting allows
/// the kind. Returns whether a download was requested.
#[tauri::command(async)]
pub fn download_message_media(
    state: State<'_, AppState>,
    account_id: String,
    conversation_id: String,
    message_id: String,
    auto: Option<bool>,
) -> Result<bool, String> {
    state.connectors.download_message_media(
        &account_id,
        &conversation_id,
        &message_id,
        auto.unwrap_or(false),
    )
}

/// Read or act on a shared post; the result arrives as a `media.social` event.
#[tauri::command]
pub fn media_social(
    state: State<'_, AppState>,
    account_id: String,
    conversation_id: String,
    message_id: String,
    op: serde_json::Value,
    request_id: String,
) -> Result<(), String> {
    state.connectors.media_social(
        &account_id,
        &conversation_id,
        &message_id,
        op,
        &request_id,
    )
}

#[tauri::command]
pub fn download_status_media(
    state: State<'_, AppState>,
    account_id: String,
    message_id: String,
) -> Result<(), String> {
    state
        .connectors
        .download_status_media(&account_id, &message_id)
}

/// Title, description and image of the page behind a link. `None` when link previews are off
/// in Privacy settings, or the page has nothing to show.
#[tauri::command]
pub async fn get_link_preview(
    state: State<'_, AppState>,
    url: String,
) -> Result<Option<crate::link_preview::LinkPreview>, String> {
    if !state.config.get().privacy.link_previews {
        return Ok(None);
    }
    crate::link_preview::link_preview(state.db.data_dir(), &url).await
}

/// Base URL of the loopback page host that gives a YouTube or Vimeo player a normal http
/// origin. Started on the first video play.
#[tauri::command]
pub async fn get_embed_host() -> Result<String, String> {
    crate::link_preview::embed_host().await
}

/// Path of a small map image for a shared location. `None` when map images are off in
/// Privacy settings, or the tiles could not be fetched.
#[tauri::command]
pub async fn get_map_tile(
    state: State<'_, AppState>,
    lat: f64,
    lng: f64,
) -> Result<Option<String>, String> {
    if !state.config.get().privacy.map_tiles {
        return Ok(None);
    }
    crate::link_preview::map_tile(state.db.data_dir(), lat, lng).await
}

/// Read a file the person dropped onto the window (native drag-drop hands over paths, not bytes).
/// Returns standard base64. Refuses non-files and anything over 100 MB.
#[tauri::command]
pub async fn read_dropped_file(path: String) -> Result<String, String> {
    use base64::Engine as _;
    const MAX: u64 = 100 * 1024 * 1024;
    let meta = tokio::fs::metadata(&path).await.map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("not a file".into());
    }
    if meta.len() > MAX {
        return Err("file is larger than 100 MB".into());
    }
    let bytes = tokio::fs::read(&path).await.map_err(|e| e.to_string())?;
    Ok(base64::engine::general_purpose::STANDARD.encode(bytes))
}

/// The picture or files on the clipboard, for a paste. Empty when it holds text.
#[tauri::command]
pub async fn read_pasted_files(app: AppHandle) -> Result<Vec<crate::clipboard::PastedFile>, String> {
    crate::clipboard::pasted_files(app).await
}

/// Validate a media/preview path (cache or legacy Documents folder) and mark it as used.
#[tauri::command(async)]
pub fn read_message_media(state: State<'_, AppState>, path: String) -> Result<String, String> {
    let data_dir = state.db.data_dir();
    let file = crate::media_store::validated_media_path(
        std::path::Path::new(&path),
        &crate::media_store::media_read_roots(data_dir),
    )?;
    if crate::media_store::is_in_cache(&file, data_dir) {
        crate::media_store::touch_if_stale(&file);
    }
    Ok(file.to_string_lossy().into_owned())
}

/// Put a downloaded media file on the system clipboard (image data + file reference for
/// images, a file reference otherwise) so it pastes into other apps. The path must be inside
/// the media cache or the legacy Documents root. The file reference points at a staged link
/// named like `Work-Mum-261112-1325.jpg` (documents keep `filename`), built from `kind`,
/// `filename`, the account and chat names and the message `timestamp` (RFC 3339). Never decodes
/// or keeps anything beyond the call.
#[tauri::command]
pub async fn copy_media_to_clipboard(
    state: State<'_, AppState>,
    path: String,
    kind: Option<String>,
    filename: Option<String>,
    timestamp: Option<String>,
    account_name: Option<String>,
    chat_name: Option<String>,
) -> Result<crate::clipboard::CopyKind, String> {
    let data_dir = state.db.data_dir().to_path_buf();
    let roots = crate::media_store::media_read_roots(&data_dir);
    let stage = crate::media_store::clipboard_stage_dir(&data_dir);
    let hint = crate::media_store::MediaNameHint {
        kind,
        filename,
        timestamp,
        account_name,
        chat_name,
    };
    tauri::async_runtime::spawn_blocking(move || {
        crate::clipboard::copy_media_file(std::path::Path::new(&path), &roots, &stage, &hint)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Copy a downloaded file into the user's save folder (or where the native dialog says when
/// "ask each time" is on) and return the path written. Never overwrites: a name clash becomes
/// `name (1).ext`. `None` means the user cancelled the dialog. The caller downloads first.
#[tauri::command]
pub async fn save_media_file(
    app: AppHandle,
    state: State<'_, AppState>,
    source_path: String,
    suggested_name: Option<String>,
    kind: Option<String>,
    timestamp: Option<String>,
    account_name: Option<String>,
    chat_name: Option<String>,
) -> Result<Option<String>, String> {
    let data_dir = state.db.data_dir().to_path_buf();
    let source = crate::media_store::validated_media_path(
        std::path::Path::new(&source_path),
        &crate::media_store::media_read_roots(&data_dir),
    )?;
    let cfg = state.config.get().media;
    let email_accounts: Vec<String> = state
        .db
        .list_accounts()
        .map_err(|e| e.to_string())?
        .into_iter()
        .filter(|a| a.connector_id == "email")
        .map(|a| a.id)
        .collect();
    let from_mail = crate::media_store::is_cached_for(&data_dir, &email_accounts, &source);
    let name = crate::media_store::sanitize_file_name(&crate::media_store::display_name(
        &crate::media_store::MediaNameHint {
            kind,
            filename: suggested_name,
            timestamp,
            account_name,
            chat_name,
        },
        &source,
    ));
    save_to_folder(app, cfg, name, move |dir, file_name| {
        let written = crate::media_store::copy_without_overwrite(&source, dir, file_name)?;
        if from_mail {
            crate::media_store::mark_from_internet(&written);
        }
        Ok(written)
    })
    .await
}

/// Save a mail attachment held by the frontend (one not in the media cache), under the same
/// name rules as `save_media_file`.
#[tauri::command]
pub async fn save_attachment_data(
    app: AppHandle,
    state: State<'_, AppState>,
    data_base64: String,
    filename: String,
) -> Result<Option<String>, String> {
    let cfg = state.config.get().media;
    let bytes = crate::crypto::decode_base64(&data_base64)?;
    let name = crate::media_store::sanitize_file_name(&filename);
    save_to_folder(app, cfg, name, move |dir, file_name| {
        let written = crate::media_store::write_without_overwrite(&bytes, dir, file_name)?;
        crate::media_store::mark_from_internet(&written);
        Ok(written)
    })
    .await
}

/// Pick the destination (asking when the person wants to be asked) and run `write` there.
async fn save_to_folder(
    app: AppHandle,
    cfg: crate::config::MediaConfig,
    name: String,
    write: impl FnOnce(&Path, &str) -> std::io::Result<std::path::PathBuf> + Send + 'static,
) -> Result<Option<String>, String> {
    let mut dir = crate::media_store::resolve_save_dir(cfg.save_dir.as_deref());
    let mut file_name = name;
    if cfg.ask_each_time {
        let start_dir = dir.clone();
        let dialog_app = app.clone();
        let wanted = file_name.clone();
        let picked = tauri::async_runtime::spawn_blocking(move || {
            let mut builder = dialog_app.dialog().file().set_file_name(&wanted);
            if start_dir.is_dir() {
                builder = builder.set_directory(&start_dir);
            }
            builder.blocking_save_file()
        })
        .await
        .map_err(|e| e.to_string())?;
        let Some(picked) = picked else {
            return Ok(None);
        };
        let chosen = picked.into_path().map_err(|e| e.to_string())?;
        let parent = chosen
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .ok_or("Choose a file name inside a folder")?
            .to_path_buf();
        file_name = chosen
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&file_name)
            .to_string();
        dir = parent;
    } else if !dir.is_absolute() {
        return Err("The save folder is not an absolute path. Choose it again in Settings.".into());
    }
    let written = tauri::async_runtime::spawn_blocking(move || {
        write(&dir, &file_name)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| format!("Could not save the file: {e}"))?;
    Ok(Some(written.to_string_lossy().into_owned()))
}

/// Show a saved file selected in the OS file manager.
#[tauri::command]
pub async fn reveal_in_file_manager(path: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        crate::media_store::reveal_in_file_manager(std::path::Path::new(&path))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[derive(serde::Serialize)]
pub struct MediaCacheInfo {
    pub bytes: u64,
    pub files: u64,
    /// Where explicit saves go right now (configured folder or `<Documents>/shuttle`).
    pub save_dir: String,
}

#[tauri::command]
pub async fn media_cache_info(state: State<'_, AppState>) -> Result<MediaCacheInfo, String> {
    let data_dir = state.db.data_dir().to_path_buf();
    let configured = state.config.get().media.save_dir;
    tauri::async_runtime::spawn_blocking(move || {
        let stats = crate::media_store::cache_stats(&data_dir);
        MediaCacheInfo {
            bytes: stats.bytes,
            files: stats.files,
            save_dir: crate::media_store::resolve_save_dir(configured.as_deref())
                .to_string_lossy()
                .into_owned(),
        }
    })
    .await
    .map_err(|e| e.to_string())
}

#[derive(serde::Serialize)]
pub struct MediaPurgeResult {
    pub files: u64,
    pub bytes: u64,
}

/// Delete every downloaded file from the cache now (saved files are never touched). Messages
/// keep their thumbnail and can download again.
#[tauri::command]
pub async fn clear_media_cache(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<MediaPurgeResult, String> {
    let db = state.db.clone();
    purge_media_cache(&app, db, None).await
}

/// Purge cached downloads idle for `keep` (everything when `None`), reset the affected
/// messages' `media_path` through the database, and tell the UI.
async fn purge_media_cache(
    app: &AppHandle,
    db: Arc<Database>,
    keep: Option<Duration>,
) -> Result<MediaPurgeResult, String> {
    let data_dir = db.data_dir().to_path_buf();
    let purged = tauri::async_runtime::spawn_blocking(move || {
        let purged = crate::media_store::purge_cache(&data_dir, keep, std::time::SystemTime::now());
        let paths: std::collections::HashSet<String> = purged
            .media_files
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        let affected = db.clear_media_paths(&paths).unwrap_or_default();
        (purged, affected)
    })
    .await
    .map_err(|e| e.to_string())?;
    let (purged, affected) = purged;
    if !affected.is_empty() {
        let _ = app.emit(
            "shuttle-event",
            AppEvent {
                kind: "media.purged".into(),
                payload: serde_json::json!({
                    "accounts": affected.iter().map(|(a, _)| a).collect::<Vec<_>>(),
                }),
            },
        );
    }
    Ok(MediaPurgeResult {
        files: purged.files,
        bytes: purged.bytes,
    })
}

/// Startup pass (after a short delay so launch stays fast), then about once a day.
fn spawn_media_cleanup_loop(app: AppHandle, db: Arc<Database>, config: Arc<ConfigStore>) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(45)).await;
        let mut interval = tokio::time::interval(Duration::from_secs(24 * 60 * 60));
        loop {
            interval.tick().await;
            let Some(days) = config.get().media.keep_days else {
                continue; // keep forever
            };
            let keep = Duration::from_secs(u64::from(days.max(1)) * 86_400);
            if let Err(e) = purge_media_cache(&app, db.clone(), Some(keep)).await {
                tracing::warn!("media cache cleanup failed: {e}");
            }
        }
    });
}

#[tauri::command(async)]
pub fn fetch_conversation_avatar(
    state: State<'_, AppState>,
    account_id: String,
    conversation_id: String,
) -> Result<(), String> {
    state
        .connectors
        .fetch_conversation_avatar(&account_id, &conversation_id)
}

#[tauri::command(async)]
pub fn sync_conversation(
    state: State<'_, AppState>,
    account_id: String,
    conversation_id: String,
) -> Result<(), String> {
    state
        .connectors
        .sync_conversation(&account_id, &conversation_id)
}

#[tauri::command(async)]
pub fn search_conversations(
    state: State<'_, AppState>,
    query: String,
) -> Result<Vec<Conversation>, String> {
    let started = std::time::Instant::now();
    let result = state.db.search(&query).map_err(|e| e.to_string());
    state.telemetry.time("search_chats", started);
    if result.is_ok() && !query.is_empty() {
        state.telemetry.track("search_used", serde_json::Map::new());
    }
    result
}

/// Find messages inside one chat.
#[tauri::command]
pub async fn search_messages(
    state: State<'_, AppState>,
    query: String,
    conversation_id: String,
) -> Result<Vec<SearchMessageHit>, String> {
    let started = std::time::Instant::now();
    let has_query = !query.trim().is_empty();
    let db = state.db.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        db.search_chat(&query, &conversation_id).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?;
    state.telemetry.time("search_messages", started);
    if result.is_ok() && has_query {
        state.telemetry.track("search_used", serde_json::Map::new());
    }
    result
}

/// Mail servers are asked only after typing has paused this long.
const MAIL_SEARCH_PAUSE: std::time::Duration = std::time::Duration::from_millis(500);

/// Search the inboxes of `account_ids` (all when `None`). Results go to `on_event` as they are
/// found; the call returns when nothing more will come. A newer search ends this one.
#[tauri::command]
pub async fn search_inbox(
    state: State<'_, AppState>,
    query: String,
    account_ids: Option<Vec<String>>,
    on_event: tauri::ipc::Channel<SearchEvent>,
) -> Result<(), String> {
    use std::sync::atomic::Ordering;
    let latest = state.inbox_search.clone();
    let id = latest.fetch_add(1, Ordering::SeqCst) + 1;
    if query.trim().is_empty() {
        return Ok(());
    }
    let wanted = move || latest.load(Ordering::SeqCst) == id;
    // Read the stored messages of `accounts`, sending what matches while it is still wanted.
    let read = |accounts: Option<Vec<String>>| {
        let (db, query, wanted, on_event) = (state.db.clone(), query.clone(), wanted.clone(), on_event.clone());
        async move {
            tauri::async_runtime::spawn_blocking(move || {
                db.search_inboxes(&query, accounts.as_deref(), &mut |found| {
                    wanted() && on_event.send(SearchEvent::Found(found)).is_ok() && wanted()
                })
                .map_err(|e| e.to_string())
            })
            .await
            .map_err(|e| e.to_string())?
        }
    };

    let started = std::time::Instant::now();
    read(account_ids.clone()).await?;
    if !wanted() {
        return Ok(());
    }
    state.telemetry.time("search_messages", started);
    state.telemetry.track("search_used", serde_json::Map::new());

    let mail = state.connectors.searchable_mail_accounts(account_ids.as_deref());
    let _ = on_event.send(SearchEvent::LocalDone { mail: !mail.is_empty() });
    if mail.is_empty() {
        return Ok(());
    }
    tokio::time::sleep(MAIL_SEARCH_PAUSE).await;
    if !wanted() {
        return Ok(());
    }
    // Each mail account shows as soon as its own server has answered.
    let searches = mail.into_iter().map(|account| {
        let (read, wanted, query, connectors) = (&read, &wanted, &query, &state.connectors);
        async move {
            if connectors.search_mail_server(&account, query).await && wanted() {
                read(Some(vec![account])).await?;
            }
            Ok::<_, String>(())
        }
    });
    futures_util::future::try_join_all(searches).await.map(|_| ())
}

/// The search box was closed or cleared: stop the search that is still running.
#[tauri::command]
pub fn stop_inbox_search(state: State<'_, AppState>) {
    state.inbox_search.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
}

#[tauri::command]
pub fn star_message(
    state: State<'_, AppState>,
    message_id: String,
    starred: bool,
) -> Result<Message, String> {
    state
        .db
        .set_message_starred(&message_id, starred)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn pin_message(
    state: State<'_, AppState>,
    message_id: String,
    pinned: bool,
) -> Result<Message, String> {
    state
        .db
        .set_message_pinned(&message_id, pinned)
        .map_err(|e| e.to_string())
}

#[tauri::command(async)]
pub fn fetch_contact_profile(
    state: State<'_, AppState>,
    account_id: String,
    conversation_id: String,
) -> Result<ContactProfileBundle, String> {
    let conv = state
        .db
        .get_conversation(&conversation_id)
        .map_err(|e| e.to_string())?;
    let profile = conv
        .metadata
        .get("contact_profile")
        .and_then(|v| serde_json::from_value::<ContactProfile>(v.clone()).ok())
        .unwrap_or_default();
    let _ = state
        .connectors
        .fetch_contact_profile(&account_id, &conversation_id);
    Ok(ContactProfileBundle {
        profile,
        media: state
            .db
            .list_messages_by_kind(&conversation_id, "media", 40)
            .map_err(|e| e.to_string())?,
        docs: state
            .db
            .list_messages_by_kind(&conversation_id, "docs", 40)
            .map_err(|e| e.to_string())?,
        links: state
            .db
            .list_messages_by_kind(&conversation_id, "links", 40)
            .map_err(|e| e.to_string())?,
        starred: state
            .db
            .list_messages_by_kind(&conversation_id, "starred", 40)
            .map_err(|e| e.to_string())?,
    })
}

/// A group member's direct chat on the same account, or their contact entry when there is no
/// chat. Nothing is created.
#[tauri::command]
pub fn sender_contact(
    state: State<'_, AppState>,
    account_id: String,
    sender_id: String,
) -> Result<SenderContact, String> {
    state
        .db
        .sender_contact(&account_id, &sender_id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn start_call(
    state: State<'_, AppState>,
    account_id: String,
    conversation_id: String,
    mode: String,
    share_screen: Option<bool>,
) -> Result<CallState, String> {
    state.connectors.start_call(
        &account_id,
        &conversation_id,
        &mode,
        share_screen.unwrap_or(false),
    )
}

#[tauri::command]
pub fn accept_call(
    state: State<'_, AppState>,
    account_id: String,
    call_id: String,
) -> Result<(), String> {
    state.connectors.accept_call(&account_id, &call_id)
}

#[tauri::command]
pub fn reject_call(
    state: State<'_, AppState>,
    account_id: String,
    call_id: String,
) -> Result<(), String> {
    state.connectors.reject_call(&account_id, &call_id)
}

#[tauri::command]
pub fn hangup_call(
    state: State<'_, AppState>,
    account_id: String,
    call_id: String,
) -> Result<(), String> {
    state.connectors.hangup_call(&account_id, &call_id)
}

#[tauri::command]
pub fn set_call_muted(
    state: State<'_, AppState>,
    account_id: String,
    call_id: String,
    muted: bool,
) -> Result<(), String> {
    state.connectors.set_call_muted(&account_id, &call_id, muted)
}

#[tauri::command]
pub fn set_call_video(
    state: State<'_, AppState>,
    account_id: String,
    call_id: String,
    action: String,
) -> Result<(), String> {
    state.connectors.set_call_video(&account_id, &call_id, &action)
}

#[tauri::command]
pub fn set_call_screen_share(
    state: State<'_, AppState>,
    account_id: String,
    call_id: String,
    active: bool,
) -> Result<(), String> {
    state.connectors.set_call_screen_share(&account_id, &call_id, active)
}

#[tauri::command(async)]
pub fn unread_by_account(
    state: State<'_, AppState>,
) -> Result<std::collections::HashMap<String, i64>, String> {
    state.db.unread_by_account().map_err(|e| e.to_string())
}

#[tauri::command(async)]
pub fn total_unread(state: State<'_, AppState>) -> Result<i64, String> {
    state.db.total_unread().map_err(|e| e.to_string())
}

/// The call in progress, so a window rebuilt from the tray puts its call panel back.
#[tauri::command]
pub fn current_call() -> Option<CallState> {
    crate::main_window::current_call()
}

/// Live performance settings, read by the main-window lifecycle as it hides and rebuilds.
pub fn performance_config<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
) -> crate::config::PerformanceConfig {
    app.try_state::<AppState>()
        .map(|state| state.config.get().performance)
        .unwrap_or_default()
}

/// Logging in again keeps the shared mailbox already set unless the form says otherwise, so the
/// sign-in asks for its permissions. An empty one means the person removed it.
fn carry_shared_mailbox(incoming: &mut serde_json::Value, stored: &serde_json::Value) {
    let Some(map) = incoming.as_object_mut() else {
        return;
    };
    match map.get("shared_mailbox") {
        None => {
            if let Some(kept) = stored["shared_mailbox"].as_str() {
                map.insert("shared_mailbox".into(), kept.into());
            }
        }
        Some(value) if value.as_str().is_some_and(|v| v.trim().is_empty()) => {
            map.remove("shared_mailbox");
        }
        Some(_) => {}
    }
}

/// The shared mailbox a Microsoft account is set to open, for the log-in-again form.
#[tauri::command]
pub async fn get_email_shared_mailbox(
    state: State<'_, AppState>,
    account_id: String,
) -> Result<Option<String>, String> {
    let secrets = crate::secrets::load(state.connectors.data_dir(), &account_id);
    Ok(secrets["shared_mailbox"].as_str().map(str::to_string))
}

#[tauri::command]
pub async fn connect_account(
    app: AppHandle,
    state: State<'_, AppState>,
    account_id: String,
    credentials: Option<serde_json::Value>,
) -> Result<String, String> {
    let account = state
        .db
        .get_account(&account_id)
        .map_err(|e| e.to_string())?;
    if account.disabled {
        return Err("Account is disabled".into());
    }

    let mut incoming = credentials.unwrap_or(serde_json::json!({}));
    let mail_provider = if account.connector_id == "email" {
        incoming
            .get("provider")
            .and_then(|v| v.as_str())
            .map(str::to_string)
    } else {
        None
    };
    // "Log in again" applies to this start only; stored, it would force a new login every time.
    let fresh_login = incoming
        .as_object_mut()
        .and_then(|o| o.remove("fresh_login"));
    if account.connector_id == "email" && incoming.get("provider").is_some() {
        if incoming["provider"] == "graph" {
            let stored = crate::secrets::load(state.connectors.data_dir(), &account_id);
            carry_shared_mailbox(&mut incoming, &stored);
        }
        if matches!(incoming["provider"].as_str(), Some("gmail" | "graph")) {
            crate::email_auth::authorize(app, &mut incoming).await?;
            // Setup may have been cancelled while the browser was open.
            if state
                .db
                .get_account(&account_id)
                .map_err(|e| e.to_string())?
                .disabled
            {
                return Err("Account is disabled".into());
            }
        }
        crate::secrets::replace(state.connectors.data_dir(), &account_id, &incoming)?;
    } else {
        crate::secrets::save(state.connectors.data_dir(), &account_id, &incoming)?;
    }
    let mut merged = crate::secrets::load(state.connectors.data_dir(), &account_id);
    if let (Some(fresh), Some(map)) = (fresh_login, merged.as_object_mut()) {
        map.insert("fresh_login".into(), fresh);
    }
    if let Some(provider) = mail_provider {
        let _ = state
            .db
            .merge_account_metadata(&account_id, &serde_json::json!({ "mail_provider": provider }));
    }

    state
        .db
        .update_account_status(&account_id, AccountStatus::Connecting)
        .map_err(|e| e.to_string())?;

    state
        .connectors
        .start_connector(&account.connector_id, &account_id, merged)
}

#[tauri::command]
pub fn submit_auth(
    state: State<'_, AppState>,
    account_id: String,
    credentials: serde_json::Value,
) -> Result<(), String> {
    crate::secrets::save(state.connectors.data_dir(), &account_id, &credentials)?;
    state.connectors.submit_auth(&account_id, credentials)
}

/// Passes the PIN of an encrypted backup to the connector. Unlike a login it is never stored.
#[tauri::command]
pub fn unlock_history(
    state: State<'_, AppState>,
    account_id: String,
    secret: String,
) -> Result<(), String> {
    state
        .connectors
        .submit_auth(&account_id, serde_json::json!({ "history_secret": secret }))
}

#[tauri::command]
pub fn get_app_config(state: State<'_, AppState>) -> AppConfig {
    state.config.get().public_view()
}

/// Sets or (empty value) removes an API key. `kind` is `openrouter` or `giphy`.
#[tauri::command]
pub fn set_api_key(
    state: State<'_, AppState>,
    kind: String,
    value: String,
) -> Result<AppConfig, String> {
    state.config.set_api_key(&kind, &value)
}

/// The Giphy key for the GIF picker, which searches from the WebView. Kept out of
/// `get_app_config`, so Settings only ever sees the masked hint.
#[tauri::command]
pub fn get_giphy_key(state: State<'_, AppState>) -> String {
    state.config.get().integrations.giphy_api_key
}

fn normalize_email_config(config: &mut AppConfig) -> Result<(), String> {
    if !crate::config::UNDO_SEND_CHOICES.contains(&config.email_undo_send_seconds) {
        return Err("Undo send must be 0, 5, 10, 20 or 30 seconds".into());
    }
    let senders = &mut config.privacy.email_image_senders;
    for sender in senders.iter_mut() {
        *sender = sender.trim().to_lowercase();
    }
    senders.retain(|sender| !sender.is_empty());
    senders.sort();
    senders.dedup();
    Ok(())
}

#[tauri::command]
pub fn save_app_config(
    state: State<'_, AppState>,
    mut config: AppConfig,
) -> Result<AppConfig, String> {
    // Zero days would wipe the whole cache on the next run; one day is the minimum.
    config.media.keep_days = config.media.keep_days.map(|d| d.max(1));
    config.media.save_dir = config
        .media
        .save_dir
        .take()
        .map(|d| d.trim().to_string())
        .filter(|d| !d.is_empty());
    if let Some(dir) = &config.media.save_dir {
        if !std::path::Path::new(dir).is_absolute() {
            return Err("The save folder must be an absolute path".into());
        }
    }
    normalize_email_config(&mut config)?;
    let saved = state.config.save(config)?;
    state.telemetry.apply_consent();
    Ok(saved)
}

#[tauri::command]
pub async fn fetch_tweakcn_theme(theme_id: String) -> Result<String, String> {
    let id = theme_id.trim();
    if id.is_empty() {
        return Err("Theme id is required".into());
    }
    if !id.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err("Invalid theme id".into());
    }
    let url = format!("https://tweakcn.com/r/themes/{id}");
    let resp = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .map_err(|e| format!("Failed to create theme request: {e}"))?
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("Failed to fetch theme: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("Theme not found ({})", resp.status()));
    }
    let body = resp.text().await.map_err(|e| e.to_string())?;
    serde_json::from_str::<serde_json::Value>(&body)
        .map_err(|e| format!("Invalid theme JSON: {e}"))?;
    Ok(body)
}

#[tauri::command]
pub async fn fetch_url_bytes(url: String) -> Result<String, String> {
    // Only allow fetching from known safe CDN hosts (Giphy)
    let is_allowed = url.starts_with("https://media.giphy.com/")
        || url.starts_with("https://media0.giphy.com/")
        || url.starts_with("https://media1.giphy.com/")
        || url.starts_with("https://media2.giphy.com/")
        || url.starts_with("https://media3.giphy.com/")
        || url.starts_with("https://media4.giphy.com/")
        || url.starts_with("https://i.giphy.com/")
        || url.starts_with("https://upload.giphy.com/");
    if !is_allowed {
        tracing::warn!("[fetch_url_bytes] host not allowed: {url}");
        return Err(format!("Host not allowed for fetch_url_bytes: {url}"));
    }
    tracing::info!("[fetch_url_bytes] fetching {url}");
    let resp = reqwest::get(&url).await.map_err(|e| {
        tracing::error!("[fetch_url_bytes] fetch error: {e}");
        format!("Fetch failed: {e}")
    })?;
    let status = resp.status();
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("Read failed: {e}"))?;
    tracing::info!(
        "[fetch_url_bytes] got {} bytes, status={status}",
        bytes.len()
    );
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    Ok(STANDARD.encode(&bytes))
}

#[tauri::command]
pub fn telemetry_track(
    state: State<'_, AppState>,
    event: String,
    props: serde_json::Map<String, serde_json::Value>,
) -> Result<(), String> {
    state.telemetry.track(&event, props);
    Ok(())
}

#[tauri::command]
pub fn telemetry_error(
    state: State<'_, AppState>,
    message: String,
    context: serde_json::Map<String, serde_json::Value>,
) -> Result<(), String> {
    state.telemetry.error(&message, context);
    Ok(())
}

#[tauri::command]
pub fn telemetry_performance(
    state: State<'_, AppState>,
    operation: String,
    props: serde_json::Map<String, serde_json::Value>,
) -> Result<(), String> {
    state.telemetry.track_operation(&operation, props);
    Ok(())
}

#[tauri::command]
pub fn telemetry_installation_id(state: State<'_, AppState>) -> String {
    state
        .db
        .get_app_meta("installation_id")
        .ok()
        .flatten()
        .unwrap_or_default()
}

#[tauri::command]
pub fn telemetry_set_foreground(
    state: State<'_, AppState>,
    foreground: bool,
) -> Result<(), String> {
    state.telemetry.set_foreground(foreground);
    Ok(())
}

#[tauri::command]
pub fn list_workspaces(state: State<'_, AppState>) -> Result<Vec<Workspace>, String> {
    state.db.list_workspaces().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn create_workspace(state: State<'_, AppState>, name: String) -> Result<Workspace, String> {
    state.db.create_workspace(&name).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn rename_workspace(
    state: State<'_, AppState>,
    id: String,
    name: String,
) -> Result<(), String> {
    state
        .db
        .rename_workspace(&id, &name)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn delete_workspace(state: State<'_, AppState>, id: String) -> Result<(), String> {
    state.db.delete_workspace(&id).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn list_priority_groups(state: State<'_, AppState>) -> Result<Vec<PriorityGroup>, String> {
    state.db.list_priority_groups().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn create_priority_group(
    state: State<'_, AppState>,
    name: String,
    color: Option<String>,
) -> Result<PriorityGroup, String> {
    state
        .db
        .create_priority_group(&name, color.as_deref())
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn rename_priority_group(
    state: State<'_, AppState>,
    id: String,
    name: String,
) -> Result<(), String> {
    state
        .db
        .rename_priority_group(&id, &name)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn delete_priority_group(state: State<'_, AppState>, id: String) -> Result<(), String> {
    state
        .db
        .delete_priority_group(&id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn list_todos(
    state: State<'_, AppState>,
    conversation_id: String,
) -> Result<Vec<ChatTodo>, String> {
    state
        .db
        .list_todos(&conversation_id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn add_todo(
    state: State<'_, AppState>,
    conversation_id: String,
    account_id: String,
    body: String,
    due_at: Option<String>,
    message_id: Option<String>,
    message_snippet: Option<String>,
) -> Result<ChatTodo, String> {
    state
        .db
        .add_todo_linked(
            &conversation_id,
            &account_id,
            &body,
            due_at.as_deref(),
            message_id.as_deref(),
            message_snippet.as_deref(),
        )
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn set_todo_done(state: State<'_, AppState>, id: String, done: bool) -> Result<(), String> {
    state.db.set_todo_done(&id, done).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn delete_todo(state: State<'_, AppState>, id: String) -> Result<(), String> {
    state.db.delete_todo(&id).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn list_notes(
    state: State<'_, AppState>,
    conversation_id: String,
) -> Result<Vec<ChatNote>, String> {
    state
        .db
        .list_notes(&conversation_id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn add_note(
    state: State<'_, AppState>,
    conversation_id: String,
    account_id: String,
    body: String,
    message_id: Option<String>,
    message_snippet: Option<String>,
    schedule: Option<NoteSchedule>,
) -> Result<ChatNote, String> {
    state
        .db
        .create_note(
            &conversation_id,
            &account_id,
            &body,
            message_id.as_deref(),
            message_snippet.as_deref(),
            schedule.as_ref(),
        )
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn update_note(
    state: State<'_, AppState>,
    id: String,
    body: Option<String>,
    schedule: Option<NoteSchedule>,
    clear_schedule: Option<bool>,
) -> Result<ChatNote, String> {
    state
        .db
        .update_note(
            &id,
            body.as_deref(),
            schedule.as_ref(),
            clear_schedule.unwrap_or(false),
        )
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn delete_note(state: State<'_, AppState>, id: String) -> Result<(), String> {
    state.db.delete_note(&id).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn list_forward_rules(state: State<'_, AppState>) -> Result<Vec<ForwardRule>, String> {
    state.db.list_forward_rules().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn create_forward_rule(
    state: State<'_, AppState>,
    draft: ForwardRuleDraft,
) -> Result<ForwardRule, String> {
    state
        .db
        .create_forward_rule(&draft)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn update_forward_rule(
    state: State<'_, AppState>,
    id: String,
    patch: ForwardRulePatch,
) -> Result<ForwardRule, String> {
    state
        .db
        .patch_forward_rule(&id, &patch)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn delete_forward_rule(state: State<'_, AppState>, id: String) -> Result<(), String> {
    state.db.delete_forward_rule(&id).map_err(|e| e.to_string())
}

#[tauri::command(async)]
pub fn list_scheduled_messages(
    state: State<'_, AppState>,
    include_sent: Option<bool>,
) -> Result<Vec<ScheduledMessage>, String> {
    state
        .db
        .list_scheduled_messages(include_sent.unwrap_or(false))
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn schedule_message(
    state: State<'_, AppState>,
    draft: ScheduleMessageDraft,
) -> Result<ScheduledMessage, String> {
    state.db.schedule_message(&draft).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn delete_scheduled_message(state: State<'_, AppState>, id: String) -> Result<(), String> {
    state
        .db
        .delete_scheduled_message(&id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn update_scheduled_message(
    state: State<'_, AppState>,
    id: String,
    body: Option<String>,
    send_at: Option<String>,
) -> Result<ScheduledMessage, String> {
    state
        .db
        .update_scheduled_message(&id, body.as_deref(), send_at.as_deref())
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn export_backup(
    state: State<'_, AppState>,
    path: String,
    password: String,
    include_messages: Option<bool>,
    include_media: Option<bool>,
) -> Result<BackupManifest, String> {
    let includes_messages = include_messages.unwrap_or(true);
    let includes_media = include_media.unwrap_or(false);
    export_backup_bundle(
        state.connectors.data_dir(),
        &path,
        &password,
        includes_messages,
        includes_media,
    )
}

#[tauri::command]
pub fn restore_backup(
    state: State<'_, AppState>,
    path: String,
    password: String,
) -> Result<(), String> {
    restore_backup_bundle(state.connectors.data_dir(), &path, &password)?;
    // The staged restore is put in place at the next start, before any store opens. Stop the
    // sidecars now, so none keeps writing to state the restore replaces or still holds one of
    // its files when the restart applies it (Windows cannot replace an open file).
    state.connectors.shutdown_all();
    Ok(())
}

#[tauri::command]
pub fn restart_app(app: AppHandle) -> Result<(), String> {
    app.request_restart();
    Ok(())
}

#[tauri::command]
pub fn open_external(app: AppHandle, url: String) -> Result<(), String> {
    app.opener()
        .open_url(&url, None::<&str>)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn open_devtools(app: AppHandle) {
    #[cfg(debug_assertions)]
    if let Some(win) = app.get_webview_window("main") {
        win.open_devtools();
    }
    let _ = app;
}

/// Forward messages of one chat to chats on any account: each source message is sent again as
/// itself (text, or media with its caption). With `send_at` the forward is scheduled instead.
#[tauri::command]
pub async fn forward_messages(
    state: State<'_, AppState>,
    source_conversation_id: String,
    message_ids: Vec<String>,
    targets: Vec<crate::connectors::ForwardTarget>,
    send_at: Option<String>,
) -> Result<Vec<crate::connectors::ForwardResult>, String> {
    state
        .connectors
        .forward_messages(
            &source_conversation_id,
            &message_ids,
            &targets,
            send_at.as_deref(),
        )
        .await
}

pub fn spawn_event_forwarder(app: AppHandle, connectors: Arc<ConnectorManager>) {
    let mut rx = connectors.subscribe();
    tauri::async_runtime::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(event) => {
                    crate::main_window::note_event(&app, &event);
                    crate::web_login::note_event(&app, &event);
                    let _ = app.emit("shuttle-event", &event);
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(_) => break,
            }
        }
    });
}

/// The one place note timers and alarms fire: poll for due notes, notify, mark fired, tell the UI.
fn spawn_reminder_loop(app: AppHandle, db: Arc<Database>) {
    tauri::async_runtime::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(20));
        loop {
            interval.tick().await;
            let Ok(due) = db.due_notes() else {
                continue;
            };
            for note in due {
                let title = db
                    .get_conversation(&note.conversation_id)
                    .ok()
                    .map(|c| c.title)
                    .unwrap_or_else(|| "Chat reminder".into());
                let body = if note.body.trim().is_empty() {
                    note.message_snippet
                        .clone()
                        .unwrap_or_else(|| format!("Reminder for {title}"))
                } else {
                    note.body.clone()
                };
                notifications::notify(&title, &body);
                let _ = db.mark_note_fired(&note.id);
                let _ = app.emit(
                    "shuttle-event",
                    AppEvent {
                        kind: "reminder.fired".into(),
                        payload: serde_json::json!({
                            "note_id": note.id,
                            "conversation_id": note.conversation_id,
                            "account_id": note.account_id,
                        }),
                    },
                );
            }
        }
    });
}

fn spawn_scheduled_message_loop(connectors: Arc<ConnectorManager>) {
    tauri::async_runtime::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(20));
        let busy = Arc::default();
        loop {
            interval.tick().await;
            connectors.send_due_scheduled(&busy).await;
        }
    });
}

fn start_calendar(app: AppHandle, data_dir: &Path) -> Arc<CalendarService> {
    // A damaged calendar cache must not keep the messages from opening.
    let store = CalendarStore::open(data_dir).unwrap_or_else(|e| {
        tracing::error!("open calendar database, using a temporary one: {e}");
        CalendarStore::in_memory().expect("Failed to create calendar database")
    });
    let events = app.clone();
    let service = Arc::new(CalendarService::new(
        store,
        Box::new(KeyringCredentials {
            data_dir: data_dir.to_path_buf(),
        }),
        Box::new(move |account_id| {
            let _ = events.emit(
                "shuttle-event",
                AppEvent {
                    kind: "calendar.changed".into(),
                    payload: serde_json::json!({ "calendar_account_id": account_id }),
                },
            );
        }),
    ));
    tauri::async_runtime::spawn(service.clone().run(move || {
        app.get_webview_window("main")
            .and_then(|w| w.is_visible().ok())
            .unwrap_or(false)
    }));
    service
}

/// Fails only when the chat store cannot be opened; nothing on disk is changed or removed then.
pub fn init_state(app: &AppHandle) -> Result<AppState, String> {
    let started_at = std::time::Instant::now();
    let data_dir = dirs::data_dir()
        .unwrap_or_else(|| std::path::PathBuf::from("."))
        .join("shuttle");
    std::fs::create_dir_all(&data_dir).ok();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&data_dir, std::fs::Permissions::from_mode(0o700));
    }
    // A restore staged by the previous run goes in place before anything opens a store. A
    // failure keeps its journal, so the next start resumes it instead of opening half of it.
    match apply_pending_restore(&data_dir) {
        Ok(true) => tracing::info!("a staged backup restore was put in place"),
        Ok(false) => {}
        Err(e) => {
            return Err(format!(
                "Fedchat could not finish restoring a backup ({e}). Nothing was lost: the \
                 restored files wait in {} and the restore continues on the next start",
                data_dir.join(RESTORE_STAGED).display()
            ))
        }
    }
    let db = Arc::new(Database::open(&data_dir).map_err(|e| e.to_string())?);
    if std::env::var("SHUTTLE_SEED_DEMO").ok().as_deref() == Some("1") {
        db.seed_demo_if_empty().ok();
    }
    let config = Arc::new(ConfigStore::open(&data_dir, db.clone()));

    let app_version = env!("CARGO_PKG_VERSION").to_string();
    let telemetry = TelemetryManager::new(&app_version, config.clone(), db.clone());
    telemetry.track("app_started", serde_json::Map::new());
    telemetry.emit_database_initialized();
    telemetry.spawn_background_tasks();

    let (event_tx, _) = broadcast::channel(4096);
    let components = Arc::new(ComponentManager::new(&data_dir, event_tx.clone()));
    if let Err(e) = components.install_bundled_scripts() {
        tracing::error!("could not write the connector scripts: {e}");
    }
    let connectors = Arc::new(ConnectorManager::new(
        db.clone(),
        config.clone(),
        data_dir.clone(),
        telemetry.clone(),
        components.clone(),
        event_tx.clone(),
    ));
    spawn_event_forwarder(app.clone(), connectors.clone());
    spawn_reminder_loop(app.clone(), db.clone());
    spawn_scheduled_message_loop(connectors.clone());
    spawn_media_cleanup_loop(app.clone(), db.clone(), config.clone());
    let calendar = start_calendar(app.clone(), &data_dir);
    tauri::async_runtime::spawn(crate::calendar::alerts::run(
        app.clone(),
        db.clone(),
        config.clone(),
        calendar.clone(),
    ));
    connectors.spawn_sleep_loop();
    connectors.resume_saved_accounts();

    let cache_dir = dirs::cache_dir()
        .unwrap_or_else(|| data_dir.clone())
        .join("shuttle")
        .join("updates");

    Ok(AppState {
        db,
        connectors,
        components,
        config,
        telemetry,
        updates: Arc::new(UpdateManager::new(cache_dir)),
        calendar,
        started_at,
        inbox_search: Default::default(),
    })
}

pub static APP_HANDLE: Mutex<Option<AppHandle>> = Mutex::new(None);

/// The install key's entry inside a backup bundle's `shuttle-backup` root.
const BUNDLE_KEY_ENTRY: &str = "data-key";
/// The one folder a backup bundle holds.
const BUNDLE_ROOT: &str = "shuttle-backup";
/// A restore being unpacked and checked. It is never applied; a crash leaves it for the next
/// start to delete.
const RESTORE_STAGING: &str = "restore-staging";
/// A restore unpacked, checked and re-sealed, waiting for the next start to put it in place
/// before any store opens (see [`apply_pending_restore`]).
const RESTORE_STAGED: &str = "restore-staged";
/// The ordered steps that put a staged restore in place, inside [`RESTORE_STAGED`]. It is
/// removed once every step has run.
const RESTORE_JOURNAL: &str = "restore-journal.json";
/// The legacy Documents media folder inside a bundle.
const USER_MEDIA: &str = "user-media";
/// A key entry is 44 base64 characters; anything much larger is not one.
const MAX_KEY_ENTRY: u64 = 4096;

fn export_backup_bundle(
    data_dir: &Path,
    output_path: &str,
    password: &str,
    include_messages: bool,
    include_media: bool,
) -> Result<BackupManifest, String> {
    let temp = tempdir().map_err(|e| e.to_string())?;
    export_to_encrypted_tar(
        data_dir,
        output_path,
        password,
        include_messages,
        include_media,
        temp.path(),
    )
}

/// `work` is staging space the caller owns (a temporary directory in production, a controlled
/// one in tests). The tar is written straight into the encryptor, so no plaintext archive is
/// ever stored on disk.
fn export_to_encrypted_tar(
    data_dir: &Path,
    output_path: &str,
    password: &str,
    include_messages: bool,
    include_media: bool,
    work: &Path,
) -> Result<BackupManifest, String> {
    let root = work.join(BUNDLE_ROOT);
    fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    copy_backup_subset(data_dir, &root, include_messages, include_media)?;
    if include_media {
        // The app-private download cache travels as `media_cache/` (see copy_backup_subset);
        // the legacy Documents folder, if present, as `user-media/`.
        let media_root = crate::media_store::shuttle_documents_root();
        if media_root.exists() {
            copy_dir_recursive(&media_root, &root.join(USER_MEDIA)).map_err(|e| e.to_string())?;
        }
    }

    let manifest = BackupManifest {
        exported_at: chrono::Utc::now().to_rfc3339(),
        includes_messages: include_messages,
        includes_media: include_media,
    };
    fs::write(
        root.join("manifest.json"),
        serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    // The databases and session blobs are sealed under the install key, so a backup that cannot
    // carry the key would restore as unreadable bytes. The entry sits inside the age payload and
    // a restore only ever reads it into memory.
    let key = zeroize::Zeroizing::new(
        crate::crypto::data_key_base64()
            .map_err(|e| format!("could not read this install's data key for the backup: {e}"))?,
    );

    let encryptor = Encryptor::with_user_passphrase(SecretString::new(password.to_string().into()));
    let file = fs::File::create(output_path).map_err(|e| e.to_string())?;
    let writer = encryptor.wrap_output(file).map_err(|e| e.to_string())?;
    let mut builder = tar::Builder::new(writer);
    builder
        .append_dir_all(BUNDLE_ROOT, &root)
        .map_err(|e| e.to_string())?;
    // The plaintext fallback logins go straight into the encrypted stream: a staged copy would
    // outlive a crash in the temporary folder.
    let secrets = data_dir.join("secrets");
    if secrets.is_dir() {
        append_secrets(&mut builder, &secrets).map_err(|e| e.to_string())?;
    }
    let mut header = tar::Header::new_gnu();
    header.set_size(key.len() as u64);
    header.set_mode(0o600);
    header.set_entry_type(tar::EntryType::Regular);
    builder
        .append_data(
            &mut header,
            Path::new(BUNDLE_ROOT).join(BUNDLE_KEY_ENTRY),
            key.as_bytes(),
        )
        .map_err(|e| e.to_string())?;
    let writer = builder.into_inner().map_err(|e| e.to_string())?;
    writer.finish().map_err(|e| e.to_string())?;
    Ok(manifest)
}

/// A file that holds an install key in the clear: the no-keyring fallback, or a key set aside
/// after a conflict. The bundle carries the key once, as its own entry; these files never travel
/// and a restore never writes one.
fn is_key_file(name: &std::ffi::OsStr) -> bool {
    name.to_str()
        .is_some_and(|name| name == "data-key" || name.starts_with("data-key."))
}

/// `secrets/` read in place, with the same runtime-state filter as the staged folders.
fn append_secrets<W: std::io::Write>(
    builder: &mut tar::Builder<W>,
    secrets: &Path,
) -> std::io::Result<()> {
    let archive_dir = Path::new(BUNDLE_ROOT).join("secrets");
    builder.append_dir(&archive_dir, secrets)?;
    for entry in fs::read_dir(secrets)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        let name = entry.file_name();
        if !file_type.is_file() || is_runtime_state(&name, &file_type) || is_key_file(&name) {
            continue;
        }
        builder.append_path_with_name(entry.path(), archive_dir.join(&name))?;
    }
    Ok(())
}

fn restore_backup_bundle(data_dir: &Path, input_path: &str, password: &str) -> Result<(), String> {
    restore_bundle(data_dir, input_path, password, None)
}

/// Unpack, check and re-seal a backup into `restore-staged/` beside the live data. Nothing the
/// running app has open is touched: the next start puts the staged files in place before any
/// store opens, so the app must restart to finish the restore.
///
/// `local_key` overrides this install's key in tests, so a restore from another machine can be
/// reproduced without a second keyring.
fn restore_bundle(
    data_dir: &Path,
    input_path: &str,
    password: &str,
    local_key: Option<&[u8; 32]>,
) -> Result<(), String> {
    fs::create_dir_all(data_dir).map_err(|e| e.to_string())?;
    let staging = data_dir.join(RESTORE_STAGING);
    remove_dir_if_present(&staging)?;
    let result = stage_restore(data_dir, &staging, input_path, password, local_key);
    if result.is_err() {
        let _ = fs::remove_dir_all(&staging);
    }
    result
}

fn remove_dir_if_present(dir: &Path) -> Result<(), String> {
    match fs::remove_dir_all(dir) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("could not clear {}: {e}", dir.display())),
    }
}

fn stage_restore(
    data_dir: &Path,
    staging: &Path,
    input_path: &str,
    password: &str,
    local_key: Option<&[u8; 32]>,
) -> Result<(), String> {
    let file = fs::File::open(input_path).map_err(|e| e.to_string())?;
    let decryptor = Decryptor::new(file).map_err(|e| e.to_string())?;
    if !decryptor.is_scrypt() {
        return Err("Backup was not encrypted with a passphrase".into());
    }
    let identity = age::scrypt::Identity::new(SecretString::new(password.to_string().into()));
    let reader = decryptor
        .decrypt(iter::once(&identity as &dyn age::Identity))
        .map_err(|e| e.to_string())?;

    fs::create_dir_all(staging).map_err(|e| e.to_string())?;
    restrict_private_dir(staging);
    let keys = unpack_backup_archive(reader, staging)?;
    let bundle_key = keys.key()?;
    let staged_key = match &bundle_key {
        // Re-seal in the staging tree, before anything reaches this install.
        Some(from) => seal_restored_state(staging, data_dir, from, local_key)?,
        None => zeroize::Zeroizing::new(**crate::crypto::data_key()?),
    };
    // Fold each log into its database, so the restore puts one file per database in place.
    fold_staged_databases(staging, &staged_key)?;

    let mut steps = Vec::new();
    // A record of previous keys that names only stores this backup replaces goes with them.
    let record = crate::connectors::restore_key::entry_path(Path::new(""));
    if bundle_key.is_some()
        && !staging.join(&record).exists()
        && data_dir.join(&record).exists()
    {
        steps.push(RestoreStep::Remove {
            root: RestoreRoot::Data,
            path: journal_path(&record)?,
        });
    }
    plan_restore(staging, Path::new(""), &mut steps)?;
    let journal = RestoreJournal { version: 1, steps };
    write_synced(
        &staging.join(RESTORE_JOURNAL),
        &serde_json::to_vec(&journal).map_err(|e| e.to_string())?,
    )
    .map_err(|e| format!("could not write the restore journal: {e}"))?;

    // The commit point: one rename makes the restore pending. A restore staged earlier and not
    // yet applied is replaced; nothing of it was put in place while the app ran.
    let staged = data_dir.join(RESTORE_STAGED);
    remove_dir_if_present(&staged)?;
    fs::rename(staging, &staged).map_err(|e| format!("could not stage the restore: {e}"))?;
    sync_dir(data_dir);
    Ok(())
}

/// What a bundle carries that must never reach a disk: the install key, held in memory only.
#[derive(Default)]
struct BundleKeys {
    /// The bundle's own key entry.
    entry: Option<zeroize::Zeroizing<String>>,
    /// The source install's no-keyring fallback file, when it carried one.
    fallback_file: Option<zeroize::Zeroizing<String>>,
}

impl BundleKeys {
    fn key(&self) -> Result<Option<zeroize::Zeroizing<[u8; 32]>>, String> {
        match self.entry.as_ref().or(self.fallback_file.as_ref()) {
            Some(text) => crate::crypto::parse_data_key(text).map(Some),
            None => Ok(None),
        }
    }
}

/// How a restore treats one path inside the bundle root.
#[derive(Debug, PartialEq)]
enum Import {
    Stage,
    KeyEntry,
    FallbackKey,
    Skip,
}

/// Only the folders and files an export writes are imported. Runtime state (pidfiles, locks,
/// sockets, GOWA's process record) is refused wherever it sits: it describes processes on the
/// machine that made the backup, and a recorded pid could make this one kill an unrelated
/// process. Key files are read into memory, never staged.
fn classify_import(rel: &Path, is_dir: bool) -> Import {
    let parts: Option<Vec<&str>> = rel.iter().map(|part| part.to_str()).collect();
    let Some(parts) = parts else {
        return Import::Skip;
    };
    if parts.iter().any(|name| {
        *name == "runtime.json"
            || name.ends_with(".lock")
            || name.ends_with(".pid")
            || name.ends_with(".sock")
    }) {
        return Import::Skip;
    }
    match parts.as_slice() {
        [] => Import::Skip,
        [BUNDLE_KEY_ENTRY] if !is_dir => Import::KeyEntry,
        [name] if !is_dir => {
            let main = SQLITE_COMPANIONS
                .iter()
                .find_map(|suffix| name.strip_suffix(suffix))
                .unwrap_or(name);
            if *name == "config.json"
                || *name == COMPOSE_DRAFTS_FILE
                || main == "app.sqlite"
                || main == "catalog.sqlite"
            {
                Import::Stage
            } else {
                Import::Skip
            }
        }
        ["secrets"] => Import::Stage,
        ["secrets", "data-key"] if !is_dir => Import::FallbackKey,
        ["secrets", name] if !is_dir && !is_key_file(std::ffi::OsStr::new(name)) => Import::Stage,
        ["secrets", ..] => Import::Skip,
        ["connectors" | "calendar" | "gowa" | "accounts" | "media_cache" | USER_MEDIA, ..] => {
            Import::Stage
        }
        _ => Import::Skip,
    }
}

/// Unpack the bundle into `dest`, keeping only what [`classify_import`] allows, and read the
/// payload to its authenticated end: the tar reader stops at its end marker, and an age stream
/// cut short after that point would otherwise pass unnoticed.
fn unpack_backup_archive(reader: impl Read, dest: &Path) -> Result<BundleKeys, String> {
    let mut keys = BundleKeys::default();
    let mut saw_root = false;
    let mut archive = tar::Archive::new(reader);
    {
        let entries = archive.entries().map_err(|e| e.to_string())?;
        for entry in entries {
            let mut entry = entry.map_err(|e| e.to_string())?;
            let path = entry.path().map_err(|e| e.to_string())?.into_owned();
            let unsafe_path = path.is_absolute()
                || path.components().any(|c| {
                    !matches!(c, std::path::Component::Normal(_) | std::path::Component::CurDir)
                });
            if unsafe_path {
                return Err(format!(
                    "Backup archive entry escapes the data directory: {}",
                    path.display()
                ));
            }
            let kind = entry.header().entry_type();
            if kind.is_symlink() || kind.is_hard_link() {
                return Err(format!(
                    "Backup archive entry is a link, which is not allowed: {}",
                    path.display()
                ));
            }
            let path: std::path::PathBuf = path
                .components()
                .filter(|c| matches!(c, std::path::Component::Normal(_)))
                .collect();
            let Ok(rel) = path.strip_prefix(BUNDLE_ROOT) else {
                continue;
            };
            saw_root = true;
            let is_dir = kind.is_dir();
            if !is_dir && !(kind.is_file() || kind == tar::EntryType::Continuous) {
                continue;
            }
            match classify_import(rel, is_dir) {
                Import::Skip => {}
                Import::KeyEntry | Import::FallbackKey => {
                    if entry.header().size().unwrap_or(u64::MAX) > MAX_KEY_ENTRY {
                        return Err("the backup's data key entry is not a key".into());
                    }
                    let mut text =
                        zeroize::Zeroizing::new(String::with_capacity(MAX_KEY_ENTRY as usize));
                    (&mut entry)
                        .take(MAX_KEY_ENTRY)
                        .read_to_string(&mut text)
                        .map_err(|e| format!("could not read the backup's data key: {e}"))?;
                    if classify_import(rel, is_dir) == Import::KeyEntry {
                        keys.entry = Some(text);
                    } else {
                        keys.fallback_file = Some(text);
                    }
                }
                Import::Stage if is_dir => {
                    fs::create_dir_all(dest.join(rel)).map_err(|e| e.to_string())?;
                }
                Import::Stage => {
                    let to = dest.join(rel);
                    if let Some(parent) = to.parent() {
                        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                    }
                    let mut file = create_private_file(&to).map_err(|e| e.to_string())?;
                    std::io::copy(&mut entry, &mut file).map_err(|e| e.to_string())?;
                }
            }
        }
    }
    let mut rest = archive.into_inner();
    std::io::copy(&mut rest, &mut std::io::sink()).map_err(|e| {
        format!("the backup file is truncated or damaged ({e}); nothing was restored")
    })?;
    if !saw_root {
        return Err("Backup archive missing shuttle-backup root".into());
    }
    Ok(keys)
}

/// A staged file is readable only by this user, like the folder it is restored into.
fn create_private_file(path: &Path) -> std::io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

fn restrict_private_dir(dir: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    }
    #[cfg(not(unix))]
    let _ = dir;
}

/// Write and flush a file before it is relied on: the journal must be whole before the rename
/// that makes it pending.
fn write_synced(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut file = create_private_file(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// Flush a directory entry change (a rename) where the platform allows it.
fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    if let Ok(handle) = fs::File::open(dir) {
        let _ = handle.sync_all();
    }
    #[cfg(not(unix))]
    let _ = dir;
}

/// Make the staged backup readable on this machine.
///
/// A restore replaces the very state the key protects, so the staged files are translated onto
/// the key this install already has instead of adopting the backup's key: anything sealed under
/// the local key that the backup did not replace (another account's session, a later local save)
/// keeps working. A fresh install with no key at all adopts the backup's key and rewrites nothing.
///
/// Returns the key the staged databases now open under, for the log fold that follows.
fn seal_restored_state(
    staged: &Path,
    live: &Path,
    from: &[u8; 32],
    local_key: Option<&[u8; 32]>,
) -> Result<zeroize::Zeroizing<[u8; 32]>, String> {
    use zeroize::Zeroizing;
    let local = match local_key {
        Some(key) => Zeroizing::new(*key),
        None if crate::crypto::has_data_key() => {
            let key = crate::crypto::data_key()?;
            Zeroizing::new(**key)
        }
        None => {
            crate::crypto::adopt_data_key(from)?;
            return Ok(Zeroizing::new(*from));
        }
    };
    if &local[..] != from {
        for (path, purpose) in crate::db::core_db_files(staged) {
            crate::db::rewrite_database(&path, &purpose, Some(from), &local).map_err(|e| {
                format!(
                    "the backup's key does not open {}: {e}; nothing was restored",
                    path.file_name().unwrap_or_default().to_string_lossy()
                )
            })?;
        }
        let drafts = staged.join(COMPOSE_DRAFTS_FILE);
        let drafts = drafts
            .is_file()
            .then(|| (drafts, COMPOSE_DRAFTS_PURPOSE.to_string()));
        for (path, purpose) in sealed_session_files(staged).into_iter().chain(drafts) {
            crate::crypto::reseal_file(&path, &purpose, from, &local).map_err(|e| {
                format!(
                    "could not re-seal the restored file {}: {e}; nothing was restored",
                    path.display()
                )
            })?;
        }
    }
    // GOWA's stores and TDLib's databases only open inside their connectors, which re-key them
    // on their next start with the key that seals each one kept for that: the backup's, or an
    // older one the backup itself was still waiting to re-key.
    crate::connectors::restore_key::keep_restored(staged, Some(live), from, &local).map_err(|e| {
        format!("could not keep the backup's key for the connector stores: {e}; nothing was restored")
    })?;
    Ok(local)
}

/// Fold every staged database's write-ahead log into the file that will be put in place. A
/// database with no `-wal` beside it needs nothing.
///
/// A staged file that does not open under this install's key is left alone: the first open after
/// the restart seals it with the plaintext migration, which already handles that case. Only a
/// log this install can open is folded, so a foreign or plaintext file still restores as before.
fn fold_staged_databases(staged: &Path, key: &[u8; 32]) -> Result<(), String> {
    for (path, purpose) in crate::db::core_db_files(staged) {
        if !with_suffix(&path, "-wal").is_file() {
            continue;
        }
        if !crate::db::opens_under_key(&path, &purpose, key) {
            continue;
        }
        crate::db::fold_write_ahead_log(&path, &purpose).map_err(|e| {
            format!(
                "could not fold the restored write-ahead log of {} ({e}); nothing was restored",
                path.display()
            )
        })?;
    }
    Ok(())
}

/// The sealed connector files a backup carries: `connectors/<network>/<account>/session.enc`
/// and the email send journal beside it.
fn sealed_session_files(data_dir: &Path) -> Vec<(std::path::PathBuf, String)> {
    let mut out = Vec::new();
    for connector_id in ["instagram", "messenger", "zalo", "email", "workai"] {
        let Ok(entries) = fs::read_dir(data_dir.join("connectors").join(connector_id)) else {
            continue;
        };
        for entry in entries.flatten() {
            if !entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                continue;
            }
            let account_id = entry.file_name().to_string_lossy().into_owned();
            for (file, kind) in [("session.enc", "session"), ("send-journal.enc", "send-journal")] {
                let path = entry.path().join(file);
                if path.is_file() {
                    out.push((path, format!("{kind}:{connector_id}:{account_id}")));
                }
            }
        }
    }
    out
}

/// Where a restore step writes: the data directory, or the legacy Documents media folder.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum RestoreRoot {
    Data,
    Documents,
}

/// One step of putting a staged restore in place. Each step is idempotent, and no step removes a
/// name another step moves a file to, so replaying the journal after a crash at any point
/// finishes the restore exactly as an uninterrupted run would.
#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum RestoreStep {
    /// Delete a live file the restore replaces with nothing (a stale `-wal`, a superseded record).
    Remove { root: RestoreRoot, path: String },
    /// Rename a staged file over its live name. Done once the staged file is gone.
    Move {
        from: String,
        root: RestoreRoot,
        path: String,
    },
}

#[derive(serde::Serialize, serde::Deserialize)]
struct RestoreJournal {
    version: u32,
    steps: Vec<RestoreStep>,
}

/// A relative path in the journal: `/`-separated plain names.
fn journal_path(rel: &Path) -> Result<String, String> {
    let mut parts = Vec::new();
    for part in rel.components() {
        match part {
            std::path::Component::Normal(name) => parts.push(
                name.to_str()
                    .ok_or_else(|| format!("{} is not a UTF-8 path", rel.display()))?,
            ),
            _ => return Err(format!("{} is not a plain relative path", rel.display())),
        }
    }
    Ok(parts.join("/"))
}

/// A journal path back, refusing anything that is not a plain name per segment.
fn parse_journal_path(text: &str) -> Result<std::path::PathBuf, String> {
    let mut out = std::path::PathBuf::new();
    for part in text.split('/') {
        let mut components = Path::new(part).components();
        match (components.next(), components.next()) {
            (Some(std::path::Component::Normal(name)), None) if name == part => out.push(name),
            _ => return Err(format!("the restore journal names an unsafe path: {text}")),
        }
    }
    Ok(out)
}

/// The steps that put `staged/rel` in place: `secrets/` first, then every other entry by name.
/// A database's companions are placed before it, and a live companion the backup does not
/// replace is removed, so an old `-wal` is never replayed onto a restored file.
fn plan_restore(
    staged: &Path,
    rel: &Path,
    steps: &mut Vec<RestoreStep>,
) -> Result<(), String> {
    let dir = staged.join(rel);
    let entries = fs::read_dir(&dir)
        .and_then(|entries| entries.collect::<Result<Vec<_>, _>>())
        .map_err(|e| e.to_string())?;
    for entry in merge_order(entries) {
        let name = entry.file_name();
        let item = rel.join(&name);
        if rel.as_os_str().is_empty() && (name == RESTORE_JOURNAL || name == "manifest.json") {
            continue;
        }
        let file_type = entry.file_type().map_err(|e| e.to_string())?;
        if file_type.is_dir() {
            plan_restore(staged, &item, steps)?;
            continue;
        }
        if !file_type.is_file() || is_staged_companion(&dir, &name) {
            continue;
        }
        let (root, dest) = match item.strip_prefix(USER_MEDIA) {
            Ok(inside) => (RestoreRoot::Documents, inside.to_path_buf()),
            Err(_) => (RestoreRoot::Data, item.clone()),
        };
        let is_media = root == RestoreRoot::Documents || item.starts_with("media_cache");
        if !is_media {
            for suffix in SQLITE_COMPANIONS {
                let path = journal_path(&with_suffix(&dest, suffix))?;
                if with_suffix(&staged.join(&item), suffix).is_file() {
                    steps.push(RestoreStep::Move {
                        from: journal_path(&with_suffix(&item, suffix))?,
                        root,
                        path,
                    });
                } else {
                    steps.push(RestoreStep::Remove { root, path });
                }
            }
        }
        steps.push(RestoreStep::Move {
            from: journal_path(&item)?,
            root,
            path: journal_path(&dest)?,
        });
    }
    Ok(())
}

/// Put a staged restore in place. Runs at startup before any store opens, so no open handle can
/// lose a write and no file is replaced while another process holds it (on Windows that would
/// fail midway). A crash or failure at any step leaves the journal, and the next start replays
/// it to the end. Returns whether a restore was applied.
pub(crate) fn apply_pending_restore(data_dir: &Path) -> Result<bool, String> {
    let staging = data_dir.join(RESTORE_STAGING);
    if staging.exists() {
        // A restore that never finished unpacking: none of it was put in place.
        if let Err(e) = fs::remove_dir_all(&staging) {
            tracing::warn!("could not remove an unfinished restore at {}: {e}", staging.display());
        }
    }
    let staged = data_dir.join(RESTORE_STAGED);
    if !staged.is_dir() {
        return Ok(false);
    }
    let journal_file = staged.join(RESTORE_JOURNAL);
    if !journal_file.exists() {
        // Every step ran and the journal was removed; only leftovers remain.
        remove_dir_if_present(&staged)?;
        return Ok(false);
    }
    let journal: RestoreJournal = serde_json::from_slice(
        &fs::read(&journal_file).map_err(|e| format!("could not read the restore journal: {e}"))?,
    )
    .map_err(|e| format!("the restore journal is damaged: {e}"))?;
    if journal.version != 1 {
        return Err(format!(
            "the restore journal has an unknown version ({})",
            journal.version
        ));
    }
    let mut documents = None;
    for step in &journal.steps {
        let (root, path) = match step {
            RestoreStep::Remove { root, path } | RestoreStep::Move { root, path, .. } => (root, path),
        };
        let root_dir = match root {
            RestoreRoot::Data => data_dir.to_path_buf(),
            RestoreRoot::Documents => documents
                .get_or_insert_with(crate::media_store::shuttle_documents_root)
                .clone(),
        };
        let dest = parse_journal_path(path)?;
        let from = match step {
            RestoreStep::Move { from, .. } => Some(staged.join(parse_journal_path(from)?)),
            RestoreStep::Remove { .. } => None,
        };
        with_retry(|| match &from {
            None => remove_restored(&root_dir, &dest),
            Some(from) => move_restored(from, &root_dir, &dest),
        })
        .map_err(|e| format!("could not put {path} in place: {e}"))?;
    }
    restrict_restored_secrets(data_dir).map_err(|e| e.to_string())?;
    fs::remove_file(&journal_file).map_err(|e| format!("could not finish the restore: {e}"))?;
    sync_dir(&staged);
    if let Err(e) = fs::remove_dir_all(&staged) {
        tracing::warn!("could not remove the applied restore at {}: {e}", staged.display());
    }
    Ok(true)
}

/// Another process may still hold a file for a moment after the restart (Windows refuses to
/// replace an open file), so a failed step is retried briefly before the start gives up.
fn with_retry(mut step: impl FnMut() -> std::io::Result<()>) -> std::io::Result<()> {
    const ATTEMPTS: u32 = 20;
    let mut attempt = 1;
    loop {
        match step() {
            Ok(()) => return Ok(()),
            Err(e) if attempt >= ATTEMPTS || e.kind() == std::io::ErrorKind::InvalidData => {
                return Err(e)
            }
            Err(_) => {
                attempt += 1;
                std::thread::sleep(Duration::from_millis(250));
            }
        }
    }
}

/// Whether `meta` is a symlink, or on Windows any reparse point (a junction included).
fn is_link(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    false
}

/// The full destination of `rel` under `root`, creating missing folders one level at a time and
/// refusing to pass through a link: a symlink or junction planted inside the data directory
/// would otherwise send restored files elsewhere. `root` itself may be a link (a moved data
/// folder).
fn restore_target(root: &Path, rel: &Path) -> std::io::Result<std::path::PathBuf> {
    fs::create_dir_all(root)?;
    let mut dir = root.to_path_buf();
    let parts: Vec<_> = rel.components().collect();
    let Some((_, parents)) = parts.split_last() else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "empty restore path",
        ));
    };
    for part in parents {
        dir.push(part);
        loop {
            match fs::symlink_metadata(&dir) {
                Ok(meta) if is_link(&meta) || !meta.is_dir() => {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        format!("{} is a link or not a folder; nothing is written through it", dir.display()),
                    ));
                }
                Ok(_) => break,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => match fs::create_dir(&dir) {
                    Ok(()) => break,
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(e) => return Err(e),
                },
                Err(e) => return Err(e),
            }
        }
    }
    let target = root.join(rel);
    if let Ok(meta) = fs::symlink_metadata(&target) {
        if meta.is_dir() && !is_link(&meta) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("{} is a folder", target.display()),
            ));
        }
    }
    Ok(target)
}

fn remove_restored(root: &Path, rel: &Path) -> std::io::Result<()> {
    let target = restore_target(root, rel)?;
    match fs::remove_file(&target) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Rename a staged file over its live name; a link at that name is replaced, never followed.
/// When the two sit on different filesystems (the Documents folder), copy beside the target and
/// rename that, so the target is never half written.
fn move_restored(from: &Path, root: &Path, rel: &Path) -> std::io::Result<()> {
    match fs::symlink_metadata(from) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
        Ok(meta) if !meta.is_file() => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("{} is not a staged file", from.display()),
            ))
        }
        Ok(_) => {}
    }
    let target = restore_target(root, rel)?;
    if fs::rename(from, &target).is_ok() {
        return Ok(());
    }
    let tmp = with_suffix(&target, ".restoring");
    fs::copy(from, &tmp)?;
    fs::rename(&tmp, &target).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })?;
    fs::remove_file(from)
}

/// Entries that describe live processes on the machine that made the backup. A backup must not
/// carry them: a stale pidfile or lock would make the restoring machine kill or block the wrong
/// process, and sockets cannot be restored at all.
fn is_runtime_state(name: &std::ffi::OsStr, file_type: &fs::FileType) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileTypeExt;
        if file_type.is_socket() {
            return true;
        }
    }
    let _ = file_type;
    let Some(name) = name.to_str() else {
        return false;
    };
    name == "runtime.json"
        || name.ends_with(".lock")
        || name.ends_with(".pid")
        || name.ends_with(".sock")
}

/// What an export leaves behind wherever it sits: links (never followed), runtime state, GOWA's
/// re-creatable `statics/media` copies, and TDLib's downloaded files (its database stays).
fn excluded_from_backup(rel: &Path, file_type: &fs::FileType) -> bool {
    if file_type.is_symlink() {
        return true;
    }
    if rel
        .file_name()
        .is_some_and(|name| is_runtime_state(name, file_type))
    {
        return true;
    }
    let parts: Vec<&str> = rel.iter().filter_map(|part| part.to_str()).collect();
    matches!(
        parts.as_slice(),
        ["gowa", "statics", "media"] | ["connectors", "telegram", _, "files"]
    )
}

fn copy_backup_subset(
    src: &Path,
    dest: &Path,
    include_messages: bool,
    include_media: bool,
) -> Result<(), String> {
    let config = src.join("config.json");
    if config.is_file() {
        fs::copy(&config, dest.join("config.json")).map_err(|e| e.to_string())?;
    }
    // The core stores are copied through SQLite, one consistent snapshot each, while the app
    // keeps writing: a copy of the file and then its `-wal` loses whatever a checkpoint moves
    // between the two.
    let mut snapshotted = std::collections::BTreeSet::new();
    for (path, purpose) in crate::db::core_db_files(src) {
        let Ok(rel) = path.strip_prefix(src).map(Path::to_path_buf) else {
            continue;
        };
        let wanted = rel == Path::new("app.sqlite")
            || rel == Path::new("catalog.sqlite")
            || rel.starts_with("calendar")
            || (include_messages && rel.starts_with("accounts"));
        if !wanted {
            continue;
        }
        snapshot_database(&path, &purpose, &dest.join(&rel))?;
        snapshotted.insert(rel);
    }
    let skip = |rel: &Path, file_type: &fs::FileType| {
        excluded_from_backup(rel, file_type)
            || snapshotted.contains(rel)
            || SQLITE_COMPANIONS.iter().any(|suffix| {
                rel.to_str()
                    .and_then(|text| text.strip_suffix(suffix))
                    .is_some_and(|main| snapshotted.contains(Path::new(main)))
            })
    };
    // Connector folders hold stores the connectors write themselves; they are copied until a
    // copy finds nothing changed underneath it.
    for dir in ["connectors", "gowa"] {
        if src.join(dir).is_dir() {
            copy_dir_settled(src, dest, Path::new(dir), &skip).map_err(|e| e.to_string())?;
        }
    }
    if src.join("calendar").is_dir() {
        copy_tree(src, dest, Path::new("calendar"), &skip).map_err(|e| e.to_string())?;
    }
    if include_media {
        let cache = crate::media_store::media_cache_root(src);
        if cache.exists() {
            copy_dir_recursive(&cache, &dest.join("media_cache")).map_err(|e| e.to_string())?;
        }
    }
    // Drafts are message text; the file is replaced atomically, so a plain copy is whole.
    let drafts = src.join(COMPOSE_DRAFTS_FILE);
    if include_messages && drafts.is_file() {
        fs::copy(&drafts, dest.join(COMPOSE_DRAFTS_FILE)).map_err(|e| e.to_string())?;
    }
    if include_messages && src.join("accounts").is_dir() {
        copy_tree(src, dest, Path::new("accounts"), &skip).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// One consistent copy of a sealed database, taken by SQLite in a single read transaction. Under
/// SQLCipher `VACUUM INTO` writes the copy sealed under the same key, as one file with no log.
/// A file this install cannot open is not being written by the app, so it is copied as it is.
fn snapshot_database(src: &Path, purpose: &str, dest: &Path) -> Result<(), String> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let key = crate::crypto::data_key()?;
    if !crate::db::opens_under_key(src, purpose, key) {
        for suffix in ["", "-wal", "-shm"] {
            let from = with_suffix(src, suffix);
            if from.is_file() {
                fs::copy(&from, with_suffix(dest, suffix)).map_err(|e| e.to_string())?;
            }
        }
        return Ok(());
    }
    let sub = crate::crypto::subkey(purpose)?;
    let mut pragma = zeroize::Zeroizing::new(String::from("PRAGMA key = \"x'"));
    for byte in sub.iter() {
        pragma.push_str(&format!("{byte:02x}"));
    }
    pragma.push_str("'\";");
    let conn = rusqlite::Connection::open(src).map_err(|e| e.to_string())?;
    conn.execute_batch(&pragma).map_err(|e| e.to_string())?;
    conn.busy_timeout(Duration::from_secs(10))
        .map_err(|e| e.to_string())?;
    let dest_text = dest
        .to_str()
        .ok_or_else(|| format!("{} is not a UTF-8 path", dest.display()))?;
    conn.execute("VACUUM INTO ?1", [dest_text]).map_err(|e| {
        format!(
            "could not take a consistent copy of {}: {e}",
            src.file_name().unwrap_or_default().to_string_lossy()
        )
    })?;
    Ok(())
}

/// Copy `src/rel` to `dest/rel`, leaving out whatever `skip` names (paths relative to `src`).
fn copy_tree(
    src: &Path,
    dest: &Path,
    rel: &Path,
    skip: &dyn Fn(&Path, &fs::FileType) -> bool,
) -> std::io::Result<()> {
    fs::create_dir_all(dest.join(rel))?;
    for entry in fs::read_dir(src.join(rel))? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        let item = rel.join(entry.file_name());
        if skip(&item, &file_type) {
            continue;
        }
        if file_type.is_dir() {
            copy_tree(src, dest, &item, skip)?;
        } else if file_type.is_file() {
            fs::copy(entry.path(), dest.join(&item))?;
        }
    }
    Ok(())
}

/// Size and modification time of every file `copy_tree` would copy.
fn tree_fingerprint(
    src: &Path,
    rel: &Path,
    skip: &dyn Fn(&Path, &fs::FileType) -> bool,
    out: &mut Vec<(std::path::PathBuf, u64, Option<std::time::SystemTime>)>,
) -> std::io::Result<()> {
    for entry in fs::read_dir(src.join(rel))? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        let item = rel.join(entry.file_name());
        if skip(&item, &file_type) {
            continue;
        }
        if file_type.is_dir() {
            tree_fingerprint(src, &item, skip, out)?;
        } else if file_type.is_file() {
            let meta = entry.metadata()?;
            out.push((item, meta.len(), meta.modified().ok()));
        }
    }
    Ok(())
}

/// Copy a folder a running connector writes to. A file that changes during the copy (a
/// checkpoint folding the `-wal` into its database, a new write) starts the copy over, so a
/// database and its log come from the same moment. A store that never settles is kept as last
/// copied, with a warning.
fn copy_dir_settled(
    src: &Path,
    dest: &Path,
    rel: &Path,
    skip: &dyn Fn(&Path, &fs::FileType) -> bool,
) -> std::io::Result<()> {
    const ATTEMPTS: usize = 5;
    for attempt in 1..=ATTEMPTS {
        let mut before = Vec::new();
        tree_fingerprint(src, rel, skip, &mut before)?;
        let target = dest.join(rel);
        if target.exists() {
            fs::remove_dir_all(&target)?;
        }
        copy_tree(src, dest, rel, skip)?;
        let mut after = Vec::new();
        tree_fingerprint(src, rel, skip, &mut after)?;
        before.sort();
        after.sort();
        if before == after {
            return Ok(());
        }
        if attempt == ATTEMPTS {
            tracing::warn!(
                "{} kept changing while it was backed up; the backup holds the last copy",
                rel.display()
            );
        }
    }
    Ok(())
}

/// SQLite keeps a database's newest pages in `-wal` (and an index in `-shm`) beside it. They
/// belong to the file they were written with, so a replaced database takes the backup's
/// companions or none: an old `-wal` left next to the restored file would be replayed onto it.
const SQLITE_COMPANIONS: [&str; 3] = ["-wal", "-shm", "-journal"];

fn with_suffix(path: &Path, suffix: &str) -> std::path::PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    std::path::PathBuf::from(name)
}

/// Whether `name` is a companion of a file the staged folder also holds.
fn is_staged_companion(src: &Path, name: &std::ffi::OsStr) -> bool {
    let Some(name) = name.to_str() else {
        return false;
    };
    SQLITE_COMPANIONS.iter().any(|suffix| {
        name.strip_suffix(suffix)
            .is_some_and(|main| !main.is_empty() && src.join(main).is_file())
    })
}

/// The folder whose contents open the other restored folders: `secrets/` holds the backup's key
/// for the connector stores and the saved logins. It is placed first.
const SECRETS_DIR: &str = "secrets";

/// A stable order: `secrets/` first, then every other entry by name. `read_dir` order is not
/// stable across filesystems or runs.
fn merge_order(entries: Vec<fs::DirEntry>) -> Vec<fs::DirEntry> {
    let mut entries = entries;
    entries.sort_by_key(|entry| entry.file_name());
    entries.sort_by_key(|entry| entry.file_name() != std::ffi::OsStr::new(SECRETS_DIR));
    entries
}

fn restrict_restored_secrets(data_dir: &Path) -> std::io::Result<()> {
    let secrets_dir = data_dir.join("secrets");
    if !secrets_dir.is_dir() {
        return Ok(());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&secrets_dir, fs::Permissions::from_mode(0o700));
        for entry in fs::read_dir(&secrets_dir)? {
            let entry = entry?;
            if entry.file_type()?.is_file() {
                let _ = fs::set_permissions(entry.path(), fs::Permissions::from_mode(0o600));
            }
        }
    }
    Ok(())
}

/// Copy a folder's regular files and folders; links are never followed.
fn copy_dir_recursive(src: &Path, dest: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dest)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        let from = entry.path();
        let to = dest.join(entry.file_name());
        if file_type.is_dir() {
            copy_dir_recursive(&from, &to)?;
        } else if file_type.is_file() {
            fs::copy(from, to)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod backup_tests {
    #[test]
    fn email_settings_in_the_config_are_checked() {
        let mut config = crate::config::AppConfig::default();
        config.privacy.email_image_senders =
            vec![" B@x.org".into(), "b@x.org".into(), "".into()];
        super::normalize_email_config(&mut config).unwrap();
        assert_eq!(config.privacy.email_image_senders, ["b@x.org"]);
        config.email_undo_send_seconds = 7;
        assert!(super::normalize_email_config(&mut config).is_err());
    }

    #[test]
    fn logging_in_again_keeps_the_shared_mailbox_unless_it_is_cleared() {
        use serde_json::json;
        let stored = json!({ "shared_mailbox": "team@x.org", "refresh_token": "t" });
        let carried = |mut incoming: serde_json::Value| {
            super::carry_shared_mailbox(&mut incoming, &stored);
            incoming
        };
        assert_eq!(
            carried(json!({ "provider": "graph" })),
            json!({ "provider": "graph", "shared_mailbox": "team@x.org" })
        );
        assert_eq!(
            carried(json!({ "shared_mailbox": "other@x.org" })),
            json!({ "shared_mailbox": "other@x.org" })
        );
        assert_eq!(carried(json!({ "shared_mailbox": " " })), json!({}));
    }

    #[test]
    fn a_damaged_drafts_file_is_reported_apart_from_a_read_failure() {
        crate::crypto::use_test_key();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(super::COMPOSE_DRAFTS_FILE);
        std::fs::write(&path, b"not a sealed file").unwrap();
        let err = super::read_compose_drafts(dir.path()).unwrap_err();
        assert!(err.starts_with("drafts_damaged:"), "{err}");
        crate::crypto::seal_file(&path, super::COMPOSE_DRAFTS_PURPOSE, &[0xff, 0xfe]).unwrap();
        let err = super::read_compose_drafts(dir.path()).unwrap_err();
        assert!(err.starts_with("drafts_damaged:"), "{err}");
        let kept = super::set_aside_drafts(dir.path()).unwrap();
        assert!(dir.path().join(&kept).is_file(), "the bad file is kept");
        assert_eq!(super::read_compose_drafts(dir.path()), Ok(None));
    }

    #[test]
    fn compose_drafts_are_sealed_backed_up_and_restorable() {
        crate::crypto::use_test_key();
        let src = tempfile::tempdir().unwrap();
        let dest = tempfile::tempdir().unwrap();
        assert_eq!(super::read_compose_drafts(src.path()), Ok(None));
        super::write_compose_drafts(src.path(), "[\"secret draft\"]").unwrap();
        let stored = std::fs::read(src.path().join(super::COMPOSE_DRAFTS_FILE)).unwrap();
        assert!(!String::from_utf8_lossy(&stored).contains("secret draft"));
        super::copy_backup_subset(src.path(), dest.path(), true, false).unwrap();
        assert_eq!(
            super::read_compose_drafts(dest.path()),
            Ok(Some("[\"secret draft\"]".into()))
        );
        assert_eq!(
            super::classify_import(std::path::Path::new(super::COMPOSE_DRAFTS_FILE), false),
            super::Import::Stage
        );
        let huge = "x".repeat(super::COMPOSE_DRAFTS_LIMIT + 1);
        assert!(super::write_compose_drafts(src.path(), &huge).is_err());
    }

    use super::*;
    use std::io::Write as _;

    const PASSWORD: &str = "test-passphrase";
    const TEST_KEY: [u8; 32] = [7u8; 32];

    fn looks_like_tar(bytes: &[u8]) -> bool {
        bytes.len() > 262 && &bytes[257..262] == b"ustar"
    }

    fn any_tar_under(dir: &Path) -> Option<std::path::PathBuf> {
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            if entry.file_type().unwrap().is_dir() {
                if let Some(found) = any_tar_under(&path) {
                    return Some(found);
                }
            } else if fs::read(&path).map(|b| looks_like_tar(&b)).unwrap_or(false) {
                return Some(path);
            }
        }
        None
    }

    fn write(path: &Path, bytes: &[u8]) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, bytes).unwrap();
    }

    /// An age-encrypted tar whose root is `dir`, as a backup file would be.
    fn encrypt_tree(dir: &Path, output: &Path) {
        let encryptor =
            Encryptor::with_user_passphrase(SecretString::new(PASSWORD.to_string().into()));
        let mut builder = tar::Builder::new(
            encryptor
                .wrap_output(fs::File::create(output).unwrap())
                .unwrap(),
        );
        builder.append_dir_all("shuttle-backup", dir).unwrap();
        let writer = builder.into_inner().unwrap();
        writer.finish().unwrap();
    }

    /// A data directory with one account, one chat, one message and one calendar event, sealed
    /// under the test key.
    fn seeded_data_dir() -> (tempfile::TempDir, String) {
        crate::crypto::use_test_key();
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(dir.path()).unwrap();
        let account = db.create_account("whatsapp", "WA").unwrap().id;
        let inbox = dir
            .path()
            .join("accounts")
            .join(&account)
            .join("inbox.sqlite");
        drop(db);
        let conn = crate::db::open_test_db(&inbox, &format!("sqlcipher:inbox:{account}"));
        conn.execute(
            "INSERT INTO conversations (id, account_id, remote_id, title) VALUES ('c1', ?1, 'r@x', 'Chat')",
            rusqlite::params![account],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO messages (id, conversation_id, remote_id, direction, body, timestamp)
             VALUES ('m1', 'c1', 'r1', 'inbound', 'the restored body', ?1)",
            rusqlite::params![chrono::Utc::now().to_rfc3339()],
        )
        .unwrap();
        drop(conn);
        drop(CalendarStore::open(dir.path()).unwrap());
        let calendar = dir.path().join("calendar").join("calendar.sqlite");
        let conn = crate::db::open_test_db(&calendar, crate::db::CALENDAR_DB_PURPOSE);
        conn.execute_batch(
            "INSERT INTO calendar_accounts (id, provider, identity, name, created_at)
             VALUES ('a1', 'google', 'me@example.com', 'me@example.com', '2026-12-01T00:00:00.000Z');
             INSERT INTO calendars (id, account_id, remote_id, name, is_primary)
             VALUES ('c1', 'a1', 'primary', 'Primary', 1);
             INSERT INTO calendar_events (id, calendar_id, remote_id, title)
             VALUES ('e1', 'c1', 'r1', 'the restored event');",
        )
        .unwrap();
        (dir, account)
    }

    fn calendar_event_count(data_dir: &Path, key: &[u8; 32]) -> i64 {
        let path = data_dir.join("calendar").join("calendar.sqlite");
        assert!(
            crate::db::opens_with_data_key(&path, crate::db::CALENDAR_DB_PURPOSE, key),
            "the calendar opens under the expected key"
        );
        let conn = rusqlite::Connection::open(&path).unwrap();
        let sub = crate::crypto::subkey_with(key, crate::db::CALENDAR_DB_PURPOSE).unwrap();
        let hex: String = sub.iter().map(|b| format!("{b:02x}")).collect();
        conn.execute_batch(&format!("PRAGMA key = \"x'{hex}'\";"))
            .unwrap();
        conn.query_row("SELECT COUNT(*) FROM calendar_events", [], |r| r.get(0))
            .unwrap()
    }

    fn message_count(data_dir: &Path, account: &str, key: &[u8; 32]) -> i64 {
        let inbox = data_dir.join("accounts").join(account).join("inbox.sqlite");
        let purpose = format!("sqlcipher:inbox:{account}");
        assert!(
            crate::db::opens_with_data_key(&inbox, &purpose, key),
            "the inbox opens under the expected key"
        );
        let conn = rusqlite::Connection::open(&inbox).unwrap();
        let sub = crate::crypto::subkey_with(key, &purpose).unwrap();
        let hex: String = sub.iter().map(|b| format!("{b:02x}")).collect();
        conn.execute_batch(&format!("PRAGMA key = \"x'{hex}'\";"))
            .unwrap();
        conn.query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0))
            .unwrap()
    }

    /// A backup tree whose catalog rows the exporter left in the staged `-wal`, as a copy of a
    /// running app's `app.sqlite` plus `app.sqlite-wal` does.
    fn staged_backup_with_a_live_wal(root: &Path) -> &Path {
        fs::create_dir_all(root.join("secrets")).unwrap();
        let db = Database::open(root).unwrap();
        db.create_account("whatsapp", "restored").unwrap();
        // Keep the connection and its WAL frames alive: the exporter copies both names.
        std::mem::forget(db);
        root
    }

    #[test]
    fn a_restored_write_ahead_log_lands_in_its_database_file() {
        crate::crypto::use_test_key();
        let root = tempfile::tempdir().unwrap();
        let stage = staged_backup_with_a_live_wal(root.path());
        let catalog = stage.join("app.sqlite");
        assert!(
            with_suffix(&catalog, "-wal").is_file(),
            "the staged backup carries the newest pages only in its write-ahead log"
        );

        fold_staged_databases(stage, crate::crypto::data_key().unwrap()).unwrap();

        assert!(
            !with_suffix(&catalog, "-wal").exists() && !with_suffix(&catalog, "-shm").exists(),
            "the staged log is folded in and gone"
        );
        let conn = crate::db::open_test_db(&catalog, "sqlcipher:app");
        let names: Vec<String> = conn
            .prepare("SELECT name FROM accounts")
            .unwrap()
            .query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            names,
            vec!["restored".to_string()],
            "every restored row is in the file that will be merged"
        );
    }

    #[test]
    fn a_staged_database_this_install_cannot_open_is_left_for_its_first_open() {
        crate::crypto::use_test_key();
        let root = tempfile::tempdir().unwrap();
        // Plaintext, and a plaintext `-wal` beside it: an old bundle restored before the key is
        // known to it. Folding would need a key the file does not have.
        let inbox = root.path().join("accounts/acc-1/inbox.sqlite");
        fs::create_dir_all(inbox.parent().unwrap()).unwrap();
        {
            let conn = rusqlite::Connection::open(&inbox).unwrap();
            conn.execute_batch("CREATE TABLE messages (id TEXT); INSERT INTO messages VALUES ('m1');")
                .unwrap();
        }
        let wal_before = fs::metadata(with_suffix(&inbox, "-wal"));
        let bytes_before = fs::read(&inbox).unwrap();

        fold_staged_databases(root.path(), crate::crypto::data_key().unwrap()).unwrap();

        assert_eq!(fs::read(&inbox).unwrap(), bytes_before, "the file is untouched");
        assert_eq!(
            fs::metadata(with_suffix(&inbox, "-wal")).map(|m| m.len()).ok(),
            wal_before.map(|m| m.len()).ok(),
            "its log is left where the plaintext migration expects it"
        );
    }

    /// Put the tree at `src` in place under `dest` the way a restart does: plan it, stage it
    /// beside the data, and apply it.
    fn apply_tree(src: &Path, dest: &Path) {
        let mut steps = Vec::new();
        plan_restore(src, Path::new(""), &mut steps).unwrap();
        let staged = dest.join(RESTORE_STAGED);
        copy_dir_recursive(src, &staged).unwrap();
        let journal = RestoreJournal { version: 1, steps };
        fs::write(staged.join(RESTORE_JOURNAL), serde_json::to_vec(&journal).unwrap()).unwrap();
        assert!(apply_pending_restore(dest).unwrap());
    }

    fn dir_entries(dir: &Path) -> Vec<String> {
        let Ok(entries) = fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut names: Vec<String> = entries
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    fn account_names(dir: &Path) -> Vec<String> {
        let db = Database::open(dir).unwrap();
        let mut names: Vec<String> = db.list_accounts().unwrap().into_iter().map(|a| a.name).collect();
        names.sort();
        names
    }

    #[test]
    fn a_restore_goes_in_place_at_the_next_start_and_later_writes_are_kept() {
        crate::crypto::use_test_key();
        // The running app keeps writing after the restore is staged; the restart replaces that
        // state, then everything written after the restart stays.
        let dest = tempfile::tempdir().unwrap();
        let live = Database::open(dest.path()).unwrap();
        live.create_account("whatsapp", "before").unwrap();

        let root = tempfile::tempdir().unwrap();
        let stage = staged_backup_with_a_live_wal(root.path());
        fold_staged_databases(stage, crate::crypto::data_key().unwrap()).unwrap();
        live.create_account("whatsapp", "written-before-the-restart").unwrap();
        drop(live);

        apply_tree(stage, dest.path());
        let merged = dest.path().join("app.sqlite");
        assert!(
            !with_suffix(&merged, "-wal").exists() && !with_suffix(&merged, "-shm").exists(),
            "no log from the replaced database is left to replay onto the restored one"
        );
        assert_eq!(account_names(dest.path()), vec!["restored".to_string()]);
        assert!(!dest.path().join(RESTORE_STAGED).exists(), "the applied restore is cleared");

        Database::open(dest.path())
            .unwrap()
            .create_account("whatsapp", "after")
            .unwrap();
        assert_eq!(
            account_names(dest.path()),
            vec!["after".to_string(), "restored".to_string()],
            "a write after the restart is kept"
        );
        assert!(!apply_pending_restore(dest.path()).unwrap(), "nothing is applied twice");
    }

    #[test]
    fn a_restore_places_the_secrets_folder_before_the_stores_it_unseals() {
        let src = tempfile::tempdir().unwrap();
        let dest = tempfile::tempdir().unwrap();
        // Every name here sorts after `secrets`, so only the explicit rule can put the key
        // first: `read_dir` order would reach these stores first on most filesystems.
        write(&src.path().join("app.sqlite"), b"catalog");
        write(&src.path().join("config.json"), b"{}");
        write(&src.path().join("gowa/storages/whatsapp.db"), b"sealed");
        write(&src.path().join("connectors/telegram/acc-1/td.bin/db.sqlite"), b"sealed");
        write(
            &src.path().join("secrets/restore-previous-key.enc"),
            b"the key that opens those stores",
        );
        write(&src.path().join("secrets/acc-1.json"), b"a saved login");

        let entries = merge_order(fs::read_dir(src.path()).unwrap().collect::<Result<Vec<_>, _>>().unwrap());
        let names: Vec<String> = entries
            .iter()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names.first().map(String::as_str), Some(SECRETS_DIR), "{names:?}");
        let rest = names[1..].to_vec();
        let mut sorted = rest.clone();
        sorted.sort();
        assert_eq!(rest, sorted, "the rest keep a stable name order: {names:?}");
        let mut steps = Vec::new();
        plan_restore(src.path(), Path::new(""), &mut steps).unwrap();
        let first_move = steps.iter().find_map(|step| match step {
            RestoreStep::Move { path, .. } => Some(path.clone()),
            _ => None,
        });
        assert!(first_move.unwrap().starts_with("secrets/"), "{steps:?}");

        apply_tree(src.path(), dest.path());
        for name in ["secrets/restore-previous-key.enc", "secrets/acc-1.json", "gowa/storages/whatsapp.db"] {
            assert_eq!(
                fs::read(dest.path().join(name)).unwrap(),
                fs::read(src.path().join(name)).unwrap(),
                "{name} is in place"
            );
        }
    }

    #[test]
    fn an_interrupted_restore_resumes_on_the_next_start() {
        let src = tempfile::tempdir().unwrap();
        let dest = tempfile::tempdir().unwrap();
        write(&src.path().join("secrets/acc-1.json"), b"restored login");
        write(&src.path().join("gowa/storages/whatsapp.db"), b"restored store");
        write(&src.path().join("zz/last.json"), b"restored last");
        write(&dest.path().join("gowa/storages/whatsapp.db"), b"old store");
        write(&dest.path().join("gowa/storages/whatsapp.db-wal"), b"old log");
        // A folder where the restore needs a file stops the apply partway.
        fs::create_dir_all(dest.path().join("zz/last.json")).unwrap();

        let mut steps = Vec::new();
        plan_restore(src.path(), Path::new(""), &mut steps).unwrap();
        let staged = dest.path().join(RESTORE_STAGED);
        copy_dir_recursive(src.path(), &staged).unwrap();
        fs::write(
            staged.join(RESTORE_JOURNAL),
            serde_json::to_vec(&RestoreJournal { version: 1, steps }).unwrap(),
        )
        .unwrap();

        let err = apply_pending_restore(dest.path()).unwrap_err();
        assert!(err.contains("zz/last.json"), "{err}");
        assert!(staged.join(RESTORE_JOURNAL).exists(), "the journal waits for the next start");
        assert_eq!(fs::read(dest.path().join("gowa/storages/whatsapp.db")).unwrap(), b"restored store");
        assert!(!dest.path().join("gowa/storages/whatsapp.db-wal").exists());

        fs::remove_dir(dest.path().join("zz/last.json")).unwrap();
        assert!(apply_pending_restore(dest.path()).unwrap());
        assert_eq!(fs::read(dest.path().join("zz/last.json")).unwrap(), b"restored last");
        assert_eq!(fs::read(dest.path().join("secrets/acc-1.json")).unwrap(), b"restored login");
        assert_eq!(fs::read(dest.path().join("gowa/storages/whatsapp.db")).unwrap(), b"restored store");
        assert!(!staged.exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_restore_never_writes_through_a_link_in_the_data_directory() {
        let src = tempfile::tempdir().unwrap();
        let dest = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        write(&src.path().join("gowa/storages/whatsapp.db"), b"restored store");
        std::os::unix::fs::symlink(elsewhere.path(), dest.path().join("gowa")).unwrap();

        let mut steps = Vec::new();
        plan_restore(src.path(), Path::new(""), &mut steps).unwrap();
        let staged = dest.path().join(RESTORE_STAGED);
        copy_dir_recursive(src.path(), &staged).unwrap();
        fs::write(
            staged.join(RESTORE_JOURNAL),
            serde_json::to_vec(&RestoreJournal { version: 1, steps }).unwrap(),
        )
        .unwrap();
        let err = apply_pending_restore(dest.path()).unwrap_err();
        assert!(err.contains("link"), "{err}");
        assert_eq!(dir_entries(elsewhere.path()), Vec::<String>::new(), "nothing landed through the link");
    }

    #[test]
    fn a_restore_imports_only_what_an_export_writes() {
        crate::crypto::use_test_key();
        let staging = tempfile::tempdir().unwrap();
        let root = staging.path().join("shuttle-backup");
        write(&root.join("config.json"), b"{}");
        write(&root.join("gowa/runtime.json"), b"{\"pid\":1}");
        write(&root.join("gowa/gowa.lock"), b"");
        write(&root.join("locks/telegram.pid"), b"1");
        write(&root.join("connectors/telegram/acc-1/td.bin/db.sqlite"), b"store");
        write(&root.join("secrets/acc-1.json"), b"login");
        write(&root.join("secrets/data-key.unused-0011"), b"an old key");
        write(&root.join("unexpected/evil.txt"), b"x");
        write(&root.join("evil.sh"), b"x");
        let output = staging.path().join("bundle.age");
        encrypt_tree(&root, &output);

        let dest = tempfile::tempdir().unwrap();
        restore_backup_bundle(dest.path(), output.to_str().unwrap(), PASSWORD).unwrap();
        apply_pending_restore(dest.path()).unwrap();
        assert_eq!(dir_entries(dest.path()), vec!["config.json", "connectors", "secrets"]);
        assert_eq!(dir_entries(&dest.path().join("secrets")), vec!["acc-1.json"]);
        assert!(dest.path().join("connectors/telegram/acc-1/td.bin/db.sqlite").is_file());
    }

    #[test]
    fn a_restore_keeps_the_bundles_key_in_memory_only() {
        crate::crypto::use_test_key();
        let staging = tempfile::tempdir().unwrap();
        let root = staging.path().join("shuttle-backup");
        write(&root.join("config.json"), b"{}");
        let key = crate::crypto::encode_base64(&TEST_KEY);
        // An older fallback backup carries the key as a file as well as the entry.
        write(&root.join("secrets/data-key"), key.as_bytes());
        write(&root.join(BUNDLE_KEY_ENTRY), key.as_bytes());
        let output = staging.path().join("bundle.age");
        encrypt_tree(&root, &output);

        let dest = tempfile::tempdir().unwrap();
        restore_bundle(dest.path(), output.to_str().unwrap(), PASSWORD, Some(&TEST_KEY)).unwrap();
        assert!(dest.path().join(RESTORE_STAGED).is_dir(), "the restore waits for the restart");
        assert_eq!(files_containing(dest.path(), key.as_bytes()), Vec::<std::path::PathBuf>::new());
        apply_pending_restore(dest.path()).unwrap();
        assert_eq!(files_containing(dest.path(), key.as_bytes()), Vec::<std::path::PathBuf>::new());
        assert!(!dest.path().join("secrets/data-key").exists());
    }

    #[test]
    fn a_truncated_backup_is_refused() {
        // A tar that ends exactly at one 64 KiB age chunk, then padding in a second chunk: the
        // tar reader is done before the cut, so only reading to the authenticated end sees it.
        let mut builder = tar::Builder::new(Vec::new());
        let mut header = tar::Header::new_gnu();
        let body = vec![b'x'; 65536 - 512 * 3];
        header.set_size(body.len() as u64);
        header.set_mode(0o644);
        header.set_entry_type(tar::EntryType::Regular);
        builder
            .append_data(&mut header, "shuttle-backup/config.json", &body[..])
            .unwrap();
        let mut payload = builder.into_inner().unwrap();
        assert_eq!(payload.len(), 65536);
        payload.extend_from_slice(&[0u8; 512]);
        let out_dir = tempfile::tempdir().unwrap();
        let output = out_dir.path().join("cut.age");
        let encryptor =
            Encryptor::with_user_passphrase(SecretString::new(PASSWORD.to_string().into()));
        let mut writer = encryptor
            .wrap_output(fs::File::create(&output).unwrap())
            .unwrap();
        writer.write_all(&payload).unwrap();
        writer.finish().unwrap();
        let full = fs::read(&output).unwrap();
        fs::write(&output, &full[..full.len() - (512 + 16)]).unwrap();

        let dest = tempfile::tempdir().unwrap();
        let err = restore_backup_bundle(dest.path(), output.to_str().unwrap(), PASSWORD).unwrap_err();
        assert!(err.contains("truncated"), "{err}");
        assert_eq!(dir_entries(dest.path()), Vec::<String>::new());
    }

    #[test]
    fn an_export_takes_a_consistent_copy_of_a_database_still_in_its_log() {
        let (src, account) = seeded_data_dir();
        // The app is running: the catalog's newest rows are only in its `-wal`.
        let live = Database::open(src.path()).unwrap();
        live.create_account("whatsapp", "only-in-the-log").unwrap();
        assert!(src.path().join("app.sqlite-wal").exists());
        let work = tempfile::tempdir().unwrap();
        let out_dir = tempfile::tempdir().unwrap();
        let output = out_dir.path().join("backup.age");
        export_to_encrypted_tar(src.path(), output.to_str().unwrap(), PASSWORD, true, false, work.path())
            .unwrap();
        let staged = work.path().join(BUNDLE_ROOT);
        assert!(!staged.join("app.sqlite-wal").exists(), "a snapshot is one file");
        assert!(crate::db::opens_under_key(&staged.join("app.sqlite"), "sqlcipher:app", &TEST_KEY));

        let restored = tempfile::tempdir().unwrap();
        restore_backup_bundle(restored.path(), output.to_str().unwrap(), PASSWORD).unwrap();
        apply_pending_restore(restored.path()).unwrap();
        assert!(account_names(restored.path()).contains(&"only-in-the-log".to_string()));
        assert_eq!(message_count(restored.path(), &account, &TEST_KEY), 1);
        drop(live);
    }

    #[test]
    fn an_export_leaves_tdlib_downloads_behind() {
        let (src, _) = seeded_data_dir();
        write(&src.path().join("connectors/telegram/acc-1/td.bin/db.sqlite"), b"tdlib db");
        write(&src.path().join("connectors/telegram/acc-1/files/photos/1.jpg"), b"photo");
        let out_dir = tempfile::tempdir().unwrap();
        let output = out_dir.path().join("backup.age");
        export_backup_bundle(src.path(), output.to_str().unwrap(), PASSWORD, true, false).unwrap();
        let restored = tempfile::tempdir().unwrap();
        restore_backup_bundle(restored.path(), output.to_str().unwrap(), PASSWORD).unwrap();
        apply_pending_restore(restored.path()).unwrap();
        assert!(restored.path().join("connectors/telegram/acc-1/td.bin/db.sqlite").is_file());
        assert!(!restored.path().join("connectors/telegram/acc-1/files").exists());
    }

    #[test]
    fn backup_round_trips_and_leaves_no_plaintext_archive() {
        let (src, account) = seeded_data_dir();
        write(&src.path().join("config.json"), b"{\"theme\":\"dark\"}");
        write(
            &src.path().join("secrets/acc-1.json"),
            b"{\"token\":\"secret\"}",
        );
        write(&src.path().join("locks/messenger.pid"), b"4242");
        write(&src.path().join("gowa/runtime.json"), b"{\"pid\":4242}");
        write(&src.path().join("gowa/gowa.lock"), b"");
        write(&src.path().join("gowa/anonymous.db"), b"whatsapp-store");

        let out_dir = tempfile::tempdir().unwrap();
        let output = out_dir.path().join("backup.age");
        let work = tempfile::tempdir().unwrap();
        export_to_encrypted_tar(
            src.path(),
            output.to_str().unwrap(),
            PASSWORD,
            true,
            false,
            work.path(),
        )
        .unwrap();

        let encrypted = fs::read(&output).unwrap();
        assert!(
            encrypted.starts_with(b"age-encryption.org/v1"),
            "the bundle on disk is an age file"
        );
        assert!(!looks_like_tar(&encrypted), "the bundle is not a plain tar");
        assert_eq!(
            any_tar_under(work.path()),
            None,
            "staging keeps no plaintext archive"
        );

        let restored = tempfile::tempdir().unwrap();
        restore_backup_bundle(restored.path(), output.to_str().unwrap(), PASSWORD).unwrap();
        apply_pending_restore(restored.path()).unwrap();
        assert_eq!(
            fs::read(restored.path().join("config.json")).unwrap(),
            b"{\"theme\":\"dark\"}"
        );
        assert_eq!(
            fs::read(restored.path().join("secrets/acc-1.json")).unwrap(),
            b"{\"token\":\"secret\"}"
        );
        assert_eq!(
            fs::read(restored.path().join("gowa/anonymous.db")).unwrap(),
            b"whatsapp-store"
        );
        assert!(
            !restored.path().join("locks").exists(),
            "pidfiles are runtime state"
        );
        assert!(
            !restored.path().join("gowa/runtime.json").exists(),
            "GOWA's own state is runtime state"
        );
        assert!(
            !restored.path().join("gowa/gowa.lock").exists(),
            "lock files are runtime state"
        );
        assert!(
            !restored.path().join(BUNDLE_KEY_ENTRY).exists(),
            "the key entry is never merged into the data directory"
        );
        assert_eq!(message_count(restored.path(), &account, &TEST_KEY), 1);
        assert_eq!(calendar_event_count(restored.path(), &TEST_KEY), 1);
    }

    #[test]
    fn restoring_onto_another_install_reseals_its_databases_and_sessions() {
        let (src, account) = seeded_data_dir();
        let session = src
            .path()
            .join("connectors/instagram/acc-1/session.enc");
        crate::crypto::seal_file(
            &session,
            "session:instagram:acc-1",
            br#"{"c_user":"42","xs":"token"}"#,
        )
        .unwrap();
        let journal = src
            .path()
            .join("connectors/email/acc-2/send-journal.enc");
        crate::crypto::seal_file(&journal, "send-journal:email:acc-2", b"{\"sends\":[1]}").unwrap();
        // A machine without a keyring keeps the key as a private file, and a backup carries it.
        write(
            &src.path().join("secrets/data-key"),
            crate::crypto::encode_base64(&TEST_KEY).as_bytes(),
        );

        let out_dir = tempfile::tempdir().unwrap();
        let output = out_dir.path().join("backup.age");
        export_backup_bundle(src.path(), output.to_str().unwrap(), PASSWORD, true, false).unwrap();

        let restored = tempfile::tempdir().unwrap();
        let machine_key = [9u8; 32];
        restore_bundle(
            restored.path(),
            output.to_str().unwrap(),
            PASSWORD,
            Some(&machine_key),
        )
        .unwrap();
        apply_pending_restore(restored.path()).unwrap();

        assert_eq!(message_count(restored.path(), &account, &machine_key), 1);
        assert_eq!(calendar_event_count(restored.path(), &machine_key), 1);
        assert!(
            !crate::db::opens_with_data_key(
                &restored.path().join("calendar").join("calendar.sqlite"),
                crate::db::CALENDAR_DB_PURPOSE,
                &TEST_KEY
            ),
            "the backup's key no longer opens the restored calendar"
        );
        let sealed = restored
            .path()
            .join("connectors/instagram/acc-1/session.enc");
        assert_eq!(
            &crate::crypto::open_file_with(&sealed, "session:instagram:acc-1", &machine_key)
                .unwrap()[..],
            br#"{"c_user":"42","xs":"token"}"#,
            "the restored session opens under this machine's key"
        );
        assert!(
            crate::crypto::open_file_with(&sealed, "session:instagram:acc-1", &TEST_KEY).is_err(),
            "the backup's key no longer opens it"
        );
        assert_eq!(
            &crate::crypto::open_file_with(
                &restored.path().join("connectors/email/acc-2/send-journal.enc"),
                "send-journal:email:acc-2",
                &machine_key
            )
            .expect("the send journal opens under this machine's key")[..],
            b"{\"sends\":[1]}"
        );
        assert!(
            !restored.path().join("secrets/data-key").exists(),
            "the bundle's fallback key file must not override this install's key"
        );
    }

    fn files_containing(dir: &Path, needle: &[u8]) -> Vec<std::path::PathBuf> {
        let mut found = Vec::new();
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            if entry.file_type().unwrap().is_dir() {
                found.extend(files_containing(&path, needle));
            } else if fs::read(&path)
                .map(|b| b.windows(needle.len()).any(|w| w == needle))
                .unwrap_or(false)
            {
                found.push(path);
            }
        }
        found
    }

    #[test]
    fn export_staging_never_holds_the_key_or_the_saved_logins() {
        let (src, _) = seeded_data_dir();
        write(
            &src.path().join("secrets/acc-1.json"),
            b"{\"token\":\"staging-secret\"}",
        );
        let key = crate::crypto::data_key_base64().unwrap();
        let out_dir = tempfile::tempdir().unwrap();

        let work = tempfile::tempdir().unwrap();
        let output = out_dir.path().join("backup.age");
        export_to_encrypted_tar(src.path(), output.to_str().unwrap(), PASSWORD, true, false, work.path())
            .unwrap();
        assert_eq!(files_containing(work.path(), key.as_bytes()), Vec::<std::path::PathBuf>::new());
        assert_eq!(files_containing(work.path(), b"staging-secret"), Vec::<std::path::PathBuf>::new());

        let failed = tempfile::tempdir().unwrap();
        let unwritable = out_dir.path().join("missing-folder").join("backup.age");
        assert!(export_to_encrypted_tar(
            src.path(),
            unwritable.to_str().unwrap(),
            PASSWORD,
            true,
            false,
            failed.path(),
        )
        .is_err());
        assert_eq!(files_containing(failed.path(), key.as_bytes()), Vec::<std::path::PathBuf>::new());
        assert_eq!(files_containing(failed.path(), b"staging-secret"), Vec::<std::path::PathBuf>::new());
    }

    #[test]
    fn a_restore_drops_the_wal_the_replaced_databases_left_behind() {
        let (src, account) = seeded_data_dir();
        let out_dir = tempfile::tempdir().unwrap();
        let output = out_dir.path().join("backup.age");
        export_backup_bundle(src.path(), output.to_str().unwrap(), PASSWORD, true, false).unwrap();

        // This install, under the same key, with its newest pages still only in its WALs: an
        // unclean exit leaves them for the next open to replay.
        let (dest, _) = seeded_data_dir();
        let dest_inbox = dest.path().join("accounts").join(&account).join("inbox.sqlite");
        fs::create_dir_all(dest_inbox.parent().unwrap()).unwrap();
        let live = dest.path().join("live");
        fs::create_dir_all(&live).unwrap();
        let stale = |db: &Path, purpose: &str, sql: &str| {
            let work = live.join(db.file_name().unwrap());
            let conn = crate::db::open_test_db(&work, purpose);
            conn.execute_batch(
                "PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;",
            )
            .unwrap();
            conn.execute_batch(sql).unwrap();
            fs::copy(&work, db).unwrap();
            fs::copy(with_suffix(&work, "-wal"), with_suffix(db, "-wal")).unwrap();
            fs::copy(with_suffix(&work, "-shm"), with_suffix(db, "-shm")).unwrap();
            drop(conn);
        };
        let purpose = format!("sqlcipher:inbox:{account}");
        stale(
            &dest_inbox,
            &purpose,
            "CREATE TABLE IF NOT EXISTS stale (x); INSERT INTO stale VALUES (1);",
        );
        fs::remove_dir_all(&live).unwrap();
        assert!(with_suffix(&dest_inbox, "-wal").exists());

        restore_backup_bundle(dest.path(), output.to_str().unwrap(), PASSWORD).unwrap();

        apply_pending_restore(dest.path()).unwrap();

        for suffix in ["-wal", "-shm"] {
            assert!(
                !with_suffix(&dest_inbox, suffix).exists(),
                "the replaced inbox's {suffix} is gone"
            );
        }
        assert_eq!(message_count(dest.path(), &account, &TEST_KEY), 1);
        let conn = crate::db::open_test_db(&dest_inbox, &purpose);
        let stale_table: i64 = conn
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE name = 'stale'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(stale_table, 0, "nothing from the old WAL reached the restored inbox");
    }

    #[test]
    fn restoring_onto_another_install_keeps_the_backups_key_for_the_connector_stores() {
        let (src, _) = seeded_data_dir();
        write(&src.path().join("gowa/storages/whatsapp.db"), b"sealed under the backup's key");
        write(&src.path().join("gowa/storages/chatstorage.db"), b"sealed under the backup's key");
        write(
            &src.path().join("connectors/telegram/acc-1/td.bin/db.sqlite"),
            b"sealed under the backup's key",
        );
        let out_dir = tempfile::tempdir().unwrap();
        let output = out_dir.path().join("backup.age");
        export_backup_bundle(src.path(), output.to_str().unwrap(), PASSWORD, true, false).unwrap();

        let same = tempfile::tempdir().unwrap();
        restore_bundle(same.path(), output.to_str().unwrap(), PASSWORD, Some(&TEST_KEY)).unwrap();
        apply_pending_restore(same.path()).unwrap();
        assert!(
            !crate::connectors::restore_key::entry_path(same.path()).exists(),
            "a backup made under this install's key needs no re-key"
        );

        let restored = tempfile::tempdir().unwrap();
        let machine_key = [9u8; 32];
        restore_bundle(
            restored.path(),
            output.to_str().unwrap(),
            PASSWORD,
            Some(&machine_key),
        )
        .unwrap();
        apply_pending_restore(restored.path()).unwrap();
        let entry = crate::connectors::restore_key::entry_path(restored.path());
        let plain =
            crate::crypto::open_file_with(&entry, "restore-previous-key", &machine_key).unwrap();
        let entry: serde_json::Value = serde_json::from_slice(&plain).unwrap();
        assert_eq!(entry["keys"][0]["key"], crate::crypto::encode_base64(&TEST_KEY));
        assert_eq!(entry["keys"][0]["pending"], serde_json::json!(["gowa-db", "telegram-db:acc-1"]));
    }

    #[test]
    fn backups_from_the_previous_exporter_still_restore() {
        let staging = tempfile::tempdir().unwrap();
        let root = staging.path().join("shuttle-backup");
        write(&root.join("config.json"), b"{\"old\":true}");
        write(&root.join("accounts/acc-1/inbox.sqlite"), b"old-inbox");

        // The previous exporter buffered the whole tar and encrypted it in one write.
        let mut tar_bytes = Vec::new();
        {
            let mut builder = tar::Builder::new(&mut tar_bytes);
            builder.append_dir_all("shuttle-backup", &root).unwrap();
            builder.finish().unwrap();
        }
        let output = staging.path().join("old-format.age");
        let encryptor =
            Encryptor::with_user_passphrase(SecretString::new(PASSWORD.to_string().into()));
        let mut writer = encryptor
            .wrap_output(fs::File::create(&output).unwrap())
            .unwrap();
        writer.write_all(&tar_bytes).unwrap();
        writer.finish().unwrap();

        let restored = tempfile::tempdir().unwrap();
        restore_backup_bundle(restored.path(), output.to_str().unwrap(), PASSWORD).unwrap();
        apply_pending_restore(restored.path()).unwrap();
        assert_eq!(
            fs::read(restored.path().join("config.json")).unwrap(),
            b"{\"old\":true}"
        );
        assert_eq!(
            fs::read(restored.path().join("accounts/acc-1/inbox.sqlite")).unwrap(),
            b"old-inbox"
        );
    }

    #[test]
    fn a_plaintext_database_in_an_old_bundle_encrypts_on_its_first_open() {
        crate::crypto::use_test_key();
        let staging = tempfile::tempdir().unwrap();
        let root = staging.path().join("shuttle-backup");
        let inbox = root.join("accounts/acc-1/inbox.sqlite");
        fs::create_dir_all(inbox.parent().unwrap()).unwrap();
        {
            let conn = rusqlite::Connection::open(&inbox).unwrap();
            conn.execute_batch(
                "CREATE TABLE messages (id TEXT PRIMARY KEY, conversation_id TEXT NOT NULL,
                    remote_id TEXT, sender_id TEXT, sender_name TEXT, direction TEXT NOT NULL,
                    body TEXT NOT NULL, timestamp TEXT NOT NULL, status TEXT NOT NULL DEFAULT 'pending',
                    metadata TEXT NOT NULL DEFAULT '{}');
                 INSERT INTO messages (id, conversation_id, direction, body, timestamp)
                    VALUES ('m1', 'c1', 'inbound', 'legacy body', '2026-01-01T00:00:00Z');",
            )
            .unwrap();
        }
        let output = staging.path().join("old-plaintext.age");
        encrypt_tree(&root, &output);

        let restored = tempfile::tempdir().unwrap();
        restore_backup_bundle(restored.path(), output.to_str().unwrap(), PASSWORD).unwrap();
        apply_pending_restore(restored.path()).unwrap();
        let restored_inbox = restored.path().join("accounts/acc-1/inbox.sqlite");
        assert_eq!(
            fs::read(&restored_inbox).unwrap()[..15],
            *b"SQLite format 3",
            "no key entry in the bundle means the file stays plaintext until it is opened"
        );

        let conn = crate::db::open_test_db(&restored_inbox, "sqlcipher:inbox:acc-1");
        let body: String = conn
            .query_row("SELECT body FROM messages WHERE id = 'm1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(body, "legacy body");
        drop(conn);
        assert_ne!(
            fs::read(&restored_inbox).unwrap()[..15],
            *b"SQLite format 3",
            "the first open encrypts it"
        );
    }

    #[test]
    fn a_bundle_whose_key_does_not_open_its_databases_is_refused() {
        crate::crypto::use_test_key();
        let staging = tempfile::tempdir().unwrap();
        let root = staging.path().join("shuttle-backup");
        let staging_inbox = staging.path().join("plain.sqlite");
        {
            let conn = rusqlite::Connection::open(&staging_inbox).unwrap();
            conn.execute_batch(
                "CREATE TABLE messages (id TEXT PRIMARY KEY, conversation_id TEXT NOT NULL,
                    remote_id TEXT, sender_id TEXT, sender_name TEXT, direction TEXT NOT NULL,
                    body TEXT NOT NULL, timestamp TEXT NOT NULL, status TEXT NOT NULL DEFAULT 'pending',
                    metadata TEXT NOT NULL DEFAULT '{}');",
            )
            .unwrap();
        }
        let bundle_key = [5u8; 32];
        let inbox = root.join("accounts/acc-1/inbox.sqlite");
        fs::create_dir_all(inbox.parent().unwrap()).unwrap();
        fs::copy(&staging_inbox, &inbox).unwrap();
        crate::db::rewrite_database(
            &inbox,
            "sqlcipher:inbox:acc-1",
            None,
            &bundle_key,
        )
        .unwrap();
        let wrong = crate::crypto::encode_base64(&[6u8; 32]);
        write(&root.join(BUNDLE_KEY_ENTRY), wrong.as_bytes());
        let output = staging.path().join("bad-key.age");
        encrypt_tree(&root, &output);

        let restored = tempfile::tempdir().unwrap();
        let data_dir = restored.path().join("data");
        let err = restore_backup_bundle(&data_dir, output.to_str().unwrap(), PASSWORD).unwrap_err();
        assert!(err.contains("does not open"), "{err}");
        assert_eq!(dir_entries(&data_dir), Vec::<String>::new(), "nothing is staged before the key checks out");
    }

    #[test]
    fn restore_refuses_an_archive_entry_that_escapes_the_data_dir() {
        let mut builder = tar::Builder::new(Vec::new());
        let mut header = tar::Header::new_gnu();
        header.set_size(4);
        header.set_mode(0o644);
        header.set_entry_type(tar::EntryType::Regular);
        header.as_old_mut().name[..14].copy_from_slice(b"../escaped.txt");
        header.set_cksum();
        builder.append(&header, &b"evil"[..]).unwrap();
        let tar_bytes = builder.into_inner().unwrap();

        let out_dir = tempfile::tempdir().unwrap();
        let output = out_dir.path().join("malicious.age");
        let encryptor =
            Encryptor::with_user_passphrase(SecretString::new(PASSWORD.to_string().into()));
        let mut writer = encryptor
            .wrap_output(fs::File::create(&output).unwrap())
            .unwrap();
        writer.write_all(&tar_bytes).unwrap();
        writer.finish().unwrap();

        let restored = tempfile::tempdir().unwrap();
        let data_dir = restored.path().join("data");
        let err = restore_backup_bundle(&data_dir, output.to_str().unwrap(), PASSWORD).unwrap_err();
        assert!(err.contains("escapes the data directory"), "{err}");
        assert!(!restored.path().join("escaped.txt").exists());
        assert_eq!(dir_entries(&data_dir), Vec::<String>::new());
    }
}
