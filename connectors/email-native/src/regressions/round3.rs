//! Failure backoff, forged and moved own mail, window changes, throttling and saved state.
use super::*;
use std::sync::atomic::AtomicUsize;

const DAY: Duration = Duration::from_secs(24 * 3600);

fn blob_of(events: &[Value], kind: &str) -> Option<String> {
    let event = events.iter().rev().find(|e| e["type"] == kind)?;
    Some(event["data_base64"].as_str()?.to_string())
}

fn errors(events: &[Value]) -> usize {
    events.iter().filter(|e| e["type"] == "error").count()
}

// ---- 1. a failing sync

/// A signed-in account whose server refuses connections.
fn unreachable() -> Session {
    EMITTED.with(|e| e.borrow_mut().clear());
    Session {
        account: "a".into(),
        c: json!({"provider":"imap","email":ME,"password":"pw","imap_host":"127.0.0.1","imap_port":"1"}),
        connected: true,
        ..Default::default()
    }
}

/// Run the account loop while another thread plays the core and the IDLE watcher.
fn drive(session: Session, script: Vec<(u64, Value)>) -> Vec<Value> {
    let (tx, rx) = mpsc::channel();
    let own = tx.clone();
    let player = std::thread::spawn(move || {
        for (after, request) in script {
            std::thread::sleep(Duration::from_millis(after));
            let _ = own.send(request);
        }
        let _ = own.send(json!({"type":"disconnect"}));
    });
    run(session, rx, tx, Arc::new(AtomicBool::new(true)));
    player.join().unwrap();
    emitted()
}

fn idle_wake() -> Value {
    json!({"type":"sync_history","folder":"INBOX"})
}

#[test]
fn a_failed_idle_sync_does_not_retry_at_once() {
    let events = drive(
        unreachable(),
        vec![(100, idle_wake()), (100, idle_wake()), (300, idle_wake())],
    );
    assert!(errors(&events) <= 2, "{} errors", errors(&events));
}

#[test]
fn a_user_refresh_and_commands_run_at_once_while_backing_off() {
    let events = drive(
        unreachable(),
        vec![
            (100, json!({"type":"sync_history"})),
            (100, json!({"type":"search_mail","query":"x","request_id":"s"})),
            (100, idle_wake()),
            (100, idle_wake()),
        ],
    );
    assert!(events.iter().any(|e| e["type"] == "error" && e["request_id"] == "s"));
    // The first sync, the refresh the user asked for, and the failed search.
    assert_eq!(errors(&events), 3, "{events:?}");
}

// ---- 2. forged copies of sent mail

fn delivered(wire: &str) -> String {
    format!("Received: from mx.example.org by imap.example.org; Tue, 01 Dec 2026 10:00:01 +0000\r\n{wire}")
}

/// Send a mail with Cc to the user; returns the wire form and its Message-ID.
fn send_to_self(session: &mut Session, sent: &Sent, size: usize) -> (String, String) {
    let mut request = send_request("r1");
    request["cc"] = json!([ME]);
    request["html"] = json!("<p>the real words</p>");
    request["attachments"] = json!([{"name":"a.pdf","mime":"application/pdf","data_base64":STANDARD.encode(vec![b'A'; size])}]);
    session.handle(&request);
    let id = emitted()
        .iter()
        .find(|e| e["type"] == "ok")
        .expect("sent")["message_id"]
        .as_str()
        .unwrap()
        .to_string();
    let wire = sent.lock().unwrap()[0].1.clone();
    (wire, id)
}

fn swap_bytes(wire: &str, size: usize) -> String {
    let real = STANDARD.encode(vec![b'A'; size]);
    let evil = STANDARD.encode(vec![b'B'; size]);
    let mut out = wire.to_string();
    // The wire form wraps base64 lines.
    out = out.replace(&real[..76], &evil[..76]);
    assert_ne!(out, wire, "attachment not found on the wire");
    out
}

fn inbound_of(forge: impl Fn(&str) -> String, size: usize) -> (Value, String) {
    let server = mailbox();
    let (mut session, sent) = sender(&server);
    let (wire, id) = send_to_self(&mut session, &sent, size);
    let forged = delivered(&forge(&wire));
    server.lock().unwrap().add("INBOX", &forged);
    let events = sync(&mut session);
    let row = messages(&events)
        .into_iter()
        .find(|m| {
            m["message"]["email_html"]
                .as_str()
                .is_some()
                && session.index.iter().any(|(key, mail)| {
                    key.starts_with("INBOX:") && m["message"]["id"] == mail.id
                })
        })
        .expect("the delivered mail")["message"]
        .clone();
    (row, id)
}

#[test]
fn a_recipient_cannot_replace_sent_mail_with_other_html() {
    let (row, id) = inbound_of(|wire| wire.replace("the real =\r\nwords", "send money now"), 10);
    assert_ne!(row["id"], json!(id), "{row}");
    assert_eq!(row["from_me"], false);
}

#[test]
fn a_recipient_cannot_replace_sent_mail_with_other_attachments() {
    for size in [3000, 400_000] {
        let (row, id) = inbound_of(|wire| swap_bytes(wire, size), size);
        assert_ne!(row["id"], json!(id), "{size}");
        assert_eq!(row["from_me"], false, "{size}");
    }
}

#[test]
fn a_copy_that_failed_dmarc_is_not_the_sent_mail() {
    let (row, id) = inbound_of(
        |wire| format!("Authentication-Results: mx.example.org; dmarc=fail\r\n{wire}"),
        10,
    );
    assert_ne!(row["id"], json!(id));
}

#[test]
fn the_genuine_copy_of_a_mail_to_oneself_is_one_message() {
    for size in [10, 400_000] {
        let (row, id) = inbound_of(str::to_string, size);
        assert_eq!(row["id"], json!(id), "{size}");
        assert_eq!(row["from_me"], true);
    }
}

// ---- 3. own mail moved out of Sent

#[test]
fn own_mail_moved_out_of_sent_stays_the_same_own_mail() {
    let server = mailbox();
    let raw = mail("mine@x", ME, "bob@example.org", "Plan", "words");
    server.lock().unwrap().add("Sent", &raw);
    let mut session = imap_session(&server);
    sync(&mut session);
    server.lock().unwrap().folder("Sent").messages.clear();
    server.lock().unwrap().add("Archive", &raw);
    let events = sync(&mut session);
    let row = &messages(&events)[0]["message"];
    assert_eq!(row["id"], "mine@x", "{row}");
    assert_eq!(row["from_me"], true);
    // Also when it is only ever seen outside Sent.
    let mut fresh = imap_session(&server);
    let events = sync(&mut fresh);
    let row = &messages(&events)[0]["message"];
    assert!(row["email_self_spoof"].is_null(), "{row}");
    assert_eq!(row["from_me"], true);
    // A delivered one that nothing vouches for is still flagged.
    server.lock().unwrap().add("INBOX", &delivered(&mail("s@x", ME, ME, "s", "b")));
    let events = sync(&mut fresh);
    assert_eq!(messages(&events)[0]["message"]["email_self_spoof"], true);
}

// ---- 4. window change on Outlook

#[test]
fn outlook_prunes_mail_deleted_before_a_window_change() {
    let rows = Rows::default();
    let row = |id: &str, age: u32| {
        let at = chrono::Utc::now() - DAY * age;
        json!({"id":id,"conversationId":"c","isRead":true,"receivedDateTime":at.to_rfc3339()})
    };
    rows.lock().unwrap().insert("F1 full", (200, json!([row("m1", 1), row("m2", 2), row("old", 200)])));
    let api = graph_api(rows.clone());
    let mut session = graph_session(&api);
    session.c["sync_months"] = json!(12);
    sync(&mut session);
    rows.lock().unwrap().insert("F1 full", (200, json!([row("m1", 1)])));
    session.c["sync_months"] = json!(3);
    sync(&mut session);
    let keys: Vec<&str> = session.entries.iter().map(|e| e.key.as_str()).collect();
    // `m2` was deleted; `old` only left the window and stays.
    assert_eq!(keys, ["m1", "old"]);
}

// ---- 5. throttling

/// A Gmail account with one message, where `fail` may answer a request first.
fn gmail_api(fail: impl FnMut(&str) -> Option<u16> + Send + 'static) -> Api {
    let mut fail = fail;
    Api::new(move |_, target, _| {
        if let Some(status) = fail(target) {
            return (status, "{}".into());
        }
        if target.contains("format=FULL") {
            return (200, gmail_full("g1", "g@x"));
        }
        let body = if target.ends_with("/profile") {
            json!({"emailAddress":ME,"historyId":"7"})
        } else if target.contains("/labels") {
            json!({"labels":[{"id":"INBOX","name":"Inbox"}]})
        } else if target.contains("labelIds=INBOX") {
            json!({"messages":[{"id":"g1"}]})
        } else if target.contains("/history") {
            json!({"historyId":"8","history":[{"id":"1","messagesAdded":[{"message":{"id":"gone"}}]}]})
        } else {
            json!({})
        };
        (200, body.to_string())
    })
}

fn gmail_session(api: &Api) -> Session {
    let api = api.clone();
    session("gmail", move || {
        Provider::Gmail(io_gmail::v1::client::GmailClientStd::new(api.stream(), "t", Default::default()))
    })
}

fn try_sync(s: &mut Session) -> Result<()> {
    let (_tx, rx) = mpsc::channel();
    s.sync(&rx, &mut VecDeque::new())
}

/// Refuse the first `times` requests containing `part`.
fn busy(part: &'static str, times: usize) -> impl FnMut(&str) -> Option<u16> + Send {
    let mut left = times;
    move |target: &str| {
        (target.contains(part) && left > 0).then(|| {
            left -= 1;
            429
        })
    }
}

#[test]
fn a_throttled_gmail_listing_waits_and_goes_on() {
    for part in ["/profile", "/labels", "labelIds=INBOX", "/drafts"] {
        let api = gmail_api(busy(part, 3));
        let mut session = gmail_session(&api);
        try_sync(&mut session).unwrap_or_else(|e| panic!("{part}: {e}"));
        assert_eq!(session.index.len(), 1, "{part}");
    }
}

#[test]
fn a_throttled_outlook_listing_waits_and_goes_on() {
    for (part, status) in [("messages/delta", 429), ("/mailFolders", 503)] {
        let rows = Rows::default();
        rows.lock().unwrap().insert("F1 full", (200, json!([{"id":"m1","conversationId":"c"}])));
        let inner = graph_api(rows);
        let refused = AtomicUsize::new(0);
        let api = Api::new(move |method, target, body| {
            if target.contains(part) && refused.fetch_add(1, Ordering::SeqCst) < 3 {
                return (status, "{}".into());
            }
            let mut stream = inner.stream();
            forward(&mut stream, method, target, body)
        });
        let mut session = graph_session(&api);
        try_sync(&mut session).unwrap_or_else(|e| panic!("{part}: {e}"));
        assert_eq!(session.index.len(), 1, "{part}");
    }
}

/// Ask another fake for its answer.
fn forward(stream: &mut crate::fake::ApiStream, method: &str, target: &str, body: &str) -> (u16, String) {
    use std::io::{Read, Write};
    write!(stream, "{method} {target} HTTP/1.1\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).unwrap();
    let answer = String::from_utf8(answer).unwrap();
    let status = answer.split(' ').nth(1).unwrap().parse().unwrap();
    (status, answer.split_once("\r\n\r\n").unwrap().1.to_string())
}

#[test]
fn a_gmail_history_failure_is_not_a_full_listing() {
    let api = gmail_api(|_| None);
    let mut session = gmail_session(&api);
    try_sync(&mut session).unwrap();
    session.gmail_history = Some("1".into());
    let broken = gmail_api(|target| target.contains("/history").then_some(500));
    let own = broken.clone();
    session.fake = Some(Box::new(move || {
        Provider::Gmail(io_gmail::v1::client::GmailClientStd::new(own.stream(), "t", Default::default()))
    }));
    assert!(try_sync(&mut session).is_err());
    let requests = broken.requests();
    assert!(!requests.iter().any(|r| r.contains("/messages?")), "{requests:?}");
    assert_eq!(session.index.len(), 1);
}

#[test]
fn a_gmail_message_gone_from_history_is_skipped() {
    let api = gmail_api(|target| target.contains("/messages/gone").then_some(404));
    let mut session = gmail_session(&api);
    try_sync(&mut session).unwrap();
    session.gmail_history = Some("1".into());
    api.log.lock().unwrap().clear();
    try_sync(&mut session).unwrap();
    let requests = api.requests();
    assert!(!requests.iter().any(|r| r.contains("/messages?")), "{requests:?}");
    assert_eq!(session.index.len(), 1);
}

#[test]
fn a_throttled_listing_gives_way_to_a_waiting_command() {
    let api = gmail_api(busy("/labels", 1000));
    let mut session = gmail_session(&api);
    let (tx, rx) = mpsc::channel();
    tx.send(json!({"type":"mail_action","message_id":"x","action":"archive"})).unwrap();
    let mut backlog = VecDeque::new();
    assert!(session.sync(&rx, &mut backlog).is_err());
    let tries = api.requests().iter().filter(|r| r.contains("/labels")).count();
    assert!((2..=5).contains(&tries), "{tries}");
    assert_eq!(backlog.len(), 1);
}

// ---- 6. saved state

fn journalled(server: &Arc<Mutex<Server>>, request: Value) -> Session {
    let server = server.clone();
    let mut session = new_session("a".into(), &request);
    session.fake = Some(Box::new(move || imap_provider(&server)));
    session.c = json!({"provider":"imap","email":ME,"password":"pw"});
    EMITTED.with(|e| e.borrow_mut().clear());
    session
}

#[test]
fn a_send_saves_the_small_journal_not_the_whole_session() {
    let server = mailbox();
    let mut session = journalled(&server, json!({"send_journal":""}));
    sync(&mut session);
    session.fake_smtp = Some(Box::new(|_, _| {
        let journal = EMITTED.with(|e| e.borrow().iter().any(|e| e["type"] == "send_journal"));
        assert!(journal, "nothing recorded before the transmission");
        Ok(())
    }));
    session.handle(&send_request("r1"));
    let events = emitted();
    assert!(events.iter().any(|e| e["type"] == "ok"), "{events:?}");
    assert!(!events.iter().any(|e| e["type"] == "session_save"));
    let journal = blob_of(&events, "send_journal").unwrap();

    // Killed before any full save: not sent again, and the copy lands in the same chat.
    let mut session = journalled(&server, json!({"send_journal":journal}));
    sync(&mut session);
    session.fake_smtp = Some(Box::new(|_, _| panic!("sent twice")));
    let events = emitted();
    assert!(events.is_empty());
    session.handle(&send_request("r1"));
    assert!(emitted().iter().any(|e| e["type"] == "ok"));
    assert!(session.routes.sent.values().any(|m| m.chat == "compose:1:bob@example.org"));
}

#[test]
fn a_delivered_record_wins_over_a_pending_one() {
    let journal = |sent: bool| {
        STANDARD.encode(json!([{"request_id":"r1","message_id":"m@x","sent":sent}]).to_string())
    };
    for (in_journal, in_session) in [(true, false), (false, true)] {
        let server = mailbox();
        let saved = json!({"version":4,"provider":"imap","email":ME,"index":{},
            "routes":{"sent":{},"threads":{}},
            "sends":[{"request_id":"r1","message_id":"m@x","sent":in_session}]});
        let mut session = journalled(
            &server,
            json!({"send_journal":journal(in_journal),"session_blob":STANDARD.encode(saved.to_string())}),
        );
        sync(&mut session);
        session.handle(&send_request("r1"));
        let events = emitted();
        assert!(events.iter().any(|e| e["type"] == "ok"), "{events:?}");
    }
}

#[test]
fn an_older_core_still_gets_the_session_around_a_send() {
    let server = mailbox();
    let (mut session, _) = sender(&server);
    session.handle(&send_request("r1"));
    let events = emitted();
    assert!(events.iter().any(|e| e["type"] == "session_save"));
    assert!(!events.iter().any(|e| e["type"] == "send_journal"));
}

#[test]
fn a_first_sync_does_not_save_every_250_mails() {
    let server = mailbox();
    for n in 0..600 {
        server.lock().unwrap().add("INBOX", &mail(&format!("m{n}@x"), "a@x", ME, "s", "b"));
    }
    let events = sync(&mut imap_session(&server));
    let saves = events.iter().filter(|e| e["type"] == "session_save").count();
    assert_eq!(saves, 1);
}

#[test]
fn read_flags_alone_are_saved_after_a_while() {
    let server = mailbox();
    server.lock().unwrap().add("INBOX", &mail("m@x", "a@x", ME, "s", "b"));
    let mut session = imap_session(&server);
    sync(&mut session);
    let flag = |server: &Arc<Mutex<Server>>, flag: &str| {
        let mut server = server.lock().unwrap();
        server.folder("INBOX").messages[0].flags = vec![flag.to_string()];
    };
    flag(&server, "\\Seen");
    let events = sync(&mut session);
    assert!(events.iter().any(|e| e["event"] == "mail.state"));
    assert!(blob_of(&events, "session_save").is_none());
    // Later the change is written even if nothing else happens.
    session.saved_at.set(Instant::now().checked_sub(Duration::from_secs(6 * 60)));
    assert!(blob_of(&sync(&mut session), "session_save").is_some());
}

// ---- 7. entries from before fingerprints

#[test]
fn without_fingerprints_the_correspondent_must_match() {
    let parsed = |from: &str| {
        let (mut mail, _, _) = parse(mail("x@y", from, ME, "Hi", "b").as_bytes(), ME, &Entry::default()).unwrap();
        mail.fp = None;
        mail
    };
    let alice = parsed("alice@example.org");
    assert!(identity::same_mail(&alice, &parsed("alice@example.org"), Default::default()));
    assert!(!identity::same_mail(&alice, &parsed("mallory@evil.test"), Default::default()));
}

// ---- 8. the size header

#[test]
fn a_senders_size_header_is_not_believed() -> Result<()> {
    let raw = "Message-ID: <s@x>\r\nFrom: a@x\r\nContent-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\nContent-Type: application/pdf; name=a.pdf\r\nContent-Disposition: attachment\r\nX-Shuttle-Size: 999999999\r\n\r\nabc\r\n--b--\r\n";
    let (mail, msg, files) = parse(raw.as_bytes(), ME, &Entry::default())?;
    assert_eq!(files[0].size, 3, "{msg}");
    assert!(!mail.fp.unwrap().partial);
    Ok(())
}

// ---- 9. many pending messages

#[test]
fn many_pending_messages_are_skipped_in_linear_time() {
    let rows = Rows::default();
    let list: Vec<Value> = (0..40_000).map(|n| json!({"id":format!("m{n:05}"),"conversationId":"c"})).collect();
    rows.lock().unwrap().insert("F1 full", (200, json!(list)));
    let api = graph_api(rows);
    let mut session = graph_session(&api);
    for n in 0..40_000 {
        session.state.failed.insert(
            format!("m{n:05}"),
            Failure { attempts: MAX_ATTEMPTS, ..Default::default() },
        );
    }
    let started = Instant::now();
    sync(&mut session);
    assert_eq!(session.entries.len(), 40_000);
    assert!(started.elapsed() < Duration::from_secs(8), "{:?}", started.elapsed());
}

// ---- 10. STATUS on the kept connection

#[test]
fn status_never_names_the_selected_folder() {
    let server = mailbox();
    let mut session = imap_session(&server);
    for n in 0..3 {
        server.lock().unwrap().add("Trash", &mail(&format!("m{n}@x"), "a@x", ME, "s", "b"));
        sync(&mut session);
    }
    assert_eq!(server.lock().unwrap().status_of_selected, 0);
    assert_eq!(session.index.len(), 3);
}
