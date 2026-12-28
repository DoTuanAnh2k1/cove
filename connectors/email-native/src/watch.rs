//! IMAP IDLE on a connection of its own, so sends and commands never wait for it. It only
//! wakes the account's worker; polling stays the safety net.
use crate::imap::Imap;
use crate::provider::Provider;
use anyhow::{bail, ensure, Result};
use io_imap::types::response::Capability;
use serde_json::{json, Value};
use std::{
    io::{self, Read, Write},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    time::{Duration, SystemTime},
};

/// RFC 2177 wants IDLE renewed before 29 minutes.
const RENEW: Duration = Duration::from_secs(28 * 60);
/// Read timeout: how often a quiet connection wakes to look at the clock.
const TICK: Duration = Duration::from_secs(60);
const BACKOFF_MAX: Duration = Duration::from_secs(300);
const TAG: &str = "shuttle-idle";

#[derive(Default)]
struct Lines(Vec<u8>);

impl Lines {
    /// The next line, or `None` when the read timed out first.
    fn next(&mut self, stream: &mut (impl Read + ?Sized)) -> Result<Option<String>> {
        loop {
            if let Some(end) = self.0.windows(2).position(|w| w == b"\r\n") {
                let line = String::from_utf8_lossy(&self.0[..end]).into_owned();
                self.0.drain(..end + 2);
                return Ok(Some(line));
            }
            ensure!(self.0.len() < 64 * 1024, "IMAP line too long");
            let mut buf = [0u8; 1024];
            match stream.read(&mut buf) {
                Ok(0) => bail!("IMAP server closed the connection"),
                Ok(n) => self.0.extend_from_slice(&buf[..n]),
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    return Ok(None)
                }
                Err(e) => return Err(e.into()),
            }
        }
    }
}

/// Did the mailbox change? `* 3 EXISTS`, `* 2 EXPUNGE`, `* 1 FETCH (FLAGS ...)`.
fn is_change(line: &str) -> bool {
    let mut words = line.split(' ');
    words.next() == Some("*")
        && words.next().is_some_and(|n| n.parse::<u32>().is_ok())
        && words
            .next()
            .is_some_and(|w| ["EXISTS", "EXPUNGE", "FETCH"].iter().any(|k| w.eq_ignore_ascii_case(k)))
}

/// Read until a line passes `done`, reporting changes seen on the way.
fn wait_for(
    stream: &mut (impl Read + ?Sized),
    lines: &mut Lines,
    wake: &mut dyn FnMut(),
    done: impl Fn(&str) -> bool,
) -> Result<String> {
    loop {
        let line = lines.next(stream)?.ok_or_else(|| anyhow::anyhow!("IMAP server stopped answering"))?;
        if done(&line) {
            return Ok(line);
        }
        if is_change(&line) {
            wake();
        }
    }
}

/// IDLE on the selected mailbox until the account stops (`Ok`) or the connection fails.
pub fn idle<S: Read + Write + ?Sized>(
    stream: &mut S,
    active: &AtomicBool,
    wake: &mut dyn FnMut(),
    renew: Duration,
) -> Result<()> {
    let mut lines = Lines::default();
    while active.load(Ordering::Acquire) {
        stream.write_all(format!("{TAG} IDLE\r\n").as_bytes())?;
        stream.flush()?;
        let answer = wait_for(stream, &mut lines, wake, |l| {
            l.starts_with('+') || l.starts_with(TAG)
        })?;
        ensure!(answer.starts_with('+'), "IMAP server refused IDLE");
        // Wall clock: the monotonic one may stand still while the machine sleeps.
        let started = SystemTime::now();
        while active.load(Ordering::Acquire) && started.elapsed().unwrap_or(renew) < renew {
            let before = SystemTime::now();
            match lines.next(stream)? {
                Some(line) if line.starts_with("* BYE") => bail!("IMAP server said goodbye"),
                Some(line) if is_change(&line) => wake(),
                Some(_) => {}
                None => ensure!(
                    before.elapsed().unwrap_or_default() < TICK * 3,
                    "the machine was asleep"
                ),
            }
        }
        stream.write_all(b"DONE\r\n")?;
        stream.flush()?;
        // A dead connection shows up here at the latest.
        wait_for(stream, &mut lines, wake, |l| l.starts_with(TAG))?;
    }
    Ok(())
}

/// Keep a session going, waiting longer after each quick failure. `session` returns `Ok(false)`
/// when the server cannot IDLE at all.
pub fn supervise(
    active: &AtomicBool,
    mut session: impl FnMut(bool) -> Result<bool>,
    mut pause: impl FnMut(Duration),
) {
    let mut delay = Duration::from_secs(5);
    let mut again = false;
    while active.load(Ordering::Acquire) {
        let started = SystemTime::now();
        if matches!(session(again), Ok(false)) {
            return;
        }
        again = true;
        if started.elapsed().is_ok_and(|t| t > TICK) {
            delay = Duration::from_secs(5);
        }
        pause(delay);
        delay = (delay * 2).min(BACKOFF_MAX);
    }
}

fn pause(active: &AtomicBool, mut time: Duration) {
    while !time.is_zero() && active.load(Ordering::Acquire) {
        let step = time.min(Duration::from_secs(5));
        std::thread::sleep(step);
        time -= step;
    }
}

pub type Connect = Arc<dyn Fn() -> Result<Provider> + Send + Sync>;

pub fn spawn(connect: Connect, tx: mpsc::Sender<Value>, active: Arc<AtomicBool>) {
    std::thread::spawn(move || {
        let mut wake = || {
            let _ = tx.send(json!({"type":"sync_history","folder":"INBOX"}));
        };
        supervise(
            &active,
            |again| {
                let Provider::Imap(Imap { mut client, caps, .. }) = connect()? else {
                    return Ok(false);
                };
                if !caps.contains(&Capability::Idle) {
                    return Ok(false);
                }
                io_imap::client::ImapClient::select(
                    &mut client,
                    "INBOX".try_into()?,
                    Default::default(),
                )?;
                // Mail may have arrived while there was no connection.
                if again {
                    wake();
                }
                client.stream.set_read_timeout(Some(TICK))?;
                idle(client.stream.as_mut(), &active, &mut wake, RENEW)?;
                Ok(true)
            },
            |time| pause(&active, time),
        );
    });
}
