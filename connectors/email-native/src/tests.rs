use super::*;
use io_gmail::v1::client::GmailClientStd;
use io_msgraph::v1::client::MsgraphClientStd;
use std::collections::VecDeque;
use std::io::{Cursor, Read, Write};

// Feed each real Pimalaya client one HTTP response per request.
struct Replay(VecDeque<Cursor<Vec<u8>>>, Arc<std::sync::Mutex<Vec<u8>>>);
impl Replay {
    fn new(pages: Vec<Value>) -> Self {
        Self(pages.into_iter().map(|page| {
            let body = page.to_string();
            let headers = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n", body.len());
            Cursor::new((headers + &body).into_bytes())
        }).collect(),Default::default())
    }
}
impl Read for Replay {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        while let Some(front) = self.0.front_mut() {
            if front.position() == 0 && front.get_ref().starts_with(b"* ") {
                let wire = self.1.lock().unwrap();
                let tag = String::from_utf8_lossy(&wire)
                    .lines()
                    .last()
                    .unwrap()
                    .split_whitespace()
                    .next()
                    .unwrap()
                    .to_owned();
                front
                    .get_mut()
                    .extend_from_slice(format!("{tag} OK done\r\n").as_bytes());
            }
            let n = front.read(buf)?;
            if n != 0 {
                return Ok(n);
            }
            self.0.pop_front();
        }
        Ok(0)
    }
}
impl Write for Replay {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.1.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
#[test]
fn gmail_combines_paginated_labels_and_preserves_unlabelled_mail() -> Result<()> {
    let msg = json!({"id":"1","threadId":"a"});
    let stream = Replay::new(vec![
        json!({"emailAddress":"user@example.org"}),
        json!({"labels":[{"id":"INBOX","name":"Inbox"},{"id":"UNREAD","name":"Unread"}]}),
        json!({"messages":[msg],"nextPageToken":"next"}),
        json!({"messages":[{"id":"2"}]}),
        json!({"messages":[msg,{"id":"2"},{"id":"3"}]}),
        json!({"messages":[msg]}),
        json!({"drafts":[]}),
        json!({"raw":"YWJj"}),
        json!({"id":"1"}),
        json!({"id":"sent"}),
    ]);
    let requests = stream.1.clone();
    let mut p = Provider::Gmail(GmailClientStd::new(stream, "test", Default::default()));
    assert_eq!(p.identity(&Value::Null)?, "user@example.org");
    let mailbox = p.snapshot(chrono::NaiveDate::from_ymd_opt(2025, 1, 1), &mut Default::default(), &mut no_pulse)?;
    let rows = &mailbox.entries;
    let wire = String::from_utf8(requests.lock().unwrap().clone())?;
    assert_eq!(wire.matches("after%3A1735689599").count(), 4, "{wire}");
    assert_eq!(rows.len(), 3);
    assert!(!rows[0].read);
    assert_eq!(rows[0].thread.as_deref(), Some("a"));
    assert!(rows[1].read);
    assert!(rows[2].folders.contains(&"__archive__".to_string()));
    assert!(rows[2].folders.contains(&"__all__".to_string()));
    assert!(rows[0].folders.contains(&"INBOX".to_string()));
    assert!(mailbox
        .folders
        .iter()
        .any(|f| f["id"] == "INBOX" && f["role"] == "inbox"));
    assert!(mailbox
        .folders
        .iter()
        .any(|f| f["role"] == "all" && f["total"] == 3));
    assert!(mailbox
        .folders
        .iter()
        .any(|f| f["role"] == "archive" && f["total"] == 1));
    assert_eq!(p.raw(&rows[0])?, b"abc");
    let Provider::Gmail(g) = &mut p else { unreachable!() };
    crate::provider::gmail_set_seen(g, &[rows[0].key.clone()], true)?;
    p.send(b"test", None)
}
fn no_pulse() -> Result<()> {
    Ok(())
}
#[test]
fn graph_follows_next_link_and_updates_read_state() -> Result<()> {
    let stream = Replay::new(vec![
        json!({"id":"u","mail":"user@example.org"}),
        json!({"value":[{"id":"in","displayName":"Posteingang","totalItemCount":2}]}),
        json!({"id":"in"}),
        json!({"id":"s"}),
        json!({"id":"d"}),
        json!({"id":"t"}),
        json!({"id":"j"}),
        json!({"id":"a"}),
        json!({"id":"o"}),
        json!({"value":[{"id":"1","conversationId":"thread","isRead":false}],"@odata.nextLink":"https://graph.microsoft.com/v1.0/me/mailFolders/in/messages/delta?$skiptoken=1"}),
        json!({"value":[{"id":"2","conversationId":"thread","isRead":true}],"@odata.deltaLink":"https://graph.microsoft.com/v1.0/me/mailFolders/in/messages/delta?$deltatoken=x"}),
    ]);
    let requests = stream.1.clone();
    let mut p = Provider::Graph(MsgraphClientStd::new(stream, "test", Default::default()));
    assert_eq!(p.identity(&Value::Null)?, "user@example.org");
    let mailbox = p.snapshot(chrono::NaiveDate::from_ymd_opt(2025, 1, 1), &mut Default::default(), &mut no_pulse)?;
    let rows = &mailbox.entries;
    let wire = String::from_utf8(requests.lock().unwrap().clone())?;
    assert!(
        wire.contains("receivedDateTime+ge+2025-01-01T00%3A00%3A00Z"),
        "{wire}"
    );
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].thread.as_deref(), Some("thread"));
    assert!(!rows[0].read && rows[1].read);
    assert!(mailbox
        .folders
        .iter()
        .any(|f| f["role"] == "inbox" && f["name"] == "Posteingang"));
    assert!(mailbox.folders.iter().any(|f| f["role"] == "all"));
    Ok(())
}
#[test]
fn multipart_reply_preserves_thread_and_files() -> Result<()> {
    let raw = mail_builder::MessageBuilder::new()
        .from("alice@example.org")
        .to("me@example.org")
        .subject("Re: Test")
        .message_id("second@example.org")
        .in_reply_to("first@example.org")
        .text_body("body")
        .attachment("text/plain", "one.txt", b"a".to_vec())
        .attachment("text/plain", "two.txt", b"b".to_vec())
        .write_to_vec()?;
    let (mail, msg, files) = parse(&raw, "me@example.org", &Entry::default())?;
    assert_eq!(mail.chat, "mail:first@example.org");
    assert_eq!(mail.to, "alice@example.org");
    assert_eq!(msg["text"], "body");
    assert_eq!(msg["email_subject"], "Re: Test");
    assert_eq!(msg["email"], true);
    assert_eq!(msg["sender_name"], "alice@example.org");
    assert_eq!(msg["email_from"][0]["email"], "alice@example.org");
    assert_eq!(msg["email_to"][0]["email"], "me@example.org");
    let names: Vec<_> = files.iter().map(|f| f.filename.as_str()).collect();
    assert_eq!(names, ["one.txt", "two.txt"]);
    assert_eq!(msg["email_attachments"].as_array().unwrap().len(), 2);
    Ok(())
}

#[test]
fn html_mail_keeps_markup_addresses_and_embeds_inline_images() -> Result<()> {
    let raw = mail_builder::MessageBuilder::new()
        .from(("Alice Example", "alice@example.org"))
        .to(("Me", "me@example.org"))
        .cc(("Bob", "bob@example.org"))
        .subject("Quarterly update")
        .message_id("html@example.org")
        .text_body("Plain fallback")
        .html_body(
            "<div><p>Hello <b>team</b></p><img src=\"cid:logo@example.org\"><img src=\"https://example.org/photo.png\"></div>",
        )
        .inline("image/png", "logo@example.org", b"PNGDATA".to_vec())
        .attachment("application/pdf", "report.pdf", b"PDF".to_vec())
        .write_to_vec()?;
    let (mail, msg, files) = parse(&raw, "me@example.org", &Entry::default())?;
    assert_eq!(mail.chat, "mail:html@example.org");
    assert_eq!(msg["email_subject"], "Quarterly update");
    assert_eq!(msg["email_from"][0]["name"], "Alice Example");
    assert_eq!(msg["email_from"][0]["email"], "alice@example.org");
    assert_eq!(msg["sender_name"], "Alice Example");
    assert_eq!(msg["email_to"][0]["name"], "Me");
    assert_eq!(msg["email_cc"][0]["email"], "bob@example.org");
    let html = msg["email_html"].as_str().unwrap();
    assert!(html.contains("<b>team</b>"), "{html}");
    assert!(html.contains("data:image/png;base64,"), "{html}");
    assert!(!html.contains("cid:logo@example.org"), "{html}");
    assert!(html.contains("https://example.org/photo.png"), "{html}");
    // The inline image is part of the HTML, not a separate document row.
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].filename, "report.pdf");
    assert_eq!(files[0].mime, "application/pdf");
    assert_eq!(msg["email_attachments"].as_array().unwrap().len(), 1);
    assert_eq!(msg["email_attachments"][0]["filename"], "report.pdf");
    Ok(())
}

#[test]
fn thread_title_drops_reply_prefixes_and_known_parent_wins() -> Result<()> {
    assert_eq!(thread_subject("Re: Re: Fwd: Budget"), "Budget");
    assert_eq!(thread_subject(""), "(no subject)");
    assert_eq!(reply_subject("Budget"), "Re: Budget");
    assert_eq!(reply_subject("Re: Budget"), "Re: Budget");
    let raw = b"Message-ID: <child@example.org>\r\nIn-Reply-To: <parent@example.org>\r\nFrom: a@b\r\nTo: c@d\r\nSubject: Re: Hi\r\n\r\nbody".to_vec();
    let (mail, _, _) = parse(&raw, "c@d", &Entry::default())?;
    assert_eq!(mail.chat, "mail:parent@example.org");
    assert_eq!(mail.refs, vec!["parent@example.org"]);
    Ok(())
}

#[test]
fn outgoing_inline_images_become_mime_parts() {
    let (html, inline) = extract_inline_images(
        "<p>A</p><img src=\"data:image/png;base64,aGVsbG8=\"><img src='data:image/jpeg;base64,eA=='>",
    );
    assert_eq!(inline.len(), 2);
    assert_eq!(inline[0].0, "image/png");
    assert_eq!(inline[0].2, b"hello");
    assert_eq!(inline[1].0, "image/jpeg");
    assert!(html.contains("cid:"), "{html}");
    assert!(!html.contains("data:image/"), "{html}");
}

#[test]
fn compose_survives_restart_and_matches_sent_copy_and_provider_thread() {
    let mut routes = Routes::default();
    let entry = Entry {
        thread: Some("provider-thread".into()),
        ..Default::default()
    };
    let (mut copy, _, _) = parse(
        b"Message-ID: <out@example.org>\r\nFrom: me@example.org\r\n\r\nHi",
        "me@example.org",
        &entry,
    )
    .unwrap();
    let mut origin = copy.clone();
    origin.chat = "compose:abc:you@example.org".into();
    routes.sent.insert(origin.id.clone(), origin.clone());
    let mut restored: Routes =
        serde_json::from_slice(&serde_json::to_vec(&routes).unwrap()).unwrap();
    restored.resolve(&mut copy);
    assert_eq!(copy.chat, origin.chat);
    let (mut reply, _, _) = parse(
        b"Message-ID: <next@example.org>\r\nFrom: you@example.org\r\n\r\nHello",
        "me@example.org",
        &entry,
    )
    .unwrap();
    restored.resolve(&mut reply);
    assert_eq!(reply.chat, origin.chat);
}

#[test]
fn calendar_window_clamps_month_ends_and_supports_all_history() {
    use chrono::NaiveDate as Date;
    let date = |y, m, d| Date::from_ymd_opt(y, m, d).unwrap();
    assert_eq!(
        sync_since(date(2026, 12, 19), 12).unwrap(),
        Some(date(2025, 12, 19))
    );
    assert_eq!(
        sync_since(date(2024, 3, 31), 1).unwrap(),
        Some(date(2024, 2, 29))
    );
    assert_eq!(
        sync_since(date(2024, 2, 29), 12).unwrap(),
        Some(date(2023, 2, 28))
    );
    assert_eq!(sync_since(date(2026, 12, 19), 0).unwrap(), None);
}

impl io_imap::client::ImapStream for Replay {
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
    fn set_read_timeout(&self, _: Option<Duration>) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn imap_limits_uid_fetch_to_search_results() -> Result<()> {
    let stream = Replay(
        [
            "* LIST () \"/\" INBOX\r\n",
            "* STATUS INBOX (UIDNEXT 18 MESSAGES 1 UNSEEN 1)\r\n",
            "* 2 EXISTS\r\n* OK [UIDVALIDITY 3] valid\r\n",
            "* SEARCH 17\r\n",
            "* 2 FETCH (UID 17 FLAGS ())\r\n",
        ]
        .iter()
        .map(|s| Cursor::new(s.as_bytes().to_vec()))
        .collect(),
        Default::default(),
    );
    let requests = stream.1.clone();
    let mut p = Provider::Imap(crate::imap::Imap::new(io_imap::client::ImapClientStd::new(stream)));
    let rows = p.snapshot(chrono::NaiveDate::from_ymd_opt(2025, 12, 19), &mut Default::default(), &mut no_pulse)?;
    assert_eq!(rows.len(), 1);
    let wire = String::from_utf8(requests.lock().unwrap().clone())?;
    assert!(wire.contains("UID SEARCH SINCE \"19-Dec-2025\""), "{wire}");
    assert!(wire.contains("UID FETCH 17 "), "{wire}");
    Ok(())
}

#[test]
fn rich_outgoing_mime_keeps_html_inline_images_and_attachments_apart() -> Result<()> {
    let (html, inline) = extract_inline_images(
        "<p>Hello</p><img src=\"data:image/png;base64,aGVsbG8=\">",
    );
    let raw = mail_builder::MessageBuilder::new()
        .from("me@example.org")
        .to("you@example.org")
        .subject("Rich")
        .message_id("rich@example.org")
        .body(build_rich_mime_part(
            "Hello".into(),
            format!("<!doctype html><html><body>{html}</body></html>"),
            inline,
            vec![(
                "application/pdf".into(),
                "report.pdf".into(),
                b"PDF".to_vec(),
            )],
        ))
        .write_to_vec()?;
    let parsed = MessageParser::default().parse(&raw).context("invalid built mime")?;
    assert_eq!(parsed.attachment_count(), 2);
    let (mail, msg, files) = parse(&raw, "me@example.org", &Entry::default())?;
    assert_eq!(mail.subject, "Rich");
    assert_eq!(msg["text"], "Hello");
    let html = msg["email_html"].as_str().unwrap();
    assert!(html.contains("data:image/png;base64,"), "{html}");
    assert!(!html.contains("cid:"), "{html}");
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].filename, "report.pdf");
    Ok(())
}

#[test]
fn drafts_saved_by_shuttle_are_marked_for_sync() {
    let catalog = [
        json!({"id":"DRAFT","role":"drafts"}),
        json!({"id":"INBOX.Drafts","role":"drafts"}),
        json!({"id":"INBOX","role":"inbox"}),
    ];
    assert!(is_own_draft(
        &["DRAFT".to_string()],
        &catalog,
        b"X-Shuttle-Draft: true\r\nFrom: me@example.org\r\n\r\n"
    ));
    assert!(is_own_draft(
        &["INBOX.Drafts".to_string()],
        &catalog,
        b"X-Shuttle-Draft: true\r\nFrom: me@example.org\r\n\r\n"
    ));
    assert!(!is_own_draft(
        &["INBOX".to_string()],
        &catalog,
        b"X-Shuttle-Draft: true\r\nFrom: me@example.org\r\n\r\n"
    ));
    assert!(!is_own_draft(
        &["DRAFT".to_string()],
        &catalog,
        b"From: me@example.org\r\nSubject: Hi\r\n\r\nbody"
    ));
}

#[test]
fn outgoing_receipt_headers_are_emitted_when_requested() -> Result<()> {
    let to = vec!["you@example.org".to_string()];
    let raw = build_outgoing_raw(
        "me@example.org",
        &to,
        &[],
        &[],
        "Receipts",
        "Body",
        None,
        vec![],
        "id@shuttle.local",
        None,
        true,
        true,
        true,
        &Names::default(),
    )?;
    let wire = String::from_utf8(raw)?;
    assert!(
        wire.contains("Disposition-Notification-To: <me@example.org>"),
        "{wire}"
    );
    assert!(wire.contains("X-Confirm-Reading-To: <me@example.org>"), "{wire}");
    assert!(wire.contains("Return-Receipt-To: <me@example.org>"), "{wire}");
    assert!(wire.contains("X-Confirm-Delivery-To: <me@example.org>"), "{wire}");

    let plain = build_outgoing_raw(
        "me@example.org",
        &to,
        &[],
        &[],
        "Plain",
        "Body",
        None,
        vec![],
        "id@shuttle.local",
        None,
        true,
        false,
        false,
        &Names::default(),
    )?;
    let plain = String::from_utf8(plain)?;
    assert!(!plain.contains("Disposition-Notification-To"), "{plain}");
    assert!(!plain.contains("Return-Receipt-To"), "{plain}");
    Ok(())
}

#[test]
fn explicit_forward_recipients_do_not_need_a_reply_parent() -> Result<()> {
    let explicit = resolve_to_list(
        vec!["friend@example.org".into()],
        None,
        "",
    )?;
    assert_eq!(explicit, vec!["friend@example.org".to_string()]);
    let from_reply = resolve_to_list(Vec::new(), Some("alice@example.org".into()), "")?;
    assert_eq!(from_reply, vec!["alice@example.org".to_string()]);
    let from_compose = resolve_to_list(Vec::new(), None, "bob@example.org")?;
    assert_eq!(from_compose, vec!["bob@example.org".to_string()]);
    assert!(resolve_to_list(Vec::new(), None, "").is_err());
    Ok(())
}

#[test]
fn outgoing_bcc_header_is_optional_for_smtp() -> Result<()> {
    let to = vec!["you@example.org".to_string()];
    let bcc = vec!["secret@example.org".to_string()];
    let raw = build_outgoing_raw(
        "me@example.org",
        &to,
        &[],
        &bcc,
        "Private",
        "Body",
        None,
        vec![],
        "id@shuttle.local",
        None,
        true,
        false,
        false,
        &Names::default(),
    )?;
    let parsed = MessageParser::default().parse(&raw).context("parse raw")?;
    assert_eq!(
        parsed.bcc().and_then(|a| a.first()).and_then(|a| a.address()),
        Some("secret@example.org")
    );
    let raw_smtp = build_outgoing_raw(
        "me@example.org",
        &to,
        &[],
        &bcc,
        "Private",
        "Body",
        None,
        vec![],
        "id@shuttle.local",
        None,
        false,
        false,
        false,
        &Names::default(),
    )?;
    let parsed_smtp = MessageParser::default().parse(&raw_smtp).context("parse raw")?;
    assert!(parsed_smtp.bcc().is_none());
    assert_eq!(
        parsed_smtp.to().and_then(|a| a.first()).and_then(|a| a.address()),
        Some("you@example.org")
    );
    Ok(())
}

#[test]
fn gmail_actions_and_drafts_use_the_provider_api() -> Result<()> {
    let stream = Replay::new(vec![
        json!({"id": "1", "labelIds": ["__all__"]}),
        json!({"id": "draft-1"}),
        json!({}),
    ]);
    let requests = stream.1.clone();
    let mut p = Provider::Gmail(GmailClientStd::new(stream, "test", Default::default()));
    let entry = Entry {
        key: "1".into(),
        folders: vec!["INBOX".into(), "__all__".into()],
        ..Default::default()
    };
    let outcome = p.mail_action(&entry, "archive", None, &[])?;
    assert!(!outcome.removed);
    let folders = vec![json!({"id": "work", "role": "folder", "selectable": true})];
    let id = p.save_draft(None, b"Subject: Draft\r\n\r\nBody", &folders)?;
    assert_eq!(id, "draft-1");
    p.delete_draft("draft-1")?;
    let wire = String::from_utf8(requests.lock().unwrap().clone())?;
    assert!(wire.contains("messages/1/modify"), "{wire}");
    assert!(wire.contains("removeLabelIds"), "{wire}");
    assert!(wire.contains("INBOX"), "{wire}");
    assert!(wire.contains("drafts"), "{wire}");
    assert!(wire.contains("DELETE"), "{wire}");
    Ok(())
}

#[test]
fn gmail_history_merges_label_and_delete_changes() -> Result<()> {
    let stream = Replay::new(vec![
        json!({"labels":[{"id":"INBOX","name":"Inbox"},{"id":"UNREAD","name":"Unread"},{"id":"TRASH","name":"Trash"}]}),
        json!({"history":[{"id":"2","labelsAdded":[{"message":{"id":"2","threadId":"b"},"labelIds":["INBOX"]}],"messagesDeleted":[{"message":{"id":"3"}}]}],"historyId":"42"}),
        json!({"id":"2","threadId":"b","labelIds":["INBOX"]}),
        json!({"drafts":[]}),
    ]);
    let requests = stream.1.clone();
    let mut p = Provider::Gmail(GmailClientStd::new(stream, "test", Default::default()));
    let previous = vec![
        Entry {
            key: "1".into(),
            folders: vec!["INBOX".into(), "__all__".into()],
            thread: Some("a".into()),
            read: true,
            ..Default::default()
        },
        Entry {
            key: "3".into(),
            folders: vec!["TRASH".into()],
            thread: Some("c".into()),
            read: true,
            ..Default::default()
        },
    ];
    let inc = p
        .incremental(None, Some("41"), &previous, &mut Default::default(), &mut no_pulse)?
        .context("expected incremental history result")?;
    let mail = &inc.mailbox;
    assert_eq!(inc.gmail_history.as_deref(), Some("42"));
    assert!(mail.entries.iter().any(|e| e.key == "1"));
    assert!(!mail.entries.iter().any(|e| e.key == "3"));
    let two = mail.entries.iter().find(|e| e.key == "2").context("new message missing")?;
    assert!(two.folders.contains(&"INBOX".to_string()));
    assert!(two.folders.contains(&"__all__".to_string()));
    assert_eq!(two.thread.as_deref(), Some("b"));
    let wire = String::from_utf8(requests.lock().unwrap().clone())?;
    assert!(wire.contains("startHistoryId=41"), "{wire}");
    Ok(())
}

#[test]
fn graph_move_returns_the_new_message_id() -> Result<()> {
    let stream = Replay::new(vec![json!({"id":"moved-id","conversationId":"t"})]);
    let requests = stream.1.clone();
    let mut p = Provider::Graph(MsgraphClientStd::new(stream, "test", Default::default()));
    let entry = Entry { key: "old-id".into(), folders: vec!["inbox".into()], ..Default::default() };
    let folders = vec![json!({"id":"work","role":"folder"})];
    let out = p.mail_action(&entry, "move", Some("work"), &folders)?;
    assert_eq!(out.key.as_deref(), Some("moved-id"));
    let wire = String::from_utf8(requests.lock().unwrap().clone())?;
    assert!(wire.contains("messages/old-id/move"), "{wire}");
    assert!(wire.contains("work"), "{wire}");
    Ok(())
}

#[test]
fn gmail_search_returns_provider_matches() -> Result<()> {
    let stream = Replay::new(vec![
        json!({"messages":[{"id":"m1","threadId":"t"}]}),
        json!({"id":"m1","threadId":"t","labelIds":["INBOX"]}),
    ]);
    let requests = stream.1.clone();
    let mut p = Provider::Gmail(GmailClientStd::new(stream, "test", Default::default()));
    let rows = p.search("invoice", 10, &mut no_pulse)?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].key, "m1");
    assert!(rows[0].folders.contains(&"INBOX".to_string()));
    assert!(rows[0].folders.contains(&"__all__".to_string()));
    let wire = String::from_utf8(requests.lock().unwrap().clone())?;
    assert!(wire.contains("q=invoice"), "{wire}");
    Ok(())
}
