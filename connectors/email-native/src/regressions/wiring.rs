//! IDLE to publish, watcher shutdown, sends during a sync, and bounds of the helpers.
use super::*;
use std::io::{self, Read, Write};
use std::sync::mpsc::{Receiver, Sender};

/// An IMAP connection that only selects and idles; the test pushes what the server says.
struct IdleStream {
    said: Receiver<Vec<u8>>,
    say: Sender<Vec<u8>>,
    pending: Vec<u8>,
    log: Arc<Mutex<Vec<String>>>,
}

impl Read for IdleStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.pending.is_empty() {
            self.pending = self
                .said
                .recv_timeout(Duration::from_millis(5))
                .map_err(|_| io::Error::from(io::ErrorKind::WouldBlock))?;
        }
        let n = buf.len().min(self.pending.len());
        buf[..n].copy_from_slice(&self.pending[..n]);
        self.pending.drain(..n);
        Ok(n)
    }
}

impl Write for IdleStream {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        for line in String::from_utf8_lossy(data).lines() {
            let tag = line.split(' ').next().unwrap_or_default();
            let answer = if line.ends_with(" IDLE") {
                "+ idling\r\n".to_string()
            } else if line == "DONE" {
                "shuttle-idle OK\r\n".to_string()
            } else {
                format!("* 0 EXISTS\r\n{tag} OK done\r\n")
            };
            self.log.lock().unwrap().push(line.to_string());
            let _ = self.say.send(answer.into_bytes());
        }
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl io_imap::client::ImapStream for IdleStream {
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
    fn set_read_timeout(&self, _: Option<Duration>) -> io::Result<()> {
        Ok(())
    }
}

#[derive(Clone, Default)]
struct Idle {
    log: Arc<Mutex<Vec<String>>>,
    say: Arc<Mutex<Option<Sender<Vec<u8>>>>>,
}

impl Idle {
    fn connector(&self) -> watch::Connect {
        let idle = self.clone();
        Arc::new(move || {
            let (say, said) = mpsc::channel();
            *idle.say.lock().unwrap() = Some(say.clone());
            let mut imap = crate::imap::Imap::new(io_imap::client::ImapClientStd::new(IdleStream {
                said,
                say,
                pending: Vec::new(),
                log: idle.log.clone(),
            }));
            imap.caps.push(Capability::Idle);
            Ok(Provider::Imap(imap))
        })
    }
    fn push(&self, line: &str) {
        let say = self.say.lock().unwrap();
        say.as_ref().unwrap().send(line.as_bytes().to_vec()).unwrap();
    }
    fn saw(&self, end: &str) {
        wait(|| self.log.lock().unwrap().iter().any(|l| l.ends_with(end)));
    }
}

fn wait(mut done: impl FnMut() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < Duration::from_secs(10), "timed out");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn an_idle_wake_polls_and_publishes_and_disconnect_ends_the_watcher() {
    let server = mailbox();
    let mut session = imap_session(&server);
    let idle = Idle::default();
    session.fake_watch = Some(idle.connector());
    let (tx, rx) = mpsc::channel();
    let alive = Arc::new(AtomicBool::new(true));
    let player = {
        let (idle, server, tx, alive) = (idle.clone(), server.clone(), tx.clone(), alive.clone());
        std::thread::spawn(move || {
            idle.saw(" IDLE");
            server.lock().unwrap().add("INBOX", &mail("new@x", "a@x", ME, "s", "b"));
            let listed = server.lock().unwrap().count("LIST");
            idle.push("* 1 EXISTS\r\n");
            // The next poll on the clock is a minute away.
            wait(|| server.lock().unwrap().count("LIST") > listed);
            std::thread::sleep(Duration::from_millis(100));
            stop((tx, alive));
            idle.saw("DONE");
        })
    };
    run(session, rx, tx, alive);
    player.join().unwrap();
    let events = emitted();
    assert_eq!(messages(&events)[0]["message"]["id"], "new@x");
}

#[test]
fn signing_in_again_ends_the_old_watcher() {
    let idle = Idle::default();
    let mut workers = Workers::new();
    let (tx, rx) = mpsc::channel();
    let alive = Arc::new(AtomicBool::new(true));
    register(&mut workers, "a", tx.clone(), alive.clone());
    watch::spawn(idle.connector(), tx, alive.clone());
    idle.saw(" IDLE");
    register(&mut workers, "a", mpsc::channel().0, Arc::new(AtomicBool::new(true)));
    assert!(!alive.load(Ordering::Acquire));
    assert_eq!(rx.recv().unwrap()["type"], "disconnect");
    idle.saw("DONE");
}

#[test]
fn a_send_queued_during_a_sync_does_not_wait_for_it() {
    let server = mailbox();
    for n in 0..20 {
        server.lock().unwrap().add("INBOX", &mail(&format!("m{n}@x"), "a@x", ME, "s", "b"));
    }
    let (mut session, sent) = sender(&server);
    session.entries.clear();
    session.index.clear();
    session.force_full = true;
    let (tx, rx) = mpsc::channel();
    tx.send(send_request("r1")).unwrap();
    session.sync(&rx, &mut VecDeque::new()).unwrap();
    let events = emitted();
    assert_eq!(sent.lock().unwrap().len(), 1);
    let ok = events.iter().position(|e| e["type"] == "ok").unwrap();
    let first = events.iter().position(|e| e["event"] == "message.received").unwrap();
    assert!(ok < first, "{ok} {first}");
}

#[test]
fn refusals_space_out_and_a_missing_network_is_tried_again_soon() {
    let waits = |refused| (1..=6).map(|n| retry_delay(n, refused).as_secs()).collect::<Vec<_>>();
    assert_eq!(waits(true), [60, 120, 240, 480, 900, 900]);
    assert_eq!(waits(false), [60, 120, 120, 120, 120, 120]);
    assert_eq!(retry_delay(u32::MAX, true).as_secs(), 900);
}

/// Start an account while its server is out of reach, then send a mail.
fn start_offline(saved: Option<SavedSession>) -> Vec<Value> {
    emitted();
    let session = Session {
        account: "a".into(),
        c: json!({"provider":"imap","email":ME,"password":"pw","imap_host":"127.0.0.1","imap_port":"1"}),
        saved,
        ..Default::default()
    };
    let (tx, rx) = mpsc::channel();
    let core = tx.clone();
    let player = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        let _ = core.send(send_request("r1"));
        std::thread::sleep(Duration::from_millis(200));
        let _ = core.send(json!({"type":"save_draft","account_id":"a","request_id":"auto"}));
        std::thread::sleep(Duration::from_millis(200));
        let _ = core.send(json!({"type":"disconnect"}));
    });
    run(session, rx, tx, Arc::new(AtomicBool::new(true)));
    player.join().unwrap();
    emitted()
}

#[test]
fn an_account_that_worked_before_keeps_trying_when_started_offline() {
    let saved = SavedSession {
        provider: "imap".into(),
        email: ME.into(),
        index: Default::default(),
        routes: Default::default(),
        gmail_history: None,
        last_since: None,
        state: Default::default(),
    };
    let events = start_offline(Some(saved));
    let failures = |id: &str| {
        events.iter().filter(|e| e["type"] == "error" && e["request_id"].as_str().unwrap_or("") == id).count()
    };
    assert_eq!(failures("r1"), 1, "{events:?}");
    assert_eq!(failures("auto"), 1, "{events:?}");
    assert_eq!(failures(""), 2, "only the send makes it try again: {events:?}");
    let at = |id: &str| events.iter().rposition(|e| e["request_id"].as_str().unwrap_or("") == id).unwrap();
    assert!(at("") < at("r1"), "a send is only refused after another try: {events:?}");
    // Nothing may overwrite the saved state before it was loaded.
    assert!(!events.iter().any(|e| e["type"] == "session_save" || e["type"] == "send_journal"));

    let new_account = start_offline(None);
    assert_eq!(new_account.iter().filter(|e| e["type"] == "error").count(), 1);
}

#[test]
fn after_a_large_message_only_one_more_is_fetched_ahead() {
    let server = mailbox();
    for (n, size) in [10, 5 * 1024 * 1024, 10, 10].into_iter().enumerate() {
        let body = "a".repeat(size);
        server.lock().unwrap().add("INBOX", &mail(&format!("m{n}@x"), "a@x", ME, "s", &body));
    }
    let shared = server.clone();
    let mut prefetch = fetch::Prefetch::new(Arc::new(move || Ok(imap_provider(&shared))));
    let mut windows = vec![prefetch.ahead()];
    for uid in 1..=4 {
        let entry = Entry {
            key: format!("INBOX:1:{uid}"),
            folders: vec!["INBOX".into()],
            gen: 1,
            uid,
            ..Default::default()
        };
        prefetch.queue(&entry);
        prefetch.take(&entry.key, &mut || Ok(())).unwrap().unwrap().unwrap();
        windows.push(prefetch.ahead());
    }
    assert_eq!(windows, [2, 4, 1, 2, 4]);
}
