//! Email behaviour of the manager against a stand-in connector: requests are read from the
//! channel a sidecar would read, and answered as one would.

use super::super::{handle_message_event, AppEvent, RunningConnector};
use super::*;
use crate::components::ComponentManager;
use crate::config::ConfigStore;
use crate::db::Database;
use crate::models::{ConversationType, MessageStatus};
use serde_json::{json, Value};
use std::path::Path;
use tokio::sync::{broadcast, mpsc};

struct Fx {
    _dir: tempfile::TempDir,
    manager: Arc<ConnectorManager>,
    events: broadcast::Receiver<AppEvent>,
    requests: mpsc::UnboundedReceiver<String>,
    account: String,
}

fn manager(data_dir: &Path) -> (Arc<ConnectorManager>, broadcast::Receiver<AppEvent>) {
    crate::crypto::use_test_key();
    let db = Arc::new(Database::open(data_dir).unwrap());
    let config = Arc::new(ConfigStore::open(data_dir, db.clone()));
    let (event_tx, events) = broadcast::channel(64);
    let manager = Arc::new(ConnectorManager::new(
        db.clone(),
        config.clone(),
        data_dir.to_path_buf(),
        crate::telemetry::TelemetryManager::new("test", config, db),
        Arc::new(ComponentManager::new(data_dir, event_tx.clone())),
        event_tx,
    ));
    (manager, events)
}

fn fx() -> Fx {
    let dir = tempfile::tempdir().unwrap();
    let (manager, events) = manager(dir.path());
    let account = manager
        .db
        .create_account("email", "Ada Lovelace")
        .unwrap()
        .id;
    manager
        .db
        .update_account_identity(&account, "me@example.org")
        .unwrap();
    let (tx, requests) = mpsc::unbounded_channel();
    let child = tokio::process::Command::new(std::env::current_exe().unwrap())
        .arg("--list")
        .stdout(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    manager.processes.lock().insert(
        "email".into(),
        RunningConnector {
            child,
            tx,
            generation: 0,
            accounts: [account.clone()].into(),
        },
    );
    Fx {
        _dir: dir,
        manager,
        events,
        requests,
        account,
    }
}

impl Fx {
    fn chat(&self, remote: &str, title: &str) -> String {
        self.manager
            .db
            .ensure_conversation(&self.account, remote, title, ConversationType::Direct)
            .unwrap()
            .id
    }

    async fn request(&mut self) -> Value {
        let line = tokio::time::timeout(Duration::from_secs(10), self.requests.recv())
            .await
            .expect("no request reached the connector")
            .unwrap();
        serde_json::from_str(&line).unwrap()
    }

    fn reply(&self, reply: Value) {
        let reply: crate::connectors::protocol::ConnectorResponse =
            serde_json::from_value(reply).unwrap();
        if !self.manager.settle_op(&reply) {
            self.manager.handle_reply(reply, &self.account);
        }
    }

    fn ok(&self, request: &Value, message_id: Option<&str>) {
        self.reply(json!({
            "type": "ok",
            "request_id": request["request_id"],
            "message_id": message_id,
            "account_id": self.account,
        }));
    }

    fn fail(&self, request: &Value, code: Option<&str>) {
        self.reply(json!({
            "type": "error",
            "message": "no",
            "code": code,
            "request_id": request["request_id"],
            "account_id": self.account,
        }));
    }

    fn send(
        &self,
        conv: &str,
        text: &str,
        subject: Option<&str>,
    ) -> tokio::task::JoinHandle<Result<Message, String>> {
        let (manager, account, conv) =
            (self.manager.clone(), self.account.clone(), conv.to_string());
        let (text, subject) = (text.to_string(), subject.map(str::to_string));
        tokio::spawn(async move {
            manager
                .send_email_message(
                    &account,
                    &conv,
                    &text,
                    None,
                    subject.as_deref(),
                    None,
                    Some(vec!["bob@example.org".into()]),
                    None,
                    None,
                    false,
                    false,
                    vec![],
                    EmailExtras::default(),
                    None,
                )
                .await
        })
    }

    fn save_draft(
        &self,
        conv: &str,
        files: Option<Vec<EmailAttachmentInput>>,
    ) -> tokio::task::JoinHandle<Result<Option<String>, String>> {
        let (manager, account, conv) =
            (self.manager.clone(), self.account.clone(), conv.to_string());
        tokio::spawn(async move {
            manager
                .save_email_draft(
                    &account,
                    &conv,
                    None,
                    None,
                    None,
                    None,
                    Some("Plan"),
                    "text",
                    None,
                    None,
                    files,
                    EmailExtras::default(),
                    None,
                )
                .await
        })
    }

    fn mail_event(&self, id: &str, extra: Value) {
        let mut message = json!({
            "id": id,
            "sender_id": "bob@example.org",
            "sender_name": "Bob",
            "timestamp": "2026-12-01T10:00:00Z",
            "from_me": false,
            "text": "plain",
            "email": true,
            "email_subject": "Plan",
        });
        for (key, value) in extra.as_object().unwrap() {
            message[key] = value.clone();
        }
        handle_message_event(
            &self.manager.db,
            &self.manager.config,
            &self.manager.event_tx,
            "message.received",
            &self.account,
            &json!({ "conversation_id": "mail:t", "message": message }),
        );
    }

    fn events(&mut self) -> Vec<AppEvent> {
        std::iter::from_fn(|| self.events.try_recv().ok()).collect()
    }
}

fn file(name: &str) -> EmailAttachmentInput {
    EmailAttachmentInput {
        filename: name.into(),
        mime: None,
        data_base64: "aGk=".into(),
    }
}

#[tokio::test]
async fn a_send_carries_its_deadline_and_sender_name() {
    let mut fx = fx();
    let conv = fx.chat("mail:t", "Plan");
    let before = chrono::Utc::now().timestamp_millis();
    let sending = fx.send(&conv, "hello", Some("Plan"));
    let request = fx.request().await;
    let expires = request["expires_at"].as_i64().unwrap() - before;
    assert!((89_000..=100_000).contains(&expires), "{expires}");
    assert_eq!(request["from_name"], "Ada Lovelace");
    fx.ok(&request, Some("sent@example.org"));
    assert_eq!(sending.await.unwrap().unwrap().status, MessageStatus::Sent);
}

#[test]
fn large_mails_get_longer_and_the_core_outwaits_the_transport() {
    let (start, wait) = send_timing(0);
    assert_eq!(start, Duration::from_secs(90));
    assert!(wait >= start + Duration::from_secs(60));
    let (big_start, big_wait) = send_timing(30_000_000);
    assert!(big_start > start && big_wait > wait);
    assert!(send_timing(usize::MAX / 2).1 <= Duration::from_secs(1200));
}

#[tokio::test]
async fn an_unanswered_send_is_uncertain_until_a_late_ok_makes_it_sent() {
    let mut fx = fx();
    let conv = fx.chat("mail:t", "Plan");
    let sending = fx.send(&conv, "hello", Some("Plan"));
    let request = fx.request().await;
    let id = request["request_id"].as_str().unwrap().to_string();
    // Run the wait out now instead of after minutes.
    let (_keep, rx) = oneshot::channel();
    let err = fx
        .manager
        .await_send(&fx.account, &conv, &id, rx, Duration::from_millis(1))
        .await
        .unwrap_err();
    assert!(err.starts_with("send_uncertain:"), "{err}");
    let row = fx.manager.db.get_message(&conv, &id).unwrap();
    assert_eq!(row.status, MessageStatus::Failed);
    assert_eq!(row.metadata["email_send_uncertain"], true);
    fx.events();

    fx.ok(&request, Some("sent@example.org"));
    let row = fx.manager.db.get_message(&conv, &id).unwrap();
    assert_eq!(row.status, MessageStatus::Sent);
    assert!(row.metadata.get("email_send_uncertain").is_none());
    assert!(fx.events().iter().any(|e| e.kind == "message.updated"));
    sending.abort();
}

#[tokio::test]
async fn retry_keeps_the_request_id_and_resending_an_uncertain_mail_is_deliberate() {
    let mut fx = fx();
    let conv = fx.chat("mail:t", "Plan");
    let sending = fx.send(&conv, "hello", Some("Plan"));
    let first = fx.request().await;
    let id = first["request_id"].as_str().unwrap().to_string();
    fx.fail(&first, None);
    sending.await.unwrap().unwrap_err();

    let (manager, account, chat, row) = (
        fx.manager.clone(),
        fx.account.clone(),
        conv.clone(),
        id.clone(),
    );
    let retry = move |resend: bool| {
        let (manager, account, chat, row) =
            (manager.clone(), account.clone(), chat.clone(), row.clone());
        tokio::spawn(async move { manager.retry_message(&account, &chat, &row, resend).await })
    };
    let again = retry(false);
    let second = fx.request().await;
    assert_eq!(second["request_id"], id.as_str());
    assert_eq!(second["text"], "hello");
    assert_eq!(second["subject"], "Plan");
    fx.fail(&second, Some("send_uncertain"));
    assert!(again
        .await
        .unwrap()
        .unwrap_err()
        .starts_with("send_uncertain:"));

    let err = retry(false).await.unwrap().unwrap_err();
    assert!(err.starts_with("send_uncertain:"), "{err}");
    assert!(
        fx.requests.try_recv().is_err(),
        "nothing may be sent unasked"
    );

    let again = retry(true);
    let third = fx.request().await;
    assert_eq!(third["request_id"], format!("{id}#1"));
    fx.ok(&third, Some("sent@example.org"));
    assert_eq!(again.await.unwrap().unwrap().status, MessageStatus::Sent);
}

#[tokio::test]
async fn a_reply_without_a_subject_keeps_the_thread_subject_and_every_line() {
    let mut fx = fx();
    fx.mail_event("a@x", json!({}));
    let conv = fx
        .manager
        .db
        .get_conversation_by_remote(&fx.account, "mail:t")
        .unwrap()
        .unwrap()
        .id;
    let sending = fx.send(&conv, "Thanks!\nSee you there", None);
    let request = fx.request().await;
    assert_eq!(request["subject"], "Re: Plan");
    assert_eq!(request["text"], "Thanks!\nSee you there");
    fx.ok(&request, Some("sent@example.org"));
    sending.await.unwrap().unwrap();

    let empty = fx.chat("compose:1:bob@example.org", "bob@example.org");
    let sending = fx.send(&empty, "First line\nSecond", None);
    let request = fx.request().await;
    assert_eq!(request["subject"], "");
    assert_eq!(request["text"], "First line\nSecond");
    fx.ok(&request, Some("other@example.org"));
    sending.await.unwrap().unwrap();
}

#[tokio::test]
async fn an_autosave_reuses_the_files_of_the_last_one() {
    let mut fx = fx();
    let conv = fx.chat("mail:t", "Plan");
    let err = fx.save_draft(&conv, None).await.unwrap().unwrap_err();
    assert!(err.starts_with("attachments_needed"), "{err}");

    let saving = fx.save_draft(&conv, Some(vec![file("a.txt")]));
    let request = fx.request().await;
    fx.ok(&request, Some("draft-1"));
    assert_eq!(saving.await.unwrap().unwrap().as_deref(), Some("draft-1"));

    let saving = fx.save_draft(&conv, None);
    let request = fx.request().await;
    assert_eq!(request["attachments"][0]["filename"], "a.txt");
    assert_eq!(request["draft_id"], "draft-1");
    fx.ok(&request, Some("draft-1"));
    saving.await.unwrap().unwrap();
}

#[tokio::test]
async fn a_discard_during_the_first_save_deletes_the_draft_it_creates() {
    let mut fx = fx();
    let conv = fx.chat("mail:t", "Plan");
    let saving = fx.save_draft(&conv, Some(vec![]));
    let save = fx.request().await;
    let (manager, account, chat) = (fx.manager.clone(), fx.account.clone(), conv.clone());
    let discarding = tokio::spawn(async move { manager.delete_email_draft(&account, &chat).await });
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        fx.requests.try_recv().is_err(),
        "the delete waits for the save"
    );
    fx.ok(&save, Some("draft-1"));
    let delete = fx.request().await;
    assert_eq!(delete["draft_id"], "draft-1");
    fx.ok(&delete, None);
    saving.await.unwrap().unwrap();
    discarding.await.unwrap().unwrap();
}

#[tokio::test]
async fn a_save_overtaken_by_a_discard_does_nothing() {
    let mut fx = fx();
    let conv = fx.chat("mail:t", "Plan");
    let held = fx.manager.mail.lock(&conv).lock_owned().await;
    let saving = fx.save_draft(&conv, Some(vec![file("a.txt")]));
    tokio::time::sleep(Duration::from_millis(50)).await;
    fx.manager.mail.supersede(&conv);
    drop(held);
    assert_eq!(saving.await.unwrap(), Ok(None));
    assert!(fx.requests.try_recv().is_err());
    assert!(fx.manager.mail.attachments(&conv).is_none());
}

#[test]
fn the_draft_cache_is_bounded() {
    let state = MailState::default();
    for i in 0..DRAFT_CACHE_ENTRIES + 1 {
        state.keep_attachments("a", &i.to_string(), &[file("a")]);
    }
    assert!(state.attachments("0").is_none());
    assert!(state.attachments("1").is_some());
    state.forget_account("a");
    assert!(state.attachments("1").is_none());
}

#[tokio::test]
async fn a_forward_sends_the_original_files_or_nothing() {
    let mut fx = fx();
    let conv = fx.chat("mail:t", "Plan");
    fx.mail_event(
        "a@x",
        json!({ "email_attachments": [
            { "index": 0, "filename": "a.txt", "mime": "text/plain", "size": 2 },
            { "index": 1, "filename": "b.txt", "mime": "text/plain", "size": 2 },
        ]}),
    );
    let original = fx
        .manager
        .db
        .message_page(&conv, &crate::models::MessageAnchor::Newest, 10);
    let original = original.unwrap().messages[0].id.clone();
    let forward = |skip: &'static [usize]| {
        let (manager, account, conv, original) = (
            fx.manager.clone(),
            fx.account.clone(),
            conv.clone(),
            original.clone(),
        );
        tokio::spawn(async move {
            manager
                .send_email_message(
                    &account,
                    &conv,
                    "fyi",
                    None,
                    Some("Fwd: Plan"),
                    None,
                    Some(vec!["carol@example.org".into()]),
                    None,
                    None,
                    false,
                    false,
                    vec![],
                    EmailExtras::default(),
                    Some((&original, skip)),
                )
                .await
        })
    };
    let err = forward(&[]).await.unwrap().unwrap_err();
    assert!(err.contains("a.txt"), "{err}");
    assert!(fx.requests.try_recv().is_err());
    let stored = fx
        .manager
        .db
        .message_page(&conv, &crate::models::MessageAnchor::Newest, 10);
    assert_eq!(stored.unwrap().messages.len(), 1);

    let cached = fx._dir.path().join("b.bin");
    std::fs::write(&cached, b"hi").unwrap();
    fx.mail_event(
        "a@x#att1",
        json!({
            "text": "b.txt", "email_attachment_of": "a@x", "email_attachment_index": 1,
            "media_type": "document", "media_path": cached.to_string_lossy(),
        }),
    );
    let sending = forward(&[0]);
    let request = fx.request().await;
    assert_eq!(request["attachments"].as_array().unwrap().len(), 1);
    assert_eq!(request["attachments"][0]["filename"], "b.txt");
    assert_eq!(request["attachments"][0]["data_base64"], "aGk=");
    fx.ok(&request, Some("sent@example.org"));
    sending.await.unwrap().unwrap();
}

#[tokio::test]
async fn forwarding_an_unsynced_mail_with_files_is_an_error() {
    let fx = fx();
    let mail = ForwardEmail {
        conversation_id: fx.chat("mail:t", "Plan"),
        remote_id: None,
        subject: String::new(),
        from: String::new(),
        to: String::new(),
        cc: String::new(),
        date: chrono::Utc::now(),
        html: None,
        text: String::new(),
        attachments: vec![ForwardAttachment {
            index: 0,
            filename: "a.txt".into(),
            mime: String::new(),
        }],
    };
    let err = fx
        .manager
        .original_attachments(&mail, &[])
        .await
        .unwrap_err();
    assert!(err.contains("a.txt"), "{err}");
    assert!(fx
        .manager
        .original_attachments(&mail, &[0])
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn an_account_error_is_cleared_by_the_next_connected_status() {
    let fx = fx();
    let status = || fx.manager.db.get_account(&fx.account).unwrap().status;
    fx.reply(json!({ "type": "error", "message": "sign-in failed", "account_id": fx.account }));
    assert_eq!(status(), crate::models::AccountStatus::Error);
    fx.reply(json!({ "type": "status", "account_id": fx.account, "status": "connected" }));
    assert_eq!(status(), crate::models::AccountStatus::Connected);
}

#[tokio::test]
async fn a_refresh_that_changes_the_preview_updates_the_chat_list() {
    let mut fx = fx();
    fx.mail_event("a@x", json!({}));
    fx.events();
    fx.mail_event(
        "a@x",
        json!({ "text": "better text", "email_html": "<p>better</p>" }),
    );
    let events = fx.events();
    let updated = events
        .iter()
        .find(|e| e.kind == "conversation.updated")
        .expect("the chat list is told");
    assert_eq!(
        updated.payload["conversation"]["last_message_preview"],
        "better text"
    );
    assert!(events.iter().any(|e| e.kind == "message.updated"));
}

#[tokio::test]
async fn account_settings_are_validated_and_reach_the_sender_checks() {
    let fx = fx();
    let set = |settings| fx.manager.set_email_account_settings(&fx.account, settings);
    let with = |aliases: &[&str]| EmailAccountSettings {
        aliases: aliases.iter().map(|a| a.to_string()).collect(),
        ..Default::default()
    };
    assert!(set(with(&["Bob <bob@example.org>"])).is_err());
    assert!(set(with(&["a@b.org, c@d.org"])).is_err());
    assert!(set(EmailAccountSettings {
        signature_html: "x".repeat(SIGNATURE_LIMIT + 1),
        ..Default::default()
    })
    .is_err());
    let account = || fx.manager.db.get_account(&fx.account).unwrap();
    assert!(fx
        .manager
        .sender_address(&account(), Some("sales@example.org"))
        .is_err());
    fx.manager
        .pending_sends
        .lock()
        .insert("busy".into(), oneshot::channel().0);
    set(with(&[" Sales@Example.org "])).unwrap();
    assert_eq!(
        fx.manager
            .get_email_account_settings(&fx.account)
            .unwrap()
            .aliases,
        ["sales@example.org"]
    );
    assert_eq!(
        fx.manager
            .sender_address(&account(), Some("sales@example.org")),
        Ok(Some("sales@example.org".into()))
    );
    assert_eq!(
        fx.manager
            .sender_address(&account(), Some("ME@example.org")),
        Ok(None)
    );
    let sign_in = fx
        .manager
        .authenticate_request(
            "email",
            &fx.account,
            json!({ "shared_mailbox": "team@x.org" }),
        )
        .unwrap();
    let credentials = serde_json::to_value(sign_in).unwrap()["credentials"].clone();
    assert_eq!(credentials["aliases"], json!(["sales@example.org"]));
    assert_eq!(credentials["display_name"], "Ada Lovelace");
    assert_eq!(credentials["shared_mailbox"], "team@x.org");
}

#[tokio::test]
async fn answering_an_invite_records_the_answer() {
    let mut fx = fx();
    fx.mail_event(
        "a@x",
        json!({ "email_invite": { "ics": "BEGIN:VCALENDAR" } }),
    );
    let conv = fx.chat("mail:t", "Plan");
    let page = fx
        .manager
        .db
        .message_page(&conv, &crate::models::MessageAnchor::Newest, 10);
    let message = page.unwrap().messages[0].id.clone();
    let (manager, chat, id) = (fx.manager.clone(), conv.clone(), message.clone());
    let answering =
        tokio::spawn(async move { manager.respond_email_invite(&chat, &id, "accepted").await });
    let request = fx.request().await;
    assert_eq!(request["type"], "respond_invite");
    assert_eq!(request["ics"], "BEGIN:VCALENDAR");
    fx.ok(&request, None);
    answering.await.unwrap().unwrap();
    let row = fx.manager.db.get_message(&conv, &message).unwrap();
    assert_eq!(row.metadata["email_invite_response"], "accepted");
}

#[tokio::test]
async fn unsubscribe_refuses_links_that_are_not_public_https() {
    for url in [
        "http://example.org/u",
        "https://127.0.0.1/u",
        "https://[::1]/u",
        "https://10.0.0.8/u",
        "https://192.168.1.1/u",
        "https://169.254.169.254/latest",
        "https://localhost/u",
        "https://user:pw@93.184.216.34/u",
        "file:///etc/passwd",
    ] {
        assert!(public_https(url).await.is_err(), "{url}");
    }
    assert!(public_https("https://93.184.216.34/u").await.is_ok());
}

/// Answer one HTTP request with `status` and return what was asked.
async fn one_request(status: &'static str) -> (reqwest::Url, tokio::task::JoinHandle<String>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/u", listener.local_addr().unwrap());
    let served = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut got = Vec::new();
        let mut buf = [0; 1024];
        while !String::from_utf8_lossy(&got).contains("List-Unsubscribe=One-Click") {
            let n = socket.read(&mut buf).await.unwrap();
            assert!(n > 0);
            got.extend_from_slice(&buf[..n]);
        }
        let reply = format!(
            "HTTP/1.1 {status}\r\nLocation: http://127.0.0.2/x\r\nContent-Length: 0\r\n\r\n"
        );
        socket.write_all(reply.as_bytes()).await.unwrap();
        String::from_utf8_lossy(&got).to_lowercase()
    });
    (url.parse().unwrap(), served)
}

#[tokio::test]
async fn one_click_posts_without_credentials_and_follows_no_redirect() {
    let (url, served) = one_request("200 OK").await;
    let done = post_one_click(&unsubscribe_client(None).unwrap(), url)
        .await
        .unwrap();
    assert!(done.done && done.open_url.is_none());
    let asked = served.await.unwrap();
    assert!(asked.starts_with("post /u "), "{asked}");
    assert!(!asked.contains("cookie:") && !asked.contains("authorization:"));

    let (url, served) = one_request("302 Found").await;
    let moved = post_one_click(&unsubscribe_client(None).unwrap(), url.clone())
        .await
        .unwrap();
    assert!(!moved.done);
    assert_eq!(moved.open_url.as_deref(), Some(url.as_str()));
    served.await.unwrap();
}

#[test]
fn mailto_unsubscribe_links_are_read() {
    assert_eq!(
        parse_mailto("mailto:off+id@list.example?subject=Stop%20it&body=a%26b"),
        Some(("off+id@list.example".into(), "Stop it".into(), "a&b".into()))
    );
    assert_eq!(parse_mailto("https://example.org"), None);
}

#[tokio::test]
async fn unsubscribing_by_mail_sends_the_requested_message() {
    let mut fx = fx();
    fx.mail_event(
        "a@x",
        json!({ "email_unsubscribe": { "mailto": "mailto:off@list.example?subject=Stop" } }),
    );
    let conv = fx.chat("mail:t", "Plan");
    let page = fx
        .manager
        .db
        .message_page(&conv, &crate::models::MessageAnchor::Newest, 10);
    let message = page.unwrap().messages[0].id.clone();
    let manager = fx.manager.clone();
    let leaving = tokio::spawn(async move { manager.unsubscribe_email(&conv, &message).await });
    let request = fx.request().await;
    assert_eq!(request["to"], json!(["off@list.example"]));
    assert_eq!(request["subject"], "Stop");
    fx.ok(&request, Some("u@x"));
    assert!(leaving.await.unwrap().unwrap().done);
}

#[tokio::test]
async fn a_draft_created_after_its_save_was_given_up_on_is_not_left_behind() {
    let mut fx = fx();
    let conv = fx.chat("mail:t", "Plan");
    let give_up = |request_id: &str| {
        fx.manager.mail.late_drafts.lock().insert(
            request_id.into(),
            (
                fx.account.clone(),
                conv.clone(),
                fx.manager.mail.epoch(&conv),
            ),
        );
    };
    give_up("kept");
    fx.reply(json!({ "type": "ok", "request_id": "kept", "message_id": "draft-1" }));
    let stored = fx.manager.db.get_conversation(&conv).unwrap();
    assert_eq!(stored.metadata["email_draft_id"], "draft-1");

    give_up("stale");
    fx.manager.mail.supersede(&conv);
    fx.reply(json!({ "type": "ok", "request_id": "stale", "message_id": "draft-2" }));
    let request = fx.request().await;
    assert_eq!(request["type"], "delete_draft");
    assert_eq!(request["draft_id"], "draft-2");
}

#[tokio::test]
async fn a_plain_send_returns_before_the_server_answers() {
    let mut fx = fx();
    let conv = fx.chat("mail:t", "Plan");
    let sent = fx
        .manager
        .send_message(&fx.account, &conv, "see you", None, false)
        .await
        .unwrap();
    assert_eq!(sent.status, MessageStatus::Pending);
    let request = fx.request().await;
    fx.ok(&request, Some("sent@example.org"));
    let row = fx.manager.db.get_message(&conv, &sent.id).unwrap();
    assert_eq!(row.status, MessageStatus::Sent);
}

#[tokio::test]
async fn the_send_journal_is_sealed_per_account_and_handed_back_on_connect() {
    let mut fx = fx();
    let data_dir = fx.manager.data_dir.clone();
    let journal = |manager: &ConnectorManager, connector: &str, account: &str| match manager
        .authenticate_request(connector, account, json!({}))
        .unwrap()
    {
        ConnectorRequest::Authenticate { send_journal, .. } => send_journal,
        _ => unreachable!(),
    };
    assert_eq!(journal(&fx.manager, "email", &fx.account).as_deref(), Some(""));

    let data = crate::crypto::encode_base64(b"{\"sent\":[\"req-1\"]}");
    fx.manager
        .save_send_journal("email", &fx.account, &data)
        .unwrap();
    let path = super::super::send_journal_path(&data_dir, &fx.account);
    let stored = std::fs::read(&path).unwrap();
    assert!(!String::from_utf8_lossy(&stored).contains("req-1"));
    assert!(super::super::load_session(&data_dir, "email", &fx.account).is_none());
    assert_eq!(journal(&fx.manager, "email", &fx.account), Some(data.clone()));

    let other = fx.manager.db.create_account("telegram", "T").unwrap().id;
    assert_eq!(journal(&fx.manager, "telegram", &other), None);
    assert!(fx.manager.save_send_journal("email", &other, &data).is_err());
    assert!(fx.manager.save_send_journal("telegram", &other, &data).is_err());
    assert!(fx
        .manager
        .save_send_journal("email", "../../escape", &data)
        .is_err());
    let huge = crate::crypto::encode_base64(&vec![0u8; 1024 * 1024 + 1]);
    assert!(fx
        .manager
        .save_send_journal("email", &fx.account, &huge)
        .is_err());
    assert_eq!(journal(&fx.manager, "email", &fx.account), Some(data));

    fx.requests.close();
    assert!(super::super::wipe_account_files(&data_dir, &fx.account, "email").is_empty());
    assert!(!path.exists());
}

#[test]
fn a_mailto_link_cannot_write_a_whole_mail() {
    let link = format!(
        "mailto:off@list.example,boss@corp.example?cc=x@y.example&subject={}%0D%0ABcc:%20z&body={}%00%1B%0Aend",
        "s".repeat(300),
        "b".repeat(900),
    );
    let (to, subject, body) = parse_mailto(&link).unwrap();
    assert_eq!(to, "off@list.example");
    assert_eq!(subject.chars().count(), 200);
    assert!(!subject.contains(['\r', '\n']));
    assert_eq!(body.chars().count(), 500);
    let (_, _, body) = parse_mailto("mailto:a@b.example?body=one%0D%0Atwo%00%1B").unwrap();
    assert_eq!(body, "one\ntwo");
}

#[tokio::test]
async fn a_late_error_of_an_earlier_attempt_leaves_the_new_one_waiting() {
    let mut fx = fx();
    let conv = fx.chat("mail:t", "Plan");
    let sending = fx.send(&conv, "hello", Some("Plan"));
    let first = fx.request().await;
    let id = first["request_id"].as_str().unwrap().to_string();
    let (_keep, rx) = oneshot::channel();
    fx.manager
        .await_send(&fx.account, &conv, &id, rx, Duration::from_millis(1))
        .await
        .unwrap_err();
    sending.abort();
    let (manager, account, chat, row) = (
        fx.manager.clone(),
        fx.account.clone(),
        conv.clone(),
        id.clone(),
    );
    let again =
        tokio::spawn(async move { manager.retry_message(&account, &chat, &row, true).await });
    let second = fx.request().await;
    assert_eq!(second["request_id"], format!("{id}#1"));
    fx.fail(&first, None);
    assert_eq!(
        fx.manager.db.get_message(&conv, &id).unwrap().status,
        MessageStatus::Pending,
        "the old attempt's error must not fail the new one"
    );
    fx.ok(&second, Some("sent@example.org"));
    assert_eq!(again.await.unwrap().unwrap().status, MessageStatus::Sent);
}

#[tokio::test]
async fn aliases_saved_during_a_send_reach_the_connector_once_it_settles() {
    let mut fx = fx();
    let conv = fx.chat("mail:t", "Plan");
    let sending = fx.send(&conv, "hello", Some("Plan"));
    let request = fx.request().await;
    fx.manager
        .set_email_account_settings(
            &fx.account,
            EmailAccountSettings {
                aliases: vec!["sales@example.org".into()],
                ..Default::default()
            },
        )
        .unwrap();
    assert!(fx.requests.try_recv().is_err(), "not while the send is waiting");
    fx.ok(&request, Some("sent@example.org"));
    sending.await.unwrap().unwrap();
    let sign_in = fx.request().await;
    assert_eq!(sign_in["type"], "authenticate");
    assert_eq!(sign_in["credentials"]["aliases"], json!(["sales@example.org"]));
}

#[tokio::test]
async fn our_own_mail_edited_elsewhere_is_taken_but_nobody_else_can_replace_it() {
    let fx = fx();
    let mine = json!({ "from_me": true, "sender_id": "me@example.org", "text": "first" });
    fx.mail_event("d@x", mine);
    let conv = fx.chat("mail:t", "Plan");
    let stored = || {
        let page = fx
            .manager
            .db
            .message_page(&conv, &crate::models::MessageAnchor::Newest, 10)
            .unwrap();
        assert_eq!(page.messages.len(), 1);
        page.messages[0].clone()
    };
    fx.mail_event(
        "d@x",
        json!({ "from_me": true, "sender_id": "alias@example.org", "text": "second", "email_subject": "New plan" }),
    );
    assert_eq!(stored().body, "second");
    assert_eq!(stored().metadata["email_subject"], "New plan");
    fx.mail_event("d@x", json!({ "text": "forged" }));
    assert_eq!(stored().body, "second");
}

fn send_as(
    fx: &Fx,
    conv: &str,
    id: &str,
) -> tokio::task::JoinHandle<Result<Message, String>> {
    let (manager, account, conv, id) = (
        fx.manager.clone(),
        fx.account.clone(),
        conv.to_string(),
        id.to_string(),
    );
    tokio::spawn(async move {
        manager
            .send_email_message(
                &account,
                &conv,
                "hello",
                None,
                Some("Plan"),
                None,
                Some(vec!["bob@example.org".into()]),
                None,
                None,
                false,
                false,
                vec![],
                EmailExtras {
                    client_message_id: Some(id),
                    ..Default::default()
                },
                None,
            )
            .await
    })
}

#[tokio::test]
async fn asking_twice_for_the_same_send_sends_once() {
    let mut fx = fx();
    let conv = fx.chat("mail:t", "Plan");
    assert!(send_as(&fx, &conv, "not-a-uuid").await.unwrap().is_err());
    let id = Uuid::new_v4().to_string();
    let first = send_as(&fx, &conv, &id);
    let request = fx.request().await;
    assert_eq!(request["request_id"], id.as_str());
    let second = send_as(&fx, &conv, &id);
    fx.ok(&request, Some("sent@example.org"));
    first.await.unwrap().unwrap();
    assert_eq!(second.await.unwrap().unwrap().id, id);
    let again = send_as(&fx, &conv, &id).await.unwrap().unwrap();
    assert_eq!(again.status, MessageStatus::Sent);
    assert!(fx.requests.try_recv().is_err(), "nothing was sent again");

    let failed = Uuid::new_v4().to_string();
    let sending = send_as(&fx, &conv, &failed);
    let request = fx.request().await;
    fx.fail(&request, None);
    sending.await.unwrap().unwrap_err();
    let err = send_as(&fx, &conv, &failed).await.unwrap().unwrap_err();
    assert!(!err.starts_with("send_uncertain:"), "{err}");
    assert!(fx.requests.try_recv().is_err());
}

#[tokio::test]
async fn a_send_is_found_by_its_id_after_the_synced_copy_took_its_row() {
    let mut fx = fx();
    let conv = fx.chat("mail:t", "Plan");
    let id = Uuid::new_v4().to_string();
    assert_eq!(fx.manager.find_sent_message(&fx.account, &id).unwrap().map(|m| m.id), None);
    let sending = send_as(&fx, &conv, &id);
    let request = fx.request().await;
    fx.mail_event(
        "sent@example.org",
        json!({ "from_me": true, "sender_id": "me@example.org", "text": "hello" }),
    );
    fx.ok(&request, Some("sent@example.org"));
    sending.await.unwrap().unwrap();
    let found = fx
        .manager
        .find_sent_message(&fx.account, &id)
        .unwrap()
        .expect("the echo is still known by the send's id");
    assert_eq!(found.status, MessageStatus::Sent);
    assert!(send_as(&fx, &conv, &id).await.unwrap().is_ok());
    assert!(fx.requests.try_recv().is_err());
}

#[tokio::test]
async fn a_provider_draft_of_a_forward_carries_the_files_that_can_be_had() {
    let mut fx = fx();
    let conv = fx.chat("mail:t", "Plan");
    fx.mail_event(
        "a@x",
        json!({ "email_attachments": [
            { "index": 0, "filename": "a.txt", "mime": "text/plain", "size": 2 },
            { "index": 1, "filename": "b.txt", "mime": "text/plain", "size": 2 },
        ]}),
    );
    let original = fx
        .manager
        .db
        .message_page(&conv, &crate::models::MessageAnchor::Newest, 10)
        .unwrap()
        .messages[0]
        .id
        .clone();
    let cached = fx._dir.path().join("b.bin");
    std::fs::write(&cached, b"hi").unwrap();
    fx.mail_event(
        "a@x#att1",
        json!({
            "text": "b.txt", "email_attachment_of": "a@x", "email_attachment_index": 1,
            "media_type": "document", "media_path": cached.to_string_lossy(),
        }),
    );
    let (manager, account, chat) = (fx.manager.clone(), fx.account.clone(), conv.clone());
    let save = |files: Option<Vec<EmailAttachmentInput>>| {
        let (manager, account, conv, original) = (
            manager.clone(),
            account.clone(),
            chat.clone(),
            original.clone(),
        );
        tokio::spawn(async move {
            manager
                .save_email_draft(
                    &account,
                    &conv,
                    None,
                    None,
                    None,
                    None,
                    Some("Fwd: Plan"),
                    "fyi",
                    None,
                    None,
                    files,
                    EmailExtras::default(),
                    Some((&original, &[])),
                )
                .await
        })
    };
    let names = |request: &Value| -> Vec<String> {
        request["attachments"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a["filename"].as_str().unwrap().to_string())
            .collect()
    };
    for files in [Some(vec![file("own.txt")]), None] {
        let saving = save(files);
        let request = fx.request().await;
        assert_eq!(request["type"], "save_draft");
        assert_eq!(names(&request), ["own.txt", "b.txt"]);
        fx.ok(&request, Some("draft-1"));
        saving.await.unwrap().unwrap();
    }

    // The first file starts downloading; a send or discard must not wait for it.
    fx.mail_event(
        "a@x#att0",
        json!({
            "text": "a.txt", "email_attachment_of": "a@x", "email_attachment_index": 0,
            "media_type": "document",
        }),
    );
    let saving = save(None);
    assert_eq!(fx.request().await["type"], "download_media");
    fx.manager.mail.supersede(&conv);
    let outcome = tokio::time::timeout(Duration::from_secs(5), saving)
        .await
        .expect("the save gave up")
        .unwrap();
    assert_eq!(outcome, Ok(None));
}

#[tokio::test]
async fn an_unanswered_scheduled_mail_does_not_hold_back_other_chats_or_go_twice() {
    let mut fx = fx();
    let busy = Arc::default();
    for (remote, title) in [("mail:one", "One"), ("mail:two", "Two")] {
        let dest = fx.chat(remote, title);
        fx.manager
            .db
            .schedule_message(&crate::models::ScheduleMessageDraft {
                source_account_id: None,
                source_conversation_id: None,
                source_message_id: None,
                dest_account_id: fx.account.clone(),
                dest_conversation_id: dest,
                body: title.into(),
                send_at: "2000-01-01T00:00:00+00:00".into(),
                forward: false,
            })
            .unwrap();
    }
    let db = fx.manager.db.clone();
    let pending = || db.list_scheduled_messages(true).unwrap();
    fx.manager.send_due_scheduled(&busy).await;
    let requests = [fx.request().await, fx.request().await];
    assert!(
        pending().iter().all(|m| !m.sent),
        "not sent until the server says so"
    );
    fx.manager.send_due_scheduled(&busy).await;
    let ids: Vec<&str> = requests.iter().map(|r| r["request_id"].as_str().unwrap()).collect();
    for msg in pending() {
        assert!(ids.contains(&msg.id.as_str()), "sent under its own id");
    }
    fx.ok(&requests[0], Some("one@example.org"));
    fx.fail(&requests[1], Some("send_uncertain"));
    for _ in 0..500 {
        if pending().iter().all(|m| m.sent || m.failed) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let state = |id: &str| {
        let m = pending().into_iter().find(|m| m.id == id).unwrap();
        (m.sent, m.failed)
    };
    assert_eq!(state(ids[0]), (true, false));
    assert_eq!(state(ids[1]), (false, true));
    fx.manager.send_due_scheduled(&busy).await;
    assert!(fx.requests.try_recv().is_err(), "nothing was sent again");
}

#[tokio::test]
async fn a_scheduled_mail_cancelled_while_it_waits_its_turn_is_not_sent() {
    let mut fx = fx();
    let dest = fx.chat("mail:one", "One");
    let schedule = |body: &str| {
        fx.manager
            .db
            .schedule_message(&crate::models::ScheduleMessageDraft {
                source_account_id: None,
                source_conversation_id: None,
                source_message_id: None,
                dest_account_id: fx.account.clone(),
                dest_conversation_id: dest.clone(),
                body: body.into(),
                send_at: "2000-01-01T00:00:00+00:00".into(),
                forward: false,
            })
            .unwrap()
    };
    let (_, cancelled, edited) = (schedule("first"), schedule("cancelled"), schedule("before"));
    let busy = Arc::default();
    fx.manager.send_due_scheduled(&busy).await;
    let first = fx.request().await;
    fx.manager.db.delete_scheduled_message(&cancelled.id).unwrap();
    fx.manager
        .db
        .update_scheduled_message(&edited.id, Some("after"), None)
        .unwrap();
    fx.ok(&first, Some("one@example.org"));
    let second = fx.request().await;
    assert_eq!(second["request_id"], edited.id.as_str());
    assert!(second["text"].as_str().unwrap().contains("after"), "{second}");
}

#[tokio::test]
async fn a_scheduled_mail_that_left_before_a_restart_is_not_sent_again() {
    let mut fx = fx();
    let conv = fx.chat("mail:t", "Plan");
    let msg = fx
        .manager
        .db
        .schedule_message(&crate::models::ScheduleMessageDraft {
            source_account_id: None,
            source_conversation_id: None,
            source_message_id: None,
            dest_account_id: fx.account.clone(),
            dest_conversation_id: conv.clone(),
            body: "hello".into(),
            send_at: "2000-01-01T00:00:00+00:00".into(),
            forward: false,
        })
        .unwrap();
    // The row exists but the schedule was never marked, as after a crash mid-send.
    let sending = send_as(&fx, &conv, &msg.id);
    let request = fx.request().await;
    fx.ok(&request, Some("sent@example.org"));
    sending.await.unwrap().unwrap();
    fx.manager.send_due_scheduled(&Arc::default()).await;
    for _ in 0..500 {
        if fx.manager.db.due_scheduled_messages().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let all = fx.manager.db.list_scheduled_messages(true).unwrap();
    assert!(all[0].sent);
    assert!(fx.requests.try_recv().is_err());
}
