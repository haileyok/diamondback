//! What is durable, and the thread that makes it so.

use crate::dice::{Dice, Timing};
use crate::owner::Owner;
use crate::Contents;
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

pub struct Event {
    pub position: u64,
    pub account: u32,
    pub time_ms: u64,
    pub bytes: Arc<Vec<u8>>,
}

pub struct State {
    pub contents: Contents,
    /// Where the next batch begins.
    pub end: u64,
    /// Everything before it would survive a power cut.
    pub durable: u64,
    pub last_durable_event: Option<u64>,
    pub next_account: u32,
    /// Accounts whose repository comes as a whole
    pub loading: BTreeSet<u32>,
    pub waiting: Vec<(u64, Box<dyn FnOnce(io::Result<()>) + Send>)>,
    /// It takes no more batches.
    pub is_closed: bool,
    /// The sync thread has made its last call.
    pub has_ended: bool,
}

pub struct Shared {
    pub state: Mutex<State>,
    pub work: Condvar,
    pub wakes: Mutex<Vec<Arc<dyn Fn() + Send + Sync>>>,
    pub watches: Mutex<Vec<(Vec<Vec<u8>>, Arc<dyn Fn() + Send + Sync>)>>,
    pub dice: Arc<Dice>,
    timing: Timing,
}

pub fn failed() -> io::Error {
    io::Error::other("the model's sync was told to fail")
}

impl Shared {
    pub fn new(dice: Dice, timing: Timing) -> Shared {
        let owners = BTreeMap::from([(0, Arc::new(Owner::new(String::new())))]);
        Shared {
            state: Mutex::new(State {
                contents: Contents { owners, numbers: BTreeMap::new(), events: Vec::new() },
                end: 1 << 32,
                durable: 1 << 32,
                last_durable_event: None,
                next_account: 1,
                loading: BTreeSet::new(),
                waiting: Vec::new(),
                is_closed: false,
                has_ended: false,
            }),
            work: Condvar::new(),
            wakes: Mutex::new(Vec::new()),
            watches: Mutex::new(Vec::new()),
            dice: Arc::new(dice),
            timing,
        }
    }

    /// Everything that was submitted while the last sync ran is one group.
    pub fn sync(&self) {
        let mut count = 0;
        loop {
            let mut state = self.state.lock().unwrap();
            while state.durable == state.end && state.waiting.is_empty() {
                if state.is_closed {
                    state.has_ended = true;
                    return;
                }
                state = self.work.wait(state).unwrap();
            }
            let (start, end) = (state.durable, state.end);
            drop(state);
            std::thread::sleep(Duration::from_millis(self.timing.sync_ms));
            count += 1;

            let mut state = self.state.lock().unwrap();
            if count >= self.timing.fail_at {
                state.is_closed = true;
                state.has_ended = true;
                let waiting = std::mem::take(&mut state.waiting);
                drop(state);
                for (_, done) in waiting {
                    done(Err(failed()));
                }
                return;
            }
            state.durable = end;
            let events = state.contents.events.iter().map(|event| event.position).filter(|at| (start..end).contains(at));
            let last = events.last();
            state.last_durable_event = last.max(state.last_durable_event);
            let mut ready: Vec<_> = state.waiting.extract_if(.., |(ticket, _)| *ticket <= end).collect();
            drop(state);

            ready.sort_by_key(|it| it.0);
            for (_, done) in ready {
                done(Ok(()));
            }
            if last.is_some() {
                let wakes = self.wakes.lock().unwrap().clone();
                for wake in wakes {
                    wake();
                }
            }
        }
    }
}
