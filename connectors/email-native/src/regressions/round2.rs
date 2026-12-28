//! Restart, connection reuse, IDLE, listing cost, batching, invitations and trust.
use super::*;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::AtomicUsize;

fn saved(events: &[Value]) -> Option<Vec<u8>> {
    let save = events.iter().rev().find(|e| e["type"] == "session_save")?;
    STANDARD.decode(save["data_base64"].as_str()?).ok()
}

fn restarted(server: &Arc<Mutex<Server>>, blob: &[u8]) -> Session {
    let mut session = imap_session(server);
    session.saved = decode_snapshot(blob);
    session
}

fn simple(n: usize) -> String {
    mail(&format!("m{n}@x"), "a@x.test", ME, &format!("s{n}"), "body")
}

fn with_file(id: &str, from: &str, content: &[u8]) -> String {
    let raw = mail_builder::MessageBuilder::new()
        .message_id(id)
        .from(from)
        .to(ME)
        .subject("Files")
        .date(1_795_000_000_i64)
        .text_body("see file")
        .attachment("application/pdf", "report.pdf", content.to_vec())
        .write_to_vec()
        .unwrap();
    String::from_utf8(raw).unwrap()
}

fn downloaded(session: &mut Session, chat: &str, id: &str, index: u64) -> Vec<u8> {
    session.files_dir = std::env::temp_dir().join(format!("shuttle-test-{}", uuid::Uuid::new_v4()));
    session.handle(&json!({"type":"download_media","conversation_id":chat,"message_id":format!("{id}:file:{index}")}));
    let events = emitted();
    let event = events.iter().find(|e| e["event"] == "media.downloaded").unwrap();
    let bytes = std::fs::read(event["payload"]["media_path"].as_str().expect("no file")).unwrap();
    let _ = std::fs::remove_dir_all(&session.files_dir);
    bytes
}

// ---- 1. restart

#[test]
fn a_restart_resumes_without_listing_or_fetching_again() {
    let server = mailbox();
    server.lock().unwrap().condstore = true;
    for n in 0..5 {
        server.lock().unwrap().add("INBOX", &simple(n));
    }
    let blob = saved(&sync(&mut imap_session(&server))).unwrap();
    server.lock().unwrap().log.clear();

    let mut session = restarted(&server, &blob);
    let events = sync(&mut session);
    assert!(messages(&events).is_empty());
    {
        let server = server.lock().unwrap();
        for command in ["SELECT", "UID SEARCH", "UID FETCH"] {
            assert_eq!(server.count(command), 0, "{:?}", server.log);
        }
    }
    assert_eq!(session.index.len(), 5);

    server.lock().unwrap().add("INBOX", &simple(9));
    let events = sync(&mut session);
    assert_eq!(messages(&events).len(), 1);
    assert_eq!(messages(&events)[0]["history"], false);
}

#[test]
fn nothing_changed_means_nothing_saved() {
    let server = mailbox();
    server.lock().unwrap().add("INBOX", &simple(1));
    let mut session = imap_session(&server);
    assert!(saved(&sync(&mut session)).is_some());
    assert!(saved(&sync(&mut session)).is_none());
}

#[test]
fn state_without_a_listing_is_listed_again_without_new_mail() {
    let server = mailbox();
    server.lock().unwrap().add("INBOX", &simple(1));
    let blob = saved(&sync(&mut imap_session(&server))).unwrap();
    let mut old: Value = serde_json::from_slice(&blob).unwrap();
    let object = old.as_object_mut().unwrap();
    for key in ["entries", "imap", "months"] {
        object.remove(key);
    }
    let mut session = restarted(&server, &serde_json::to_vec(&old).unwrap());
    server.lock().unwrap().log.clear();
    let events = sync(&mut session);
    assert!(messages(&events).is_empty());
    assert!(server.lock().unwrap().count("UID SEARCH") > 0);
    assert_eq!(session.index.values().next().unwrap().id, "m1@x");
    // Garbage instead of state: everything is history, not news.
    let mut session = restarted(&server, b"{\"version\":99");
    let events = sync(&mut session);
    assert_eq!(messages(&events)[0]["history"], true);
}

#[test]
fn gmail_resumes_from_its_history_id_after_a_restart() {
    let api = Api::new(|_, target, _| {
        let body = if target.ends_with("/profile") {
            json!({"emailAddress":ME,"historyId":"7"})
        } else if target.contains("/labels") {
            json!({"labels":[{"id":"INBOX","name":"Inbox"}]})
        } else if target.contains("format=FULL") {
            return (200, gmail_full("g1", "g@x"));
        } else if target.contains("labelIds=INBOX") {
            json!({"messages":[{"id":"g1"}]})
        } else if target.contains("/history") {
            json!({"historyId":"7"})
        } else {
            json!({})
        };
        (200, body.to_string())
    });
    let gmail = |api: &Api| {
        let api = api.clone();
        session("gmail", move || {
            Provider::Gmail(io_gmail::v1::client::GmailClientStd::new(api.stream(), "t", Default::default()))
        })
    };
    let blob = saved(&sync(&mut gmail(&api))).unwrap();
    api.log.lock().unwrap().clear();
    let mut session = gmail(&api);
    session.saved = decode_snapshot(&blob);
    let events = sync(&mut session);
    assert!(messages(&events).is_empty());
    let requests = api.requests();
    assert!(requests.iter().any(|r| r.contains("/history")), "{requests:?}");
    assert!(!requests.iter().any(|r| r.contains("/messages?")), "{requests:?}");
}

#[test]
fn outlook_lists_each_folder_in_full_only_once() {
    let api = graph_api(Default::default());
    let mut session = graph_session(&api);
    session.c["sync_months"] = json!(3);
    sync(&mut session);
    sync(&mut session);
    let full = api
        .requests()
        .iter()
        .filter(|r| r.contains("/messages/delta") && !r.contains("token="))
        .count();
    assert_eq!(full, 5);
}

// ---- 2 and 4. one connection, cheap polls

#[test]
fn polls_share_one_connection_and_reconnect_when_it_dies() {
    let server = mailbox();
    server.lock().unwrap().add("INBOX", &simple(1));
    let mut session = imap_session(&server);
    for _ in 0..3 {
        sync(&mut session);
    }
    assert_eq!(server.lock().unwrap().connections, 1);
    server.lock().unwrap().epoch += 1;
    server.lock().unwrap().add("INBOX", &simple(2));
    assert_eq!(messages(&sync(&mut session)).len(), 1);
    assert_eq!(server.lock().unwrap().connections, 2);
}

#[test]
fn unchanged_folders_are_not_opened_and_condstore_sends_only_changes() {
    let server = mailbox();
    server.lock().unwrap().condstore = true;
    for n in 0..20 {
        server.lock().unwrap().add("INBOX", &simple(n));
        server.lock().unwrap().add("Archive", &simple(100 + n));
    }
    let mut session = imap_session(&server);
    sync(&mut session);
    server.lock().unwrap().log.clear();
    sync(&mut session);
    {
        let server = server.lock().unwrap();
        assert_eq!(server.count("STATUS"), 5);
        assert_eq!(server.count("SELECT"), 0, "{:?}", server.log);
    }

    // A star set elsewhere only moves the mod-sequence.
    {
        let mut server = server.lock().unwrap();
        server.folder("INBOX").messages[3].flags.push("\\Flagged".into());
        server.touch("INBOX", 4);
        server.log.clear();
    }
    sync(&mut session);
    {
        let server = server.lock().unwrap();
        assert_eq!(server.count("SELECT"), 1);
        assert_eq!(server.count("UID SEARCH"), 0, "{:?}", server.log);
        assert!(server.log.iter().any(|l| l.contains("CHANGEDSINCE")));
    }
    assert!(session.entries.iter().any(|e| e.uid == 4 && e.folders.contains(&"__starred__".into())));

    server.lock().unwrap().folder("INBOX").messages.remove(0);
    sync(&mut session);
    assert_eq!(session.entries.len(), 39);
    assert_eq!(session.index.len(), 39);
}

#[test]
fn a_wake_up_looks_past_status_at_the_inbox() {
    let server = mailbox();
    server.lock().unwrap().add("INBOX", &simple(1));
    let mut session = imap_session(&server);
    sync(&mut session);
    // Without CONDSTORE, STATUS does not show a star.
    server.lock().unwrap().folder("INBOX").messages[0].flags.push("\\Flagged".into());
    let starred = |s: &Session| s.entries[0].folders.contains(&"__starred__".to_string());
    sync(&mut session);
    assert!(!starred(&session));
    session.wake(&json!({"type":"sync_history","folder":"INBOX"}));
    sync(&mut session);
    assert!(starred(&session));
}

#[test]
fn an_unchanged_window_does_not_interrupt_a_sync() {
    let server = mailbox();
    let mut session = imap_session(&server);
    session.c["sync_months"] = json!(3);
    let (tx, rx) = mpsc::channel();
    tx.send(json!({"type":"set_mail_window","months":3})).unwrap();
    session.sync(&rx, &mut VecDeque::new()).unwrap();
    tx.send(json!({"type":"set_mail_window","months":6})).unwrap();
    session.force_full = true;
    let error = session.sync(&rx, &mut VecDeque::new()).unwrap_err();
    assert!(error.is::<Interrupted>());
}

// ---- 3. IDLE

#[test]
fn idle_wakes_renews_and_reports_a_closed_connection() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut out = stream.try_clone().unwrap();
        let mut lines = BufReader::new(stream).lines().map_while(Result::ok);
        let mut seen = vec![lines.next().unwrap()];
        out.write_all(b"+ idling\r\n* 3 EXISTS\r\n").unwrap();
        seen.push(lines.next().unwrap());
        out.write_all(b"shuttle-idle OK done\r\n").unwrap();
        seen.push(lines.next().unwrap());
        out.write_all(b"+ idling\r\n* BYE bye\r\n").unwrap();
        seen
    });
    let mut stream = std::net::TcpStream::connect(address).unwrap();
    stream.set_read_timeout(Some(Duration::from_millis(20))).unwrap();
    let mut wakes = 0;
    let result = watch::idle(
        &mut stream,
        &AtomicBool::new(true),
        &mut || wakes += 1,
        Duration::from_millis(100),
    );
    assert!(result.is_err());
    assert_eq!(wakes, 1);
    assert_eq!(server.join().unwrap(), ["shuttle-idle IDLE", "DONE", "shuttle-idle IDLE"]);
}

#[test]
fn a_server_that_keeps_closing_is_retried_ever_more_slowly() {
    let active = AtomicBool::new(true);
    let mut pauses = Vec::new();
    watch::supervise(
        &active,
        |_| anyhow::bail!("closed"),
        |time| {
            pauses.push(time.as_secs());
            if pauses.len() == 8 {
                active.store(false, Ordering::Release);
            }
        },
    );
    assert_eq!(pauses, [5, 10, 20, 40, 80, 160, 300, 300]);
    let mut sessions = 0;
    watch::supervise(
        &AtomicBool::new(true),
        |_| {
            sessions += 1;
            Ok(false)
        },
        |_| panic!("no retry without IDLE"),
    );
    assert_eq!(sessions, 1);
}

// ---- 5. listing cost

#[test]
fn recent_mail_is_delivered_first() {
    let server = mailbox();
    for n in 0..120 {
        server.lock().unwrap().add("INBOX", &simple(n));
        server.lock().unwrap().add("Archive", &simple(1000 + n));
    }
    let events = sync(&mut imap_session(&server));
    let first: Vec<usize> = messages(&events)
        .iter()
        .take(100)
        .map(|m| m["message"]["email_subject"].as_str().unwrap()[1..].parse().unwrap())
        .collect();
    assert!(first.iter().all(|n| *n % 1000 >= 70), "{first:?}");
}

#[test]
fn listing_skips_attachment_bytes_and_downloads_them_on_demand() {
    let server = mailbox();
    let pdf: Vec<u8> = (0..2_000_000u32).map(|n| (n % 251) as u8).collect();
    let picture = vec![7u8; 4000];
    let raw = mail_builder::MessageBuilder::new()
        .message_id("big@x")
        .from("a@x.test")
        .to(ME)
        .subject("Big")
        .text_body("plain words")
        .html_body("<p>rich words <img src=\"cid:logo\"></p>")
        .inline("image/png", "logo", picture.clone())
        .attachment("application/pdf", "report.pdf", pdf.clone())
        .write_to_vec()
        .unwrap();
    server.lock().unwrap().add("INBOX", std::str::from_utf8(&raw).unwrap());
    let mut session = imap_session(&server);
    let events = sync(&mut session);
    let sent = server.lock().unwrap().sent_bytes;
    assert!(sent < 40_000, "{sent} bytes to list a {} byte mail", raw.len());
    let message = &messages(&events)[0]["message"];
    assert_eq!(message["text"], "plain words");
    let html = message["email_html"].as_str().unwrap();
    assert!(html.contains(&format!("data:image/png;base64,{}", STANDARD.encode(&picture))), "{html}");
    let files = message["email_attachments"].as_array().unwrap();
    assert_eq!(files.len(), 1, "{files:?}");
    let size = files[0]["size"].as_u64().unwrap();
    assert!(size.abs_diff(2_000_000) < 20_000, "{size}");
    let chat = session.index.values().next().unwrap().chat.clone();
    let index = files[0]["index"].as_u64().unwrap();
    assert!(downloaded(&mut session, &chat, "big@x", index) == pdf);

    // The full copy found by search later is the same mail, not a second one.
    server.lock().unwrap().add("Archive", std::str::from_utf8(&raw).unwrap());
    let events = sync(&mut session);
    let ids: Vec<&str> = messages(&events).iter().filter_map(|m| m["message"]["id"].as_str()).collect();
    assert!(!ids.is_empty() && ids.iter().all(|id| id.starts_with("big@x") && !id.contains('#')), "{ids:?}");
}

fn gmail_many(busy: usize) -> Api {
    let refused = AtomicUsize::new(0);
    Api::new(move |_, target, _| {
        if let Some((id, _)) = target.split_once("?format=FULL") {
            let id = id.rsplit('/').next().unwrap();
            if refused.fetch_add(1, Ordering::SeqCst) < busy {
                return (429, "{}".into());
            }
            return (200, gmail_full(id, &format!("{id}@x")));
        }
        let body = if target.ends_with("/profile") {
            json!({"emailAddress":ME,"historyId":"7"})
        } else if target.contains("/labels") {
            json!({"labels":[{"id":"INBOX","name":"Inbox"}]})
        } else if target.contains("labelIds=INBOX") {
            json!({"messages":(10..40).map(|n| json!({"id":format!("m{n}")})).collect::<Vec<_>>()})
        } else {
            json!({})
        };
        (200, body.to_string())
    })
}

#[test]
fn gmail_fetches_a_few_at_a_time_and_waits_when_told_to() {
    let api = gmail_many(3);
    let gmail = |api: &Api| {
        Provider::Gmail(io_gmail::v1::client::GmailClientStd::new(api.stream(), "t", Default::default()))
    };
    let own = api.clone();
    let mut session = session("gmail", move || gmail(&own));
    let connections = Arc::new(AtomicUsize::new(0));
    let (shared, counted) = (api.clone(), connections.clone());
    session.fake_parallel = Some(Arc::new(move || {
        counted.fetch_add(1, Ordering::SeqCst);
        Ok(gmail(&shared))
    }));
    let events = sync(&mut session);
    assert_eq!(messages(&events).len(), 30);
    assert_eq!(messages(&events)[0]["message"]["id"], "m39@x");
    assert!((1..=4).contains(&connections.load(Ordering::SeqCst)));
    let gets = api.requests().iter().filter(|r| r.contains("format=FULL")).count();
    assert_eq!(gets, 33);
    assert!(session.state.failed.is_empty());
}

// ---- 6. batches

#[test]
fn imap_marks_a_thread_read_with_one_store() {
    let server = mailbox();
    for n in 0..5 {
        let reply = format!("References: <root@x>\r\n{}", simple(n));
        server.lock().unwrap().add("INBOX", &reply);
    }
    let mut session = imap_session(&server);
    sync(&mut session);
    server.lock().unwrap().log.clear();
    session.handle(&json!({"type":"mark_read","conversation_id":"mail:root@x"}));
    assert_eq!(server.lock().unwrap().count("UID STORE"), 1);
    assert!(server.lock().unwrap().folder("INBOX").messages.iter().all(|m| m.flags == ["\\Seen"]));
}

#[test]
fn outlook_marks_a_thread_read_in_batches_of_twenty() {
    let rows = Rows::default();
    let list: Vec<Value> = (0..25)
        .map(|n| json!({"id":format!("m{n:02}"),"conversationId":"c","isRead":false}))
        .collect();
    rows.lock().unwrap().insert("F1 full", (200, json!(list)));
    let api = graph_api(rows);
    let mut session = graph_session(&api);
    sync(&mut session);
    let sizes = Rc::new(RefCell::new(Vec::new()));
    let log = sizes.clone();
    session.fake_http = Some(Rc::new(move |r: send::HttpRequest| {
        assert!(r.url.ends_with("/$batch"), "{}", r.url);
        let body: Value = serde_json::from_slice(r.body)?;
        let requests = body["requests"].as_array().unwrap();
        log.borrow_mut().push(requests.len());
        let responses: Vec<Value> = requests.iter().map(|q| json!({"id":q["id"],"status":200})).collect();
        Ok(response(200, None, json!({"responses":responses})))
    }));
    session.handle(&json!({"type":"mark_read","conversation_id":"mail:c"}));
    assert_eq!(*sizes.borrow(), [20, 5]);
    assert!(session.entries.iter().all(|e| e.read));
}

#[test]
fn gmail_marks_a_thread_read_with_one_batch_modify() {
    let api = gmail_many(0);
    let own = api.clone();
    let mut session = session("gmail", move || {
        Provider::Gmail(io_gmail::v1::client::GmailClientStd::new(own.stream(), "t", Default::default()))
    });
    sync(&mut session);
    for entry in &mut session.entries {
        entry.read = false;
        session.index.get_mut(&entry.key).unwrap().chat = "mail:t".into();
    }
    api.log.lock().unwrap().clear();
    session.handle(&json!({"type":"mark_read","conversation_id":"mail:t"}));
    assert_eq!(api.requests(), ["POST /gmail/v1/users/me/messages/batchModify"]);
}

// ---- 7. invitations

const INVITE: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nMETHOD:REQUEST\r\n\
BEGIN:VTIMEZONE\r\nTZID:Europe/London\r\n\
BEGIN:DAYLIGHT\r\nDTSTART:19700329T010000\r\nRRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=-1SU\r\nTZOFFSETFROM:+0000\r\nTZOFFSETTO:+0100\r\nEND:DAYLIGHT\r\n\
BEGIN:STANDARD\r\nDTSTART:19701025T020000\r\nRRULE:FREQ=YEARLY;BYMONTH=10;BYDAY=-1SU\r\nTZOFFSETFROM:+0100\r\nTZOFFSETTO:+0000\r\nEND:STANDARD\r\n\
END:VTIMEZONE\r\n\
BEGIN:VEVENT\r\nUID:ev-1\r\nSEQUENCE:2\r\nSUMMARY:Plan\\, review\\nand lunch with a title long enough to be fol\r\n ded\r\n\
DTSTART;TZID=Europe/London:20270705T100000\r\nDTEND;TZID=Europe/London:20270105T110000\r\n\
RRULE:FREQ=WEEKLY;COUNT=3\r\nLOCATION:Room 1\r\n\
ORGANIZER;CN=\"Boss: A\":mailto:boss@example.net\r\n\
ATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:me@example.org\r\n\
ATTENDEE;PARTSTAT=ACCEPTED;CN=Bob:mailto:bob@example.net\r\n\
END:VEVENT\r\nEND:VCALENDAR\r\n";

fn invitation_mail(ics: &str) -> String {
    format!("Message-ID: <inv@x>\r\nFrom: boss@example.net\r\nTo: {ME}\r\nSubject: Plan\r\nContent-Type: text/calendar; method=REQUEST; charset=utf-8\r\n\r\n{ics}")
}

fn invite_of(ics: &str) -> Value {
    let (_, msg, _) = parse(invitation_mail(ics).as_bytes(), ME, &Entry::default()).unwrap();
    msg["email_invite"].clone()
}

#[test]
fn an_invitation_is_described_with_the_right_times() {
    let invite = invite_of(INVITE);
    assert_eq!(invite["method"], "REQUEST");
    assert_eq!(invite["uid"], "ev-1");
    assert_eq!(invite["sequence"], 2);
    assert_eq!(invite["summary"], "Plan, review\nand lunch with a title long enough to be folded");
    assert_eq!(invite["start"], "2027-07-05T10:00:00+01:00");
    assert_eq!(invite["end"], "2027-01-05T11:00:00+00:00");
    assert_eq!(invite["organizer"], json!({"name":"Boss: A","email":"boss@example.net"}));
    assert_eq!(invite["attendees"][1]["partstat"], "ACCEPTED");
    assert_eq!(invite["all_day"], false);

    let day = INVITE.replace("DTSTART;TZID=Europe/London:20270705T100000", "DTSTART;VALUE=DATE:20270705")
        .replace("DTEND;TZID=Europe/London:20270105T110000", "DURATION:P2D");
    let invite = invite_of(&day);
    assert_eq!((invite["start"].as_str(), invite["end"].as_str()), (Some("2027-07-05"), Some("2027-07-07")));
    assert_eq!(invite["all_day"], true);

    // No rules for the zone: no offset is invented and the card says whose clock it is.
    let unknown = INVITE.replace("TZID=Europe/London:2027", "TZID=Mars/Olympus:2027");
    let invite = invite_of(&unknown);
    assert_eq!(invite["start"], "2027-07-05T10:00:00");
    assert_eq!(invite["time_zone_unknown"], "Mars/Olympus");
    assert!(invite["summary"].as_str().unwrap().contains("10:00 Mars/Olympus time"));
}

#[test]
fn hostile_invitations_are_refused_not_fatal() {
    for ics in [
        "",
        "BEGIN:VCALENDAR",
        "BEGIN:VCALENDAR\nMETHOD:REQUEST\nBEGIN:VEVENT\nDTSTART:é\nEND:VEVENT\nEND:VCALENDAR",
        &"BEGIN:A\n".repeat(5000),
        "BEGIN:VCALENDAR\nMETHOD:REQUEST\nBEGIN:VEVENT\nDTSTART:99999999T999999Z\nDURATION:P99999999999999999999W\nEND:VEVENT\nEND:VCALENDAR",
        &format!("{INVITE}{}", "X:y\r\n".repeat(20_000)),
    ] {
        assert!(invite_of(ics).is_null(), "{ics:.80}");
    }
    let garbled = INVITE
        .replace("+0100", "+é1")
        .replace("BYDAY=-1SU", "BYDAY=é")
        .replace(";CN=Bob:", ";CN=\"é;:");
    invite_of(&garbled);
    for cut in (0..INVITE.len()).step_by(7) {
        invite_of(&INVITE[..cut]);
        let _ = invite::reply(&INVITE[..cut], "ACCEPTED", &[ME.into()], ME, "Me");
    }
}

#[test]
fn an_answer_goes_to_the_organizer_once_with_only_the_replying_attendee() {
    let server = mailbox();
    let mut session = imap_session(&server);
    sync(&mut session);
    let sent = Rc::new(RefCell::new(Vec::new()));
    let log = sent.clone();
    session.fake_smtp = Some(Box::new(move |to, raw| {
        log.borrow_mut().push((to.to_vec(), raw.to_vec()));
        Ok(())
    }));
    let request = json!({"type":"respond_invite","conversation_id":"mail:inv@x","message_id":"inv@x",
        "response":"accepted","ics":INVITE,"from_name":"Me\r\nBcc: spy@evil.test","request_id":"r1"});
    session.handle(&request);
    session.handle(&request);
    let answers: Vec<Value> = emitted().into_iter().filter(|e| e["type"] == "ok").collect();
    assert_eq!(answers.len(), 2);
    assert_eq!(answers[0]["message_id"], answers[1]["message_id"]);
    assert_eq!(sent.borrow().len(), 1);
    let (to, raw) = sent.borrow()[0].clone();
    assert_eq!(to, ["boss@example.net"]);
    let message = MessageParser::default().parse(&raw).unwrap();
    assert!(message.bcc().is_none());
    let calendar = message
        .parts
        .iter()
        .find(|p| p.content_type().is_some_and(|t| t.c_subtype.as_deref() == Some("calendar")))
        .unwrap();
    assert_eq!(calendar.content_type().unwrap().attribute("method"), Some("REPLY"));
    let ics = String::from_utf8_lossy(calendar.contents()).replace("\r\n ", "");
    assert!(ics.contains("METHOD:REPLY\r\n"), "{ics}");
    assert!(ics.contains("UID:ev-1\r\n") && ics.contains("SEQUENCE:2\r\n") && ics.contains("RRULE:FREQ=WEEKLY;COUNT=3"));
    assert!(ics.contains("DTSTAMP:"));
    assert_eq!(ics.matches("ATTENDEE").count(), 1, "{ics}");
    assert!(ics.contains("ATTENDEE;PARTSTAT=ACCEPTED;CN=\"Me Bcc: spy@evil.test\":mailto:me@example.org"), "{ics}");

    let bad = INVITE.replace("mailto:boss@example.net", "mailto:boss@example.net,spy@evil.test");
    let error = bad_request(&mut session, json!({"type":"respond_invite","response":"declined","ics":bad,"request_id":"r2"}));
    assert!(error["message"].as_str().unwrap().contains("organizer"), "{error}");
    session.fake_smtp = Some(Box::new(|_, _| Err(send::uncertain())));
    let retry = json!({"type":"respond_invite","response":"tentative","ics":INVITE,"request_id":"r3"});
    assert_eq!(bad_request(&mut session, retry.clone())["code"], "send_uncertain");
    session.fake_smtp = Some(Box::new(|_, _| panic!("sent again")));
    assert_eq!(bad_request(&mut session, retry)["code"], "send_uncertain");
}

// ---- 8. which authentication results count

#[test]
fn a_pass_is_only_believed_from_a_server_known_to_check_it() {
    let forged = format!(
        "Received: by mx.google.com\r\nAuthentication-Results: mx.google.com; spf=fail; dmarc=pass\r\n{}",
        mail("f@x", ME, ME, "Pay", "send money")
    );
    let read = |host: &str| {
        let server = mailbox();
        server.lock().unwrap().add("INBOX", &forged);
        let mut session = imap_session(&server);
        session.c["imap_host"] = json!(host);
        messages(&sync(&mut session))[0]["message"].clone()
    };
    let untrusted = read("mail.example.org");
    assert_eq!(untrusted["email_auth"], json!({"spf":"fail"}));
    assert_eq!(untrusted["email_self_spoof"], true);
    let trusted = read("imap.gmail.com");
    assert_eq!(trusted["email_auth"], json!({"spf":"fail","dmarc":"pass"}));
    assert!(trusted["email_self_spoof"].is_null());
}

// ---- 9. gaps left by round 1

fn smtp_server(replies: &'static [(&'static str, &'static str)]) -> (u16, std::thread::JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut out = stream.try_clone().unwrap();
        out.write_all(b"220 hi\r\n").unwrap();
        let mut seen = Vec::new();
        for line in BufReader::new(stream).lines().map_while(Result::ok) {
            let reply = replies
                .iter()
                .find(|(prefix, _)| line.starts_with(prefix))
                .map_or("250 ok\r\n", |(_, reply)| reply);
            seen.push(line);
            if out.write_all(reply.as_bytes()).is_err() {
                break;
            }
        }
        seen
    });
    (port, server)
}

#[test]
fn credentials_never_travel_without_starttls() {
    let cases: [&'static [(&str, &str)]; 2] = [
        &[("EHLO", "250-x\r\n250 AUTH PLAIN LOGIN\r\n")],
        &[("EHLO", "250-x\r\n250-STARTTLS\r\n250 AUTH PLAIN LOGIN\r\n"), ("STARTTLS", "454 no\r\n")],
    ];
    for replies in cases {
        let (port, server) = smtp_server(replies);
        let url = url::Url::parse(&format!("smtp://127.0.0.1:{port}")).unwrap();
        let c = json!({"email":ME,"password":"hunter2"});
        assert!(send::smtp(&c, &url, ME, &[ME.into()], b"x".to_vec()).is_err());
        let seen = server.join().unwrap();
        assert!(!seen.iter().any(|l| l.starts_with("AUTH")), "{seen:?}");
    }
}

#[test]
fn actions_on_a_suffixed_id_hit_the_right_mail() {
    let server = mailbox();
    server.lock().unwrap().can_move = true;
    server.lock().unwrap().add("INBOX", &with_file("x@y", "alice@example.org", b"genuine"));
    let mut session = imap_session(&server);
    sync(&mut session);
    server.lock().unwrap().add("INBOX", &with_file("x@y", "mallory@evil.test", b"forged"));
    sync(&mut session);
    let forged = session.index.values().find(|m| m.id.starts_with("x@y#")).unwrap().clone();

    assert_eq!(downloaded(&mut session, &forged.chat, &forged.id, 0), b"forged");
    session.handle(&json!({"type":"mark_read","conversation_id":forged.chat}));
    let flags: Vec<Vec<String>> = server.lock().unwrap().folder("INBOX").messages.iter().map(|m| m.flags.clone()).collect();
    assert_eq!(flags, [vec![], vec!["\\Seen".to_string()]]);
    session.handle(&json!({"type":"mail_action","action":"trash","conversation_id":forged.chat,"message_id":forged.id}));
    let server = server.lock().unwrap();
    assert_eq!(server.folders.iter().find(|f| f.name == "INBOX").unwrap().messages.len(), 1);
    let trash = &server.folders.iter().find(|f| f.name == "Trash").unwrap().messages;
    assert!(String::from_utf8_lossy(&trash[0].raw).contains("mallory"));
}

#[test]
fn large_mail_and_drafts_take_the_upload_path() {
    for (provider, size, expected) in [
        ("gmail", 6_000_000, "/upload/gmail/v1/users/me/"),
        ("graph", 4_000_000, "/v1.0/me/messages"),
    ] {
        let api = Api::new(|_, target, _| {
            let body = if target.ends_with("/profile") { json!({"emailAddress":ME}) } else { json!({"id":"1","message":{"id":"2"}}) };
            (202, body.to_string())
        });
        let own = api.clone();
        let mut session = session(provider, move || match provider {
            "gmail" => Provider::Gmail(io_gmail::v1::client::GmailClientStd::new(own.stream(), "t", Default::default())),
            _ => Provider::Graph(MsgraphClientStd::new(own.stream(), "t", Default::default())),
        });
        let urls = Rc::new(RefCell::new(Vec::new()));
        let log = urls.clone();
        session.fake_http = Some(Rc::new(move |r: send::HttpRequest| {
            log.borrow_mut().push(r.url.clone());
            Ok(response(
                200,
                Some("https://www.googleapis.com/u"),
                json!({"id":"d1","uploadUrl":"https://outlook.office.com/u"}),
            ))
        }));
        let file = json!([{"filename":"a.bin","mime":"application/octet-stream","data_base64":STANDARD.encode(vec![1u8; size])}]);
        for kind in ["save_draft", "send_message"] {
            urls.borrow_mut().clear();
            session.handle(&json!({"type":kind,"conversation_id":"compose:1:bob@example.org","subject":"s","text":"t","attachments":file,"request_id":kind}));
            let events = emitted();
            assert!(events.iter().any(|e| e["type"] == "ok"), "{provider} {kind} {events:?}");
            assert!(urls.borrow().first().is_some_and(|u| u.contains(expected)), "{provider} {kind} {:?}", urls.borrow());
        }
        urls.borrow_mut().clear();
        session.handle(&json!({"type":"save_draft","conversation_id":"compose:1:bob@example.org","text":"small","request_id":"small"}));
        assert!(urls.borrow().is_empty());
    }
}

#[test]
fn mail_deleted_inside_the_window_is_pruned_when_outlook_redoes_a_folder() {
    for status in [400, 410] {
        let rows = Rows::default();
        let row = |id: &str| json!({"id":id,"conversationId":"c","isRead":true,"receivedDateTime":chrono::Utc::now().to_rfc3339()});
        rows.lock().unwrap().insert("F1 full", (200, json!([row("m1"), row("m2")])));
        let api = graph_api(rows.clone());
        let mut session = graph_session(&api);
        session.c["sync_months"] = json!(6);
        sync(&mut session);
        rows.lock().unwrap().insert("F1 next", (status, json!([])));
        rows.lock().unwrap().insert("F1 full", (200, json!([row("m1")])));
        sync(&mut session);
        let keys: Vec<&str> = session.entries.iter().map(|e| e.key.as_str()).collect();
        assert_eq!(keys, ["m1"], "{status}");
    }
}

#[test]
fn search_reaches_beyond_the_window_on_gmail_and_outlook() {
    let gmail = Api::new(|_, target, _| {
        let body = if target.ends_with("/profile") {
            json!({"emailAddress":ME,"historyId":"7"})
        } else if target.contains("/labels") {
            json!({"labels":[{"id":"INBOX","name":"Inbox"}]})
        } else if target.contains("format=FULL") {
            return (200, gmail_full("old", "old@x"));
        } else if target.contains("format=MINIMAL") {
            json!({"id":"old","labelIds":["INBOX"]})
        } else if target.contains("q=invoice") {
            json!({"messages":[{"id":"old"}]})
        } else if target.contains("/history") {
            json!({"historyId":"8"})
        } else {
            json!({})
        };
        (200, body.to_string())
    });
    let own = gmail.clone();
    let mut session = session("gmail", move || {
        Provider::Gmail(io_gmail::v1::client::GmailClientStd::new(own.stream(), "t", Default::default()))
    });
    session.c["sync_months"] = json!(1);
    sync(&mut session);
    session.handle(&json!({"type":"search_mail","query":"invoice","request_id":"s"}));
    assert_eq!(messages(&emitted()).len(), 1);
    assert!(!gmail.requests().iter().any(|r| r.contains("q=invoice") && r.contains("after")));
    session.force_full = true;
    sync(&mut session);
    assert_eq!(session.index.len(), 1);

    let graph = Api::new(|_, target, _| {
        if target.contains("search=") {
            return (200, json!({"value":[{"id":"old","parentFolderId":"F1","isRead":true,"receivedDateTime":"2001-01-01T00:00:00Z"}]}).to_string());
        }
        if target.ends_with("$value") {
            return (200, mail("old@x", "a@x.test", ME, "invoice", "b"));
        }
        if target.ends_with("/me") {
            return (200, json!({"id":"u","mail":ME}).to_string());
        }
        if target.contains("/messages/delta") {
            return (200, json!({"value":[],"@odata.deltaLink":"https://graph.microsoft.com/v1.0/me/mailFolders/F1/messages/delta?$deltatoken=1"}).to_string());
        }
        if target.ends_with("/mailFolders") || target.contains("/mailFolders?") {
            return (200, json!({"value":[{"id":"F1","displayName":"Inbox"}]}).to_string());
        }
        (200, "{}".into())
    });
    let mut session = graph_session(&graph);
    session.c["sync_months"] = json!(1);
    sync(&mut session);
    session.handle(&json!({"type":"search_mail","query":"invoice","request_id":"s"}));
    assert_eq!(messages(&emitted()).len(), 1);
    sync(&mut session);
    assert_eq!(session.index.len(), 1);
}
