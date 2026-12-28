//! Message fetches during a listing: retried when the service says it is busy, and for the
//! HTTP APIs run a few at a time.
use crate::{
    provider::{self, Provider, Pulse},
    Entry,
};
use anyhow::{anyhow, Result};
use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    sync::{mpsc, Arc, Mutex},
    time::Duration,
};

const PARALLEL: usize = 4;
/// Messages fetched ahead of the one being processed, which bounds the memory held.
const AHEAD: usize = 8;
/// After a message this large only one more is fetched ahead.
const LARGE: usize = 4 * 1024 * 1024;
const RETRIES: u32 = 3;
const LISTING_RETRIES: u32 = 6;
/// The longest a listing keeps a waiting command from running.
const PATIENCE: Duration = Duration::from_secs(10);

thread_local! {static COMMAND_WAITING: Cell<bool> = const { Cell::new(false) };}

/// A command is queued behind the current pass, which then does not sit out a long wait.
pub fn command_waiting(waiting: bool) {
    COMMAND_WAITING.set(waiting);
}

/// Make a listing call, waiting out a busy service. `pulse` keeps sends and disconnects going.
pub fn listing<T, E: Into<anyhow::Error>>(
    pulse: &mut Pulse,
    mut call: impl FnMut() -> std::result::Result<T, E>,
) -> Result<T> {
    let mut attempt = 0;
    loop {
        pulse()?;
        let error: anyhow::Error = match call() {
            Ok(value) => return Ok(value),
            Err(error) => error.into(),
        };
        let delay = provider::busy_delay(&error, attempt).filter(|_| attempt < LISTING_RETRIES);
        let Some(delay) = delay else {
            return Err(error);
        };
        let scale = if cfg!(test) { 1000 } else { 1 };
        let mut left = delay / scale;
        while !left.is_zero() {
            if COMMAND_WAITING.get() && left > PATIENCE / scale {
                return Err(error);
            }
            let step = left.min(Duration::from_millis(200));
            std::thread::sleep(step);
            left -= step;
            pulse()?;
        }
        attempt += 1;
    }
}

pub type Connect = Arc<dyn Fn() -> Result<Provider> + Send + Sync>;

pub fn with_retry(provider: &mut Provider, e: &Entry) -> Result<Vec<u8>> {
    let mut attempt = 0;
    loop {
        match provider.listing_raw(e) {
            Err(error) if attempt < RETRIES => {
                let Some(delay) = provider::busy_delay(&error, attempt) else {
                    return Err(error);
                };
                std::thread::sleep(if cfg!(test) {
                    Duration::from_millis(1)
                } else {
                    delay
                });
                attempt += 1;
            }
            result => return result,
        }
    }
}

type Fetched = (String, Result<Vec<u8>>);

/// Worker threads with a connection each. They end when this is dropped.
pub struct Prefetch {
    jobs: mpsc::Sender<Entry>,
    results: mpsc::Receiver<Fetched>,
    ready: HashMap<String, Result<Vec<u8>>>,
    queued: HashSet<String>,
    ahead: usize,
}

impl Prefetch {
    pub fn new(connect: Connect) -> Self {
        let (jobs, queue) = mpsc::channel::<Entry>();
        let (done, results) = mpsc::channel();
        let queue = Arc::new(Mutex::new(queue));
        for _ in 0..PARALLEL {
            let (queue, done, connect) = (queue.clone(), done.clone(), connect.clone());
            std::thread::spawn(move || {
                let mut own = None;
                loop {
                    let Ok(e) = queue.lock().map_err(drop).and_then(|q| q.recv().map_err(drop))
                    else {
                        return;
                    };
                    if own.is_none() {
                        own = connect().ok();
                    }
                    let result = match own.as_mut() {
                        Some(provider) => with_retry(provider, &e),
                        None => Err(anyhow!("No connection")),
                    };
                    // A broken connection is not worth keeping.
                    if result.as_ref().is_err_and(provider::is_connection_error) {
                        own = None;
                    }
                    if done.send((e.key, result)).is_err() {
                        return;
                    }
                }
            });
        }
        Self {
            jobs,
            results,
            ready: HashMap::new(),
            queued: HashSet::new(),
            ahead: 2,
        }
    }

    /// How many messages to have queued, the current one included.
    pub fn ahead(&self) -> usize {
        self.ahead
    }

    pub fn queue(&mut self, e: &Entry) {
        if self.queued.insert(e.key.clone()) {
            let _ = self.jobs.send(e.clone());
        }
    }

    /// The fetched message, waiting for it if needed and calling `wait` meanwhile. `None` if
    /// it was never queued or the workers could not connect.
    pub fn take(&mut self, key: &str, wait: &mut Pulse) -> Result<Option<Result<Vec<u8>>>> {
        if !self.queued.contains(key) {
            return Ok(None);
        }
        while !self.ready.contains_key(key) {
            match self.results.recv_timeout(Duration::from_millis(200)) {
                Ok((key, result)) => {
                    self.ready.insert(key, result);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => wait()?,
                Err(_) => return Ok(None),
            }
        }
        Ok(match self.ready.remove(key) {
            Some(Err(e)) if e.to_string() == "No connection" => None,
            Some(Ok(raw)) => {
                // Sizes are not known before the fetch, so the window follows the last one.
                self.ahead = if raw.len() > LARGE {
                    1
                } else {
                    (self.ahead * 2).min(AHEAD)
                };
                Some(Ok(raw))
            }
            result => result,
        })
    }
}
