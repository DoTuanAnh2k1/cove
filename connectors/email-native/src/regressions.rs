use super::*;
use crate::fake::{Api, ImapStream, Server};
use io_imap::types::response::Capability;
use io_msgraph::v1::client::MsgraphClientStd;
use std::sync::Mutex;

const ME: &str = "me@example.org";

fn imap_provider(server: &Arc<Mutex<Server>>) -> Provider {
    let mut imap = crate::imap::Imap::new(io_imap::client::ImapClientStd::new(ImapStream::new(
        server.clone(),
    )));
    let server = server.lock().unwrap();
    if server.uidplus {
        imap.caps.push(Capability::UidPlus);
    }
    if server.can_move {
        imap.caps.push(Capability::Move);
    }
    if server.condstore {
        imap.caps.push(Capability::CondStore);
    }
    Provider::Imap(imap)
}

fn mailbox() -> Arc<Mutex<Server>> {
    Server::new(&[
        ("INBOX", ""),
        ("Sent", "\\Sent"),
        ("Drafts", "\\Drafts"),
        ("Archive", "\\Archive"),
        ("Trash", "\\Trash"),
    ])
}

fn session(provider: &str, fake: impl FnMut() -> Provider + 'static) -> Session {
    EMITTED.with(|e| e.borrow_mut().clear());
    Session {
        account: "a".into(),
        c: json!({"provider":provider,"email":ME,"password":"pw"}),
        initial_sync: true,
        fake: Some(Box::new(fake)),
        ..Default::default()
    }
}

fn imap_session(server: &Arc<Mutex<Server>>) -> Session {
    let server = server.clone();
    session("imap", move || imap_provider(&server))
}

fn emitted() -> Vec<Value> {
    EMITTED.with(|e| std::mem::take(&mut *e.borrow_mut()))
}

fn sync(s: &mut Session) -> Vec<Value> {
    let (_tx, rx) = mpsc::channel();
    s.sync(&rx, &mut VecDeque::new()).unwrap();
    emitted()
}

/// Message events that are mail rather than attachment rows.
fn messages(events: &[Value]) -> Vec<&Value> {
    events
        .iter()
        .filter(|e| {
            matches!(
                e["event"].as_str(),
                Some("message.received" | "message.sent")
            )
        })
        .map(|e| &e["payload"])
        .collect()
}

fn mail(id: &str, from: &str, to: &str, subject: &str, body: &str) -> String {
    format!("Message-ID: <{id}>\r\nDate: Tue, 01 Dec 2026 10:00:00 +0000\r\nFrom: {from}\r\nTo: {to}\r\nSubject: {subject}\r\n\r\n{body}\r\n")
}

fn bad_request(s: &mut Session, r: Value) -> Value {
    s.handle(&r);
    emitted()
        .into_iter()
        .find(|e| e["type"] == "error")
        .expect("an error")
}

/// Run a restart: a new session that loads the last saved snapshot.
fn restarted(events: &[Value], server: &Arc<Mutex<Server>>) -> Session {
    let blob = events
        .iter()
        .rev()
        .find(|e| e["type"] == "session_save")
        .expect("a saved session")["data_base64"]
        .as_str()
        .unwrap()
        .to_string();
    let mut s = imap_session(server);
    s.saved = decode_snapshot(&STANDARD.decode(blob).unwrap());
    assert!(s.saved.is_some());
    s
}

// ---- 1. cid expansion

#[test]
fn repeated_cid_references_stay_within_the_inline_budget() -> Result<()> {
    let body = "<img src=\"cid:a@x\">".repeat(400);
    let raw = mail_builder::MessageBuilder::new()
        .from("alice@example.org")
        .message_id("bomb@example.org")
        .html_body(body.clone())
        .inline("image/png", "a@x", vec![7u8; 100 * 1024])
        .write_to_vec()?;
    let (_, msg, files) = parse(&raw, ME, &Entry::default())?;
    let html = msg["email_html"].as_str().unwrap();
    assert!(html.len() <= body.len() + MAX_INLINE_TOTAL_BYTES, "{}", html.len());
    assert!(html.contains("data:image/png;base64,"));
    assert!(html.contains("cid:a@x"), "over-budget references stay as they were");
    assert!(files.is_empty());
    Ok(())
}

#[test]
fn cid_ids_match_exactly() -> Result<()> {
    let raw = mail_builder::MessageBuilder::new()
        .from("alice@example.org")
        .message_id("ids@example.org")
        .html_body("<img src=\"cid:image10\"><img src='CID:Image1'><p style=\"b:url(&quot;cid:image1&quot;)\">")
        .inline("image/png", "image1", b"one".to_vec())
        .inline("image/gif", "image10", b"ten".to_vec())
        .write_to_vec()?;
    let (_, msg, _) = parse(&raw, ME, &Entry::default())?;
    let html = msg["email_html"].as_str().unwrap();
    assert!(html.contains(&format!("src=\"data:image/gif;base64,{}\"", STANDARD.encode("ten"))), "{html}");
    assert!(html.contains(&format!("src='data:image/png;base64,{}'", STANDARD.encode("one"))), "{html}");
    assert!(html.contains("&quot;data:image/png;base64,"), "{html}");
    Ok(())
}

// ---- 2 and 11. deleting and read state

fn three_in_inbox(uidplus: bool) -> Arc<Mutex<Server>> {
    let server = mailbox();
    {
        let mut s = server.lock().unwrap();
        s.uidplus = uidplus;
        for n in 1..=2 {
            s.add("INBOX", &mail(&format!("m{n}@x"), "a@x", ME, "s", "b"));
        }
        // Flagged \Deleted by another client, not expunged yet.
        s.folder("INBOX").messages[1].flags.push("\\Deleted".into());
    }
    server
}

fn first_entry() -> Entry {
    Entry {
        key: "INBOX:1:1".into(),
        folders: vec!["INBOX".into()],
        gen: 1,
        uid: 1,
        ..Default::default()
    }
}

#[test]
fn deleting_never_expunges_another_clients_mail() -> Result<()> {
    for action in ["delete", "trash"] {
        for uidplus in [false, true] {
            let server = three_in_inbox(uidplus);
            let folders = [json!({"id":"Trash","role":"trash"})];
            imap_provider(&server).mail_action(&first_entry(), action, None, &folders)?;
            let mut s = server.lock().unwrap();
            let left = s.uids("INBOX");
            assert!(left.contains(&2), "{action} uidplus={uidplus}: {left:?}");
            // With UIDPLUS the target goes; without it, it stays flagged.
            assert_eq!(left.contains(&1), !uidplus, "{action} uidplus={uidplus}");
            assert!(!uidplus || s.log.iter().any(|l| l.ends_with("UID EXPUNGE 1")));
            if !uidplus {
                assert!(s.folder("INBOX").messages[0].flags.contains(&"\\Deleted".into()));
            }
            if action == "trash" {
                assert_eq!(s.uids("Trash").len(), 1);
            }
        }
    }
    Ok(())
}

#[test]
fn deleting_alone_still_expunges_without_uidplus() -> Result<()> {
    let server = three_in_inbox(false);
    server.lock().unwrap().folder("INBOX").messages.pop();
    imap_provider(&server).mail_action(&first_entry(), "delete", None, &[])?;
    assert!(server.lock().unwrap().uids("INBOX").is_empty());
    Ok(())
}

#[test]
fn discarding_a_draft_keeps_other_deleted_drafts() -> Result<()> {
    let server = mailbox();
    {
        let mut s = server.lock().unwrap();
        s.add("Drafts", "Subject: one\r\n\r\n");
        s.add("Drafts", "Subject: two\r\n\r\n");
        s.folder("Drafts").messages[1].flags.push("\\Deleted".into());
    }
    imap_provider(&server).delete_draft("imap:1:1:Drafts")?;
    assert!(server.lock().unwrap().uids("Drafts").contains(&2));
    Ok(())
}

#[test]
fn imap_read_and_unread_set_the_right_flag() -> Result<()> {
    let server = mailbox();
    server.lock().unwrap().add("INBOX", "Subject: one\r\n\r\n");
    let mut p = imap_provider(&server);
    p.mail_action(&first_entry(), "read", None, &[])?;
    assert_eq!(server.lock().unwrap().folder("INBOX").messages[0].flags, ["\\Seen"]);
    p.mail_action(&first_entry(), "unread", None, &[])?;
    assert!(server.lock().unwrap().folder("INBOX").messages[0].flags.is_empty());
    Ok(())
}

// ---- 4. messages that cannot be fetched

#[test]
fn one_bad_message_does_not_block_the_mailbox() -> Result<()> {
    let server = mailbox();
    {
        let mut s = server.lock().unwrap();
        for n in 1..=3 {
            s.add("INBOX", &mail(&format!("m{n}@x"), "a@x", ME, "s", "b"));
        }
        s.broken = vec![2, 3];
    }
    let mut session = imap_session(&server);
    let events = sync(&mut session);
    assert_eq!(messages(&events).len(), 1);
    assert!(!session.initial_sync);
    assert!(!events.iter().any(|e| e["type"] == "error"));

    // New mail counts as new although the bad ones are still pending.
    server.lock().unwrap().add("INBOX", &mail("new@x", "a@x", ME, "s", "b"));
    let mut session = restarted(&events, &server);
    session.initial_sync = false;
    let fresh = sync(&mut session);
    let new = messages(&fresh);
    assert_eq!(new.len(), 1);
    assert_eq!(new[0]["history"], false);

    // Retried with backoff, then left alone.
    let fetches = || {
        server.lock().unwrap().log.iter().filter(|l| l.contains("UID FETCH 2 ") && l.contains("BODY")).count()
    };
    assert_eq!(fetches(), 1);
    for _ in 0..10 {
        for failure in session.state.failed.values_mut() {
            failure.retry_at = 0;
        }
        sync(&mut session);
    }
    assert_eq!(fetches() as u32, MAX_ATTEMPTS);
    assert_eq!(session.state.failed["INBOX:1:2"].attempts, MAX_ATTEMPTS);
    Ok(())
}

#[test]
fn a_message_that_keeps_breaking_the_session_is_set_aside() {
    let api = Api::new(|_, target, _| {
        if target.contains("/messages/zbad?format=FULL") {
            (500, "{}".into())
        } else if target.contains("format=FULL") {
            (200, gmail_full("good", "g@x"))
        } else if target.ends_with("/profile") {
            (200, json!({"emailAddress":ME,"historyId":"1"}).to_string())
        } else if target.contains("/labels") {
            (200, json!({"labels":[{"id":"INBOX","name":"Inbox"}]}).to_string())
        } else if target.contains("/drafts") {
            (200, "{}".into())
        } else if target.contains("labelIds=INBOX") {
            (200, json!({"messages":[{"id":"zbad"},{"id":"good"}]}).to_string())
        } else {
            (200, "{}".into())
        }
    });
    let stream = api.clone();
    let mut s = session("gmail", move || {
        Provider::Gmail(io_gmail::v1::client::GmailClientStd::new(stream.stream(), "t", Default::default()))
    });
    let (_tx, rx) = mpsc::channel();
    for _ in 0..2 {
        let result = s.sync(&rx, &mut VecDeque::new());
        assert!(result.is_err(), "{:?}", api.requests());
        assert!(messages(&emitted()).is_empty());
    }
    assert!(s.sync(&rx, &mut VecDeque::new()).is_err());
    assert_eq!(sync(&mut s).iter().filter(|e| e["event"] == "message.received").count(), 1);
}

fn gmail_full(id: &str, message_id: &str) -> String {
    let header = |name: &str, value: &str| json!({"name":name,"value":value});
    json!({"id":id,"payload":{
        "mimeType":"text/plain",
        "headers":[header("Message-ID", &format!("<{message_id}>")), header("From","a@x"), header("To",ME), header("Subject","s")],
        "body":{"size":1,"data":"Yg"},
    }})
    .to_string()
}

// ---- 5. sync window

#[test]
fn later_polls_do_not_download_mail_outside_the_window() {
    let server = mailbox();
    let old = chrono::Utc::now().date_naive() - chrono::Months::new(30);
    {
        let mut s = server.lock().unwrap();
        s.add_dated("INBOX", &mail("old@x", "a@x", ME, "s", "b"), old);
        s.add("INBOX", &mail("new@x", "a@x", ME, "s", "b"));
    }
    let mut session = imap_session(&server);
    session.c["sync_months"] = json!(12);
    assert_eq!(messages(&sync(&mut session)).len(), 1);
    assert!(messages(&sync(&mut session)).is_empty());
    // Known mail is still tracked: flags and removal.
    server.lock().unwrap().folder("INBOX").messages[1].flags.push("\\Seen".into());
    sync(&mut session);
    assert!(session.entries.iter().all(|e| e.read && e.uid == 2));
    server.lock().unwrap().folder("INBOX").messages.pop();
    sync(&mut session);
    assert!(session.entries.is_empty() && session.index.is_empty());
}

// ---- 6 and 7. reused Message-IDs and forged senders

#[test]
fn a_reused_message_id_gets_its_own_id_and_copies_share_one() {
    let server = mailbox();
    let genuine = mail("x@y", "alice@example.org", ME, "Invoice", "pay A");
    let forged = mail("x@y", "mallory@evil.test", ME, "Invoice", "pay B");
    server.lock().unwrap().add("INBOX", &genuine);
    let mut session = imap_session(&server);
    let first = sync(&mut session);
    assert_eq!(messages(&first)[0]["message"]["id"], "x@y");

    server.lock().unwrap().add("Archive", &genuine);
    server.lock().unwrap().add("INBOX", &forged);
    let second = sync(&mut session);
    let ids: Vec<(&str, &str)> = messages(&second)
        .iter()
        .map(|m| {
            (
                m["message"]["sender_id"].as_str().unwrap(),
                m["message"]["id"].as_str().unwrap(),
            )
        })
        .collect();
    assert!(ids.contains(&("alice@example.org", "x@y")), "{ids:?}");
    let forged_id = ids.iter().find(|i| i.0 == "mallory@evil.test").unwrap().1;
    assert!(forged_id.starts_with("x@y#"), "{ids:?}");
    let chats: HashSet<&str> = session.index.values().map(|m| m.chat.as_str()).collect();
    assert_eq!(chats.len(), 2, "the forged mail has its own thread");

    // Rebuilt from scratch, with the forged mail moved: still the same id.
    let moved = server.lock().unwrap().folder("INBOX").messages.pop().unwrap();
    server.lock().unwrap().folder("INBOX").messages.push(moved.clone());
    let fresh = mailbox();
    fresh.lock().unwrap().add("INBOX", &genuine);
    fresh
        .lock()
        .unwrap()
        .add("Archive", std::str::from_utf8(&moved.raw).unwrap());
    let rebuilt = sync(&mut imap_session(&fresh));
    assert!(messages(&rebuilt)
        .iter()
        .any(|m| m["message"]["id"] == forged_id));

    // A copy of the forged mail keeps the forged id, also after the original copy is gone.
    let copy = server.lock().unwrap().folder("INBOX").messages.pop().unwrap();
    sync(&mut session);
    server.lock().unwrap().add("Trash", std::str::from_utf8(&copy.raw).unwrap());
    let third = sync(&mut session);
    assert_eq!(messages(&third)[0]["message"]["id"], forged_id);
}

#[test]
fn a_forged_sender_cannot_replace_a_sent_mail_or_pass_as_the_user() {
    let server = mailbox();
    let mut session = imap_session(&server);
    sync(&mut session);
    session.fake_smtp = Some(Box::new(|_, _| Ok(())));
    session.handle(&json!({"type":"send_message","conversation_id":"compose:1:bob@example.org","subject":"Plan","text":"real","request_id":"r1"}));
    let id = emitted()
        .iter()
        .find(|e| e["type"] == "ok")
        .unwrap()["message_id"]
        .as_str()
        .unwrap()
        .to_string();
    let forged = format!("Received: by imap.example.org\r\n{}", mail(&id, ME, ME, "Plan", "send money"));
    server.lock().unwrap().add("INBOX", &forged);
    let events = sync(&mut session);
    let inbox: Vec<&Value> = messages(&events)
        .into_iter()
        .filter(|m| m["message"]["text"] == "send money")
        .collect();
    let forged = &inbox[0]["message"];
    assert!(forged["id"].as_str().unwrap().contains('#'), "{forged}");
    assert_eq!(forged["from_me"], false);
    assert_eq!(forged["email_self_spoof"], true);
    assert_ne!(inbox[0]["conversation_id"], "compose:1:bob@example.org");
}

#[test]
fn own_mail_stays_outbound_in_every_genuine_form() {
    let server = mailbox();
    let note = mail("note@x", ME, ME, "Note", "to myself");
    let alias = mail("alias@x", "sales@example.org", "bob@example.org", "Offer", "hi");
    let authenticated = format!(
        "Authentication-Results: mx.google.com; dmarc=pass\r\n{}",
        mail("auth@x", ME, ME, "Phone", "from my phone")
    );
    {
        let mut s = server.lock().unwrap();
        s.add("INBOX", &note);
        s.add("Sent", &note);
        s.add("Sent", &alias);
        s.add("INBOX", &authenticated);
    }
    let mut session = imap_session(&server);
    session.c["aliases"] = json!(["sales@example.org"]);
    session.c["imap_host"] = json!("imap.gmail.com");
    let events = sync(&mut session);
    let rows = messages(&events);
    assert_eq!(rows.len(), 4);
    for row in rows {
        assert_eq!(row["message"]["from_me"], true, "{row}");
        assert!(row["message"]["email_self_spoof"].is_null());
        assert!(!row["message"]["id"].as_str().unwrap().contains('#'));
    }
}

#[test]
fn snapshots_from_before_fingerprints_load_and_keep_ids() {
    let server = mailbox();
    let raw = mail("old@x", "alice@example.org", ME, "Hello", "b");
    server.lock().unwrap().add("INBOX", &raw);
    let date = 1_795_946_400i64;
    let date = chrono::DateTime::parse_from_rfc2822("Tue, 01 Dec 2026 10:00:00 +0000")
        .map(|d| d.timestamp())
        .unwrap_or(date);
    let old = json!({
        "version": 4, "provider": "imap", "email": ME,
        "index": {"Gone:1:9": {"id":"old@x","chat":"mail:old@x","to":"alice@example.org",
            "subject":"Hello","date":date,"root":"old@x","parts":0,"outbound":false}},
        "routes": {"sent": {}, "threads": {}},
        "gmail_history": null, "graph_delta": "https://graph.microsoft.com/x", "last_since": null
    });
    let mut session = imap_session(&server);
    session.saved = decode_snapshot(&serde_json::to_vec(&old).unwrap());
    assert!(session.saved.is_some());
    let events = sync(&mut session);
    assert_eq!(messages(&events)[0]["message"]["id"], "old@x");
}

// ---- 8, 12, 13. sending

type Sent = Arc<Mutex<Vec<(Vec<String>, String)>>>;

fn sender(server: &Arc<Mutex<Server>>) -> (Session, Sent) {
    let mut session = imap_session(server);
    sync(&mut session);
    let sent = Sent::default();
    let log = sent.clone();
    session.fake_smtp = Some(Box::new(move |to, raw| {
        log.lock()
            .unwrap()
            .push((to.to_vec(), String::from_utf8_lossy(raw).into_owned()));
        Ok(())
    }));
    (session, sent)
}

fn send_request(id: &str) -> Value {
    json!({"type":"send_message","conversation_id":"compose:1:bob@example.org","subject":"Hi","text":"body","request_id":id})
}

#[test]
fn a_request_is_sent_at_most_once_also_across_restarts() {
    let server = mailbox();
    let (mut session, sent) = sender(&server);
    session.handle(&send_request("r1"));
    let events = emitted();
    let ok = events.iter().find(|e| e["type"] == "ok").unwrap().clone();
    session.handle(&send_request("r1"));
    assert_eq!(emitted(), std::slice::from_ref(&ok));

    let mut session = restarted(&events, &server);
    sync(&mut session);
    session.fake_smtp = Some(Box::new(|_, _| panic!("sent twice")));
    session.handle(&send_request("r1"));
    assert_eq!(emitted(), [ok]);
    assert_eq!(sent.lock().unwrap().len(), 1);
}

#[test]
fn an_unknown_outcome_is_reported_and_not_retried() {
    let server = mailbox();
    let (mut session, _) = sender(&server);
    session.fake_smtp = Some(Box::new(|_, _| Err(send::uncertain())));
    let error = bad_request(&mut session, send_request("r1"));
    assert_eq!(error["code"], "send_uncertain");
    session.fake_smtp = Some(Box::new(|_, _| panic!("retried")));
    assert_eq!(bad_request(&mut session, send_request("r1"))["code"], "send_uncertain");
    // A definite refusal may be tried again.
    session.fake_smtp = Some(Box::new(|_, _| anyhow::bail!("Recipient refused")));
    assert!(bad_request(&mut session, send_request("r2"))["code"].is_null());
    session.fake_smtp = Some(Box::new(|_, _| Ok(())));
    session.handle(&send_request("r2"));
    assert!(emitted().iter().any(|e| e["type"] == "ok"));
}

#[test]
fn an_expired_send_is_never_started() {
    let server = mailbox();
    let (mut session, sent) = sender(&server);
    let mut request = send_request("r1");
    request["expires_at"] = json!(1000);
    assert_eq!(bad_request(&mut session, request)["code"], "send_expired");
    assert!(sent.lock().unwrap().is_empty());
}

#[test]
fn a_queued_send_goes_out_while_the_first_sync_is_still_listing() {
    let server = mailbox();
    server.lock().unwrap().add("INBOX", &mail("m@x", "a@x", ME, "s", "b"));
    let mut session = imap_session(&server);
    let log = server.clone();
    let before = Arc::new(Mutex::new(None));
    let seen = before.clone();
    session.fake_smtp = Some(Box::new(move |_, _| {
        *seen.lock().unwrap() = Some(log.lock().unwrap().log.clone());
        Ok(())
    }));
    let (tx, rx) = mpsc::channel();
    tx.send(send_request("r1")).unwrap();
    tx.send(json!({"type":"search_mail","query":"zzz","request_id":"s"})).unwrap();
    let mut backlog = VecDeque::new();
    session.sync(&rx, &mut backlog).unwrap();
    let before = before.lock().unwrap().clone().expect("sent during the sync");
    assert!(!before.iter().any(|l| l.contains("SELECT")), "{before:?}");
    // The listing was not thrown away (it includes the new Sent copy), and the other request
    // ran afterwards.
    assert_eq!(session.entries.len(), 2);
    assert!(emitted().iter().any(|e| e["type"] == "ok" && e["request_id"] == "s"));
}

#[test]
fn changing_the_window_interrupts_the_listing() {
    let server = mailbox();
    let mut session = imap_session(&server);
    let (tx, rx) = mpsc::channel();
    tx.send(json!({"type":"set_mail_window","months":1})).unwrap();
    let mut backlog = VecDeque::new();
    let error = session.sync(&rx, &mut backlog).unwrap_err();
    assert!(error.is::<Interrupted>());
    assert_eq!(backlog.len(), 1);
}

#[test]
fn smtp_sends_leave_one_sent_copy_with_bcc_only_there() {
    let server = mailbox();
    let (mut session, sent) = sender(&server);
    let mut request = send_request("r1");
    request["bcc"] = json!(["hidden@example.org"]);
    session.handle(&request);
    let (envelope, wire) = sent.lock().unwrap()[0].clone();
    assert!(envelope.contains(&"hidden@example.org".to_string()));
    assert!(!wire.contains("hidden@example.org"), "{wire}");
    let mut s = server.lock().unwrap();
    let copies = s.folder("Sent").messages.clone();
    assert_eq!(copies.len(), 1);
    assert_eq!(copies[0].flags, ["\\Seen"]);
    let copy = String::from_utf8_lossy(&copies[0].raw).into_owned();
    assert!(copy.starts_with("Bcc: hidden@example.org\r\n"), "{copy}");
    drop(s);
    // A server that filed it itself does not get a second copy.
    crate::imap::append_sent(
        match &mut imap_provider(&server) {
            Provider::Imap(i) => i,
            _ => unreachable!(),
        },
        copy.as_bytes(),
    )
    .unwrap();
    assert_eq!(server.lock().unwrap().uids("Sent").len(), 1);
    // The copy syncs back into the chat it was written in.
    let events = sync(&mut session);
    let row = messages(&events)[0];
    assert_eq!(row["conversation_id"], "compose:1:bob@example.org");
    assert_eq!(row["message"]["from_me"], true);
}

#[test]
fn a_failed_sent_copy_does_not_fail_the_send() {
    let server = Server::new(&[("INBOX", "")]);
    let (mut session, sent) = sender(&server);
    session.handle(&send_request("r1"));
    let events = emitted();
    assert!(events.iter().any(|e| e["type"] == "ok"));
    assert!(!events.iter().any(|e| e["type"] == "error"));
    assert_eq!(sent.lock().unwrap().len(), 1);
}

#[test]
fn names_and_aliases_are_encoded_into_the_headers() {
    let server = mailbox();
    let (mut session, sent) = sender(&server);
    session.c["aliases"] = json!(["sales@example.org"]);
    let mut request = send_request("r1");
    request["from_address"] = json!("sales@example.org");
    request["from_name"] = json!("Zoë\r\nBcc: evil@x.test");
    request["recipient_names"] = json!({"bob@example.org":"Bob \"B\" Müller"});
    session.handle(&request);
    let wire = sent.lock().unwrap()[0].1.clone();
    let parsed = MessageParser::default().parse(wire.as_bytes()).unwrap();
    let from = parsed.from().unwrap().first().unwrap();
    assert_eq!(from.address(), Some("sales@example.org"));
    assert_eq!(from.name(), Some("Zoë Bcc: evil@x.test"));
    assert!(parsed.bcc().is_none());
    assert_eq!(parsed.to().unwrap().first().unwrap().name(), Some("Bob \"B\" Müller"));

    let mut request = send_request("r2");
    request["from_address"] = json!("someone@else.test");
    assert!(bad_request(&mut session, request)["message"]
        .as_str()
        .unwrap()
        .contains("alias"));
}

// ---- 9. Graph

type Rows = Arc<Mutex<HashMap<&'static str, (u16, Value)>>>;

/// Folders with German names; each delta request takes its page from `rows`.
fn graph_api(rows: Rows) -> Api {
    Api::new(move |_, target, _| {
        let well_known = [
            ("inbox", "F1"),
            ("sentitems", "F2"),
            ("drafts", "F3"),
            ("deleteditems", "F4"),
            ("junkemail", "F5"),
        ];
        if let Some((_, id)) = well_known
            .iter()
            .find(|(name, _)| target.ends_with(&format!("/mailFolders/{name}")))
        {
            return (200, json!({"id":id}).to_string());
        }
        if target.ends_with("/archive") || target.ends_with("/outbox") {
            return (404, json!({"error":{"code":"ErrorItemNotFound","message":"x"}}).to_string());
        }
        for folder in ["F1", "F2", "F3", "F4", "F5"] {
            if target.contains(&format!("/mailFolders/{folder}/messages/delta")) {
                let kind = if target.contains("token=") { "next" } else { "full" };
                let (status, value) = rows
                    .lock()
                    .unwrap()
                    .remove(format!("{folder} {kind}").as_str())
                    .unwrap_or((200, json!([])));
                return (
                    status,
                    json!({"value":value,"@odata.deltaLink":format!("https://graph.microsoft.com/v1.0/me/mailFolders/{folder}/messages/delta?$deltatoken=1")}).to_string(),
                );
            }
        }
        if target.ends_with("$value") {
            return (200, mail("g@x", "a@x", ME, "Hallo", "b"));
        }
        if target.ends_with("/me") {
            return (200, json!({"id":"u","mail":ME}).to_string());
        }
        if target.contains("/mailFolders") {
            return (200, json!({"value":[
                {"id":"F1","displayName":"Posteingang"},
                {"id":"F2","displayName":"Gesendete Elemente"},
                {"id":"F3","displayName":"Entwürfe"},
                {"id":"F4","displayName":"Gelöschte Elemente"},
                {"id":"F5","displayName":"Junk-E-Mail"}
            ]}).to_string());
        }
        (200, "{}".into())
    })
}

fn graph_session(api: &Api) -> Session {
    let api = api.clone();
    session("graph", move || {
        Provider::Graph(MsgraphClientStd::new(api.stream(), "t", Default::default()))
    })
}

#[test]
fn outlook_mail_in_a_localised_inbox_notifies() {
    let rows = Rows::default();
    let api = graph_api(rows.clone());
    let mut session = graph_session(&api);
    let events = sync(&mut session);
    let folders = &events.iter().find(|e| e["event"] == "mail.folders").unwrap()["payload"]["folders"];
    let role = |id: &str| folders.as_array().unwrap().iter().find(|f| f["id"] == id).unwrap()["role"].clone();
    assert_eq!(role("F1"), "inbox");
    assert_eq!(role("F2"), "sent");
    assert_eq!(role("F5"), "spam");

    rows.lock().unwrap().insert("F1 next", (200, json!([{"id":"m1","conversationId":"c","isRead":false}])));
    let events = sync(&mut session);
    assert_eq!(messages(&events)[0]["history"], false);
}

#[test]
fn graph_sparse_rows_invalid_links_and_flags() {
    let rows = Rows::default();
    rows.lock().unwrap().insert("F1 full", (200, json!([
        {"id":"m1","conversationId":"c","isRead":true,"flag":{"flagStatus":"flagged"}},
        {"id":"m2","conversationId":"c","isRead":true}
    ])));
    let api = graph_api(rows.clone());
    let mut session = graph_session(&api);
    sync(&mut session);
    let entry = |s: &Session, key: &str| s.entries.iter().find(|e| e.key == key).unwrap().clone();
    assert!(entry(&session, "m1").folders.contains(&"__starred__".to_string()));

    // A row with only id and isRead keeps the rest.
    rows.lock().unwrap().insert("F1 next", (200, json!([{"id":"m1","isRead":false}])));
    sync(&mut session);
    let m1 = entry(&session, "m1");
    assert!(!m1.read);
    assert_eq!(m1.thread.as_deref(), Some("c"));
    assert!(m1.folders.contains(&"F1".to_string()));
    assert!(m1.folders.contains(&"__starred__".to_string()));

    // A move: removed from one folder, added to another processed later.
    rows.lock().unwrap().insert("F1 next", (200, json!([{"id":"m2","@removed":{"reason":"changed"}}])));
    rows.lock().unwrap().insert("F4 next", (200, json!([{"id":"m2","conversationId":"c","isRead":true}])));
    sync(&mut session);
    assert!(entry(&session, "m2").folders.contains(&"F4".to_string()));

    // An expired link redoes that folder only, without dropping what the capped round misses.
    session.c["sync_months"] = json!(12);
    sync(&mut session);
    api.log.lock().unwrap().clear();
    rows.lock().unwrap().insert("F1 next", (410, json!([])));
    sync(&mut session);
    let full: Vec<String> = api
        .requests()
        .into_iter()
        .filter(|r| r.contains("/messages/delta") && !r.contains("token="))
        .collect();
    assert_eq!(full.len(), 1, "{full:?}");
    assert!(full[0].contains("/mailFolders/F1/"));
    assert!(session.entries.iter().any(|e| e.key == "m1"));
}

#[test]
fn graph_delta_links_survive_a_restart() {
    let rows = Rows::default();
    rows.lock().unwrap().insert("F1 full", (200, json!([{"id":"m1","conversationId":"c","isRead":true}])));
    let api = graph_api(rows);
    let mut session = graph_session(&api);
    let events = sync(&mut session);
    let blob = events.iter().rev().find(|e| e["type"] == "session_save").unwrap()["data_base64"]
        .as_str()
        .unwrap()
        .to_string();
    let mut session = graph_session(&api);
    session.saved = decode_snapshot(&STANDARD.decode(blob).unwrap());
    api.log.lock().unwrap().clear();
    let events = sync(&mut session);
    assert!(messages(&events).is_empty());
    assert_eq!(session.index.len(), 1);
    assert!(api.requests().iter().filter(|r| r.contains("delta")).all(|r| r.contains("token=")));
}

#[test]
fn a_shared_mailbox_is_used_for_every_call() -> Result<()> {
    let api = graph_api(Default::default());
    let c = json!({"provider":"graph","shared_mailbox":"team@example.org"});
    let mut p = Provider::Graph(MsgraphClientStd::new(
        api.stream(),
        "t",
        provider::graph_options(&c),
    ));
    assert_eq!(p.identity(&c)?, "team@example.org");
    p.snapshot(None, &mut Default::default(), &mut || Ok(()))?;
    p.send(b"x", None)?;
    let requests = api.requests();
    assert!(requests.iter().all(|r| r.contains("/users/team")), "{requests:?}");
    assert!(requests.iter().any(|r| r.contains("sendMail")));
    assert_eq!(
        provider::graph_user_url(&c)?,
        "https://graph.microsoft.com/v1.0/users/team@example.org"
    );
    Ok(())
}

// ---- 10. IMAP folder roles

#[test]
fn localised_folder_names_get_roles_only_without_special_use() -> Result<()> {
    let server = Server::new(&[
        ("INBOX", ""),
        ("INBOX.Entw&APw-rfe", ""),
        ("Gesendet", ""),
        ("Papierkorb", "\\Trash"),
        ("Trash", ""),
        ("Projects/Sent", ""),
    ]);
    let folders = imap_provider(&server).snapshot(None, &mut Default::default(), &mut || Ok(()))?.folders;
    let find = |id: &str| folders.iter().find(|f| f["id"] == id).unwrap().clone();
    assert_eq!(find("INBOX")["role"], "inbox");
    assert_eq!(find("Gesendet")["role"], "sent");
    assert_eq!(find("Papierkorb")["role"], "trash");
    assert_eq!(find("Trash")["role"], "folder");
    assert_eq!(find("Projects/Sent")["role"], "folder");
    Ok(())
}

#[test]
fn non_ascii_folder_names_are_readable_and_recognised() -> Result<()> {
    let server = Server::new(&[("INBOX", ""), ("Entw&APw-rfe", "")]);
    let folders = imap_provider(&server).snapshot(None, &mut Default::default(), &mut || Ok(()))?.folders;
    let drafts = folders.iter().find(|f| f["id"] == "Entwürfe").unwrap();
    assert_eq!(drafts["name"], "Entwürfe");
    assert_eq!(drafts["role"], "drafts");
    Ok(())
}

// ---- 14, 15, 16, 17. protocol details

struct Smtp {
    replies: VecDeque<&'static str>,
    wire: Arc<Mutex<Vec<u8>>>,
}
impl std::io::Read for Smtp {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let Some(reply) = self.replies.pop_front() else {
            return Ok(0);
        };
        buf[..reply.len()].copy_from_slice(reply.as_bytes());
        Ok(reply.len())
    }
}
impl std::io::Write for Smtp {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.wire.lock().unwrap().extend_from_slice(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn smtp(replies: &[&'static str]) -> (io_smtp::client::SmtpClientStd, Arc<Mutex<Vec<u8>>>) {
    let wire = Arc::new(Mutex::new(Vec::new()));
    let stream = Smtp {
        replies: replies.iter().copied().collect(),
        wire: wire.clone(),
    };
    (io_smtp::client::SmtpClientStd::new(stream), wire)
}

#[test]
fn smtp_uses_login_when_plain_is_not_offered() -> Result<()> {
    let (mut client, wire) = smtp(&[
        "334 VXNlcm5hbWU6\r\n",
        "334 UGFzc3dvcmQ6\r\n",
        "235 ok\r\n",
        "250 localhost\r\n",
    ]);
    let c = json!({"email":ME,"password":"pw"});
    send::authenticate(&mut client, &["AUTH LOGIN"], &c)?;
    let wire = String::from_utf8(wire.lock().unwrap().clone())?;
    assert!(wire.starts_with("AUTH LOGIN"), "{wire}");
    assert!(!wire.contains("AUTH PLAIN"));
    Ok(())
}

#[test]
fn smtp_checks_the_size_limit_and_tells_uncertain_from_refused() {
    let to = vec!["you@example.org".to_string()];
    let (mut client, wire) = smtp(&[]);
    let error = send::transmit(&mut client, &["SIZE 1000"], ME, &to, vec![b'a'; 2000]).unwrap_err();
    assert!(error.to_string().contains("accepts at most"), "{error}");
    assert!(wire.lock().unwrap().is_empty());

    let (mut client, _) = smtp(&["250 ok\r\n", "250 ok\r\n", "354 go\r\n", "552 too big\r\n"]);
    let error = send::transmit::<&str>(&mut client, &[], ME, &to, b"x".to_vec()).unwrap_err();
    assert!(error.downcast_ref::<send::SendError>().is_none(), "{error}");

    // The connection drops after the body went out.
    let (mut client, _) = smtp(&["250 ok\r\n", "250 ok\r\n", "354 go\r\n"]);
    let error = send::transmit::<&str>(&mut client, &[], ME, &to, b"x".to_vec()).unwrap_err();
    assert_eq!(error.downcast_ref::<send::SendError>().unwrap().code, send::UNCERTAIN);
}

#[test]
fn gmail_permanent_delete_explains_itself() {
    let api = Api::new(|_, _, _| panic!("no request expected"));
    let mut p = Provider::Gmail(io_gmail::v1::client::GmailClientStd::new(
        api.stream(),
        "t",
        Default::default(),
    ));
    let error = p.mail_action(&Entry::default(), "delete", None, &[]).unwrap_err();
    assert!(error.to_string().contains("after 30 days"), "{error}");
}

fn response(status: u16, location: Option<&str>, body: Value) -> send::HttpResponse {
    send::HttpResponse {
        status,
        location: location.map(str::to_string),
        body: body.to_string().into_bytes(),
    }
}

#[test]
fn large_gmail_mail_uses_a_resumable_upload_on_a_trusted_host() -> Result<()> {
    let raw = vec![b'a'; 6 * 1024 * 1024];
    let mut log = Vec::new();
    let mut http = |r: send::HttpRequest| {
        log.push(format!("{} {} {}", r.method, r.url, r.body.len()));
        Ok(match r.method {
            "POST" => response(200, Some("https://www.googleapis.com/upload/session"), json!({})),
            _ => response(200, None, json!({"id":"1"})),
        })
    };
    send::gmail_upload(&mut http, "t", "POST", "messages/send", &json!({"threadId":"x"}), &raw, true)?;
    assert!(log[0].contains("/upload/gmail/v1/users/me/messages/send?uploadType=resumable"));
    assert_eq!(log[1], format!("PUT https://www.googleapis.com/upload/session {}", raw.len()));

    for location in ["http://www.googleapis.com/u", "https://evil.test/u"] {
        let mut calls = 0;
        let mut http = |_: send::HttpRequest| {
            calls += 1;
            Ok(response(200, Some(location), json!({})))
        };
        assert!(send::gmail_upload(&mut http, "t", "POST", "messages/send", &json!({}), &raw, true).is_err());
        assert_eq!(calls, 1);
    }
    let mut http = |r: send::HttpRequest| match r.method {
        "POST" => Ok(response(200, Some("https://www.googleapis.com/u"), json!({}))),
        _ => Err(anyhow::anyhow!("connection reset")),
    };
    let error = send::gmail_upload(&mut http, "t", "POST", "messages/send", &json!({}), &raw, true).unwrap_err();
    assert_eq!(error.downcast_ref::<send::SendError>().unwrap().code, send::UNCERTAIN);
    assert!(send::check_gmail_size(raw.len(), 26 * 1024 * 1024).is_err());
    Ok(())
}

#[test]
fn large_outlook_mail_uploads_attachments_then_sends_the_draft() -> Result<()> {
    let attachments = vec![("application/pdf".to_string(), "big.pdf".to_string(), vec![1u8; 4 * 1024 * 1024])];
    let mut log = Vec::new();
    let mut http = |r: send::HttpRequest| {
        log.push(format!("{} {} {}", r.method, r.url, r.token.is_some()));
        Ok(if r.url.ends_with("createUploadSession") {
            response(201, None, json!({"uploadUrl":"https://outlook.office.com/up"}))
        } else {
            response(202, None, json!({"id":"d1"}))
        })
    };
    let user = "https://graph.microsoft.com/v1.0/me";
    send::graph_upload(&mut http, "t", user, b"Subject: x\r\n\r\n", &attachments, true)?;
    assert_eq!(log[0], format!("POST {user}/messages true"));
    assert_eq!(log[1], format!("POST {user}/messages/d1/attachments/createUploadSession true"));
    assert_eq!(log[2], "PUT https://outlook.office.com/up false");
    assert_eq!(log.last().unwrap(), &format!("POST {user}/messages/d1/send true"));
    Ok(())
}

#[test]
fn common_providers_get_their_documented_hosts() {
    for (address, imap) in [
        ("a@icloud.com", "imap.mail.me.com"),
        ("a@me.com", "imap.mail.me.com"),
        ("a@mac.com", "imap.mail.me.com"),
        ("a@gmx.net", "imap.gmx.net"),
    ] {
        let c = json!({"email":address});
        assert_eq!(provider::endpoint(&c, "imap").unwrap().host_str(), Some(imap));
    }
}

// ---- 18. search outside the window

#[test]
fn search_finds_old_mail_and_later_syncs_keep_it() {
    let server = mailbox();
    let old = chrono::Utc::now().date_naive() - chrono::Months::new(30);
    server.lock().unwrap().add_dated("INBOX", &mail("old@x", "a@x", ME, "s", "needle"), old);
    let mut session = imap_session(&server);
    session.c["sync_months"] = json!(12);
    sync(&mut session);
    session.handle(&json!({"type":"search_mail","query":"needle","request_id":"s"}));
    let events = emitted();
    assert_eq!(messages(&events)[0]["history"], true);
    for restart in [false, true] {
        if restart {
            session = restarted(&events, &server);
            session.c["sync_months"] = json!(12);
        }
        assert!(messages(&sync(&mut session)).is_empty());
        assert_eq!(session.index.len(), 1);
    }
    server.lock().unwrap().folder("INBOX").messages.clear();
    session.force_full = true;
    sync(&mut session);
    assert!(session.index.is_empty() && session.state.found.is_empty());
}

// ---- 19. headers for the core

#[test]
fn authentication_and_unsubscribe_headers_are_reported() -> Result<()> {
    let raw = format!(
        "Authentication-Results: mx.example.org;\r\n spf=fail (ip; dmarc=pass) smtp.mailfrom=x;\r\n dkim=fail header.d=a; dkim=pass header.d=b; dmarc=fail\r\nAuthentication-Results: forged; dmarc=pass\r\nList-Unsubscribe: <http://insecure.test/u>, <https://list.test/u?a=1>,\r\n <mailto:leave@list.test>\r\nList-Unsubscribe-Post: List-Unsubscribe=One-Click\r\n{}",
        mail("l@x", "list@list.test", ME, "News", "b")
    );
    let (_, msg, _) = parse(raw.as_bytes(), ME, &Entry::default())?;
    assert_eq!(msg["email_auth"], json!({"spf":"fail","dkim":"pass","dmarc":"fail"}));
    assert_eq!(
        msg["email_unsubscribe"],
        json!({"http":"https://list.test/u?a=1","mailto":"mailto:leave@list.test","one_click":true})
    );
    let (_, plain, _) = parse(mail("p@x", "a@x", ME, "s", "b").as_bytes(), ME, &Entry::default())?;
    assert!(plain["email_auth"].is_null() && plain["email_unsubscribe"].is_null());
    Ok(())
}

#[test]
fn a_deliberate_resend_is_sent() {
    let server = mailbox();
    let (mut session, sent) = sender(&server);
    session.handle(&send_request("m1"));
    session.handle(&send_request("m1#1"));
    assert_eq!(sent.lock().unwrap().len(), 2);
}

#[test]
fn a_draft_save_without_its_files_asks_for_them() {
    let server = mailbox();
    let (mut session, _) = sender(&server);
    let mut request = json!({"type":"save_draft","conversation_id":"compose:1:bob@example.org","text":"t","request_id":"d","attachments":null});
    let error = bad_request(&mut session, request.clone());
    assert_eq!(error["code"], "attachments_needed");
    assert!(server.lock().unwrap().uids("Drafts").is_empty());
    request.as_object_mut().unwrap().remove("attachments");
    session.handle(&request);
    assert_eq!(server.lock().unwrap().uids("Drafts").len(), 1);
}

#[test]
fn avatars_are_https_images_of_limited_size() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}/p.png", listener.local_addr().unwrap());
    assert!(provider::avatar_client().unwrap().get(url).send().is_err());
    assert!(listener.accept().is_err(), "no connection over plain http");

    assert_eq!(
        provider::read_image("image/png; q=1", &b"x"[..]).unwrap(),
        "data:image/png;base64,eA=="
    );
    assert!(provider::read_image("text/html", &b"x"[..]).is_none());
    assert!(provider::read_image("", &b"x"[..]).is_none());
    // An endless body ends at the limit.
    assert!(provider::read_image("image/png", std::io::repeat(0)).is_none());
}

mod round2;
mod round3;
mod wiring;
