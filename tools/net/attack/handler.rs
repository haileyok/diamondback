//! A handler that counts every source, callback and reply, and answers so that a mistake shows. Rattle's compiler takes this file too, so that the
//! attacks can run against what it makes (compiled.sh).
#![allow(dead_code)]

use std::fs::File;
use std::io::ErrorKind;
use std::net::SocketAddr;
use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering::SeqCst};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use http::*;

// ---- What is alive

#[derive(Default)]
pub struct Counts {
    pub sources: AtomicI64,
    pub sources_made: AtomicU64,
    /// `next` was called after `Wait` with no wake in between.
    pub uncalled: AtomicU64,
    pub fetches: AtomicI64,
    pub fetches_made: AtomicU64,
    /// A `done` was dropped and never called.
    pub undone: AtomicU64,
    pub handled: AtomicU64,
    pub replies: AtomicI64,
}

impl Counts {
    /// sources, sources made, calls before the wake, fetches, fetches made, never called, handled, reads that gave up
    pub fn line(&self) -> String {
        let all = [
            self.sources.load(SeqCst),
            self.sources_made.load(SeqCst) as i64,
            self.uncalled.load(SeqCst) as i64,
            self.fetches.load(SeqCst),
            self.fetches_made.load(SeqCst) as i64,
            self.undone.load(SeqCst) as i64,
            self.handled.load(SeqCst) as i64,
            GAVE_UP.load(SeqCst) as i64,
        ];
        all.map(|it| it.to_string()).join(" ")
    }
}

/// Counts a `done` until it is called or dropped.
pub struct Pending(Arc<Counts>, bool);

impl Pending {
    pub fn new(counts: &Arc<Counts>) -> Pending {
        counts.fetches.fetch_add(1, SeqCst);
        counts.fetches_made.fetch_add(1, SeqCst);
        Pending(counts.clone(), false)
    }

    pub fn called(mut self) {
        self.1 = true;
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.0.fetches.fetch_sub(1, SeqCst);
        if !self.1 {
            self.0.undone.fetch_add(1, SeqCst);
        }
    }
}

/// The bytes that a token stands for, so that a body from another request is recognised.
pub fn pattern(token: &str, size: usize) -> Vec<u8> {
    let mut state = token.bytes().fold(0xcbf2_9ce4_8422_2325u64, |it, byte| (it ^ byte as u64).wrapping_mul(0x100_0000_01b3)) | 1;
    let mut out = Vec::with_capacity(size + 8);
    while out.len() < size {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        out.extend_from_slice(&state.to_le_bytes());
    }
    out.truncate(size);
    out
}

/// Gives `bytes` in pieces, and waits now and then until the ticker wakes it.
pub struct Pieces {
    pub counts: Arc<Counts>,
    pub bytes: Vec<u8>,
    pub at: usize,
    pub piece: usize,
    /// A wait after each so many pieces. 0 is never.
    pub waits_each: usize,
    pub given: usize,
    pub fails_at: usize,
    pub waker: Option<Waker>,
    pub ticker: Arc<Ticker>,
    pub is_waiting: Arc<AtomicBool>,
    pub close: (u16, String),
}

impl Pieces {
    pub fn new(counts: &Arc<Counts>, ticker: &Arc<Ticker>, bytes: Vec<u8>, piece: usize, waits_each: usize, fails_at: usize) -> Pieces {
        counts.sources.fetch_add(1, SeqCst);
        counts.sources_made.fetch_add(1, SeqCst);
        Pieces {
            counts: counts.clone(),
            bytes,
            at: 0,
            piece: piece.max(1),
            waits_each,
            given: 0,
            fails_at,
            waker: None,
            ticker: ticker.clone(),
            is_waiting: Arc::new(AtomicBool::new(false)),
            close: (1000, String::new()),
        }
    }
}

impl Source for Pieces {
    fn start(&mut self, waker: Waker) {
        assert!(self.waker.is_none(), "started twice");
        self.waker = Some(waker);
    }

    fn next(&mut self, _room: usize) -> Next {
        assert!(self.waker.is_some(), "not started");
        if self.is_waiting.load(SeqCst) {
            self.counts.uncalled.fetch_add(1, SeqCst);
        }
        if self.at >= self.fails_at {
            return Next::Fail;
        }
        if self.at == self.bytes.len() {
            return Next::End;
        }
        if self.waits_each > 0 && self.given == self.waits_each {
            self.given = 0;
            self.is_waiting.store(true, SeqCst);
            self.ticker.add(self.waker.clone().unwrap(), self.is_waiting.clone());
            return Next::Wait;
        }
        self.given += 1;
        let end = (self.at + self.piece).min(self.bytes.len()).min(self.fails_at);
        let piece = self.bytes[self.at..end].to_vec();
        self.at = end;
        Next::Data(Arc::new(piece))
    }

    fn close(&mut self) -> (u16, String) {
        self.close.clone()
    }
}

impl Drop for Pieces {
    fn drop(&mut self) {
        self.counts.sources.fetch_sub(1, SeqCst);
    }
}

/// Wakes those who wait, a millisecond later.
#[derive(Default)]
pub struct Ticker(Mutex<Vec<(Waker, Arc<AtomicBool>)>>);

impl Ticker {
    pub fn start() -> Arc<Ticker> {
        let it = Arc::new(Ticker::default());
        let there = it.clone();
        thread::spawn(move || loop {
            thread::sleep(Duration::from_millis(1));
            let waiting = std::mem::take(&mut *there.0.lock().unwrap());
            for (_, is_waiting) in &waiting {
                is_waiting.store(false, SeqCst);
            }
            wake_all(&waiting.into_iter().map(|it| it.0).collect::<Vec<_>>());
        });
        it
    }

    fn add(&self, waker: Waker, is_waiting: Arc<AtomicBool>) {
        self.0.lock().unwrap().push((waker, is_waiting));
    }
}

// ---- The handler

pub struct Counting {
    pub counts: Arc<Counts>,
    pub ticker: Arc<Ticker>,
    pub client: Client,
    pub limits: ClientLimits,
    pub file: std::path::PathBuf,
    group: Mutex<Sender<(Reply, Response)>>,
    /// Bodies are read on a few threads.
    readers: Mutex<Sender<(Head, Incoming, Reply)>>,
}

pub fn number(head: &Head, name: &str, default: usize) -> usize {
    head.query_value(name).and_then(|it| it.parse().ok()).unwrap_or(default)
}

/// How many bytes to make up. A spoiled request may ask for any number, and memory for those has to be there at once.
fn made_up(head: &Head) -> usize {
    number(head, "n", 0).min(20_000_000)
}

fn with_id(head: &Head, status: u16, body: Body) -> Response {
    let mut response = Response::new(status, body);
    response.headers.add("X-Id", head.query_value("id").unwrap_or("none"));
    response
}

pub fn sum(bytes: &[u8], from: u64) -> u64 {
    bytes.iter().fold(from, |sum, &it| sum.wrapping_mul(31).wrapping_add(it as u64))
}

static READS: AtomicU64 = AtomicU64::new(0);
static GAVE_UP: AtomicU64 = AtomicU64::new(0);

/// Three of four reads give up after some time, and are done again. Nobody else may notice that.
fn read_on(body: &mut Incoming) -> std::io::Result<Option<Arc<Vec<u8>>>> {
    loop {
        let result = match READS.fetch_add(1, SeqCst) % 4 {
            0 => return body.read(),
            1 => body.read_within(Duration::ZERO),
            2 => body.read_within(Duration::from_micros(50)),
            _ => body.read_within(Duration::from_millis(2)),
        };
        match result {
            Err(error) if error.kind() == ErrorKind::TimedOut => GAVE_UP.fetch_add(1, SeqCst),
            result => return result,
        };
    }
}

fn read_some(head: Head, body: Incoming, reply: Reply) {
    let mut body = body;
    let most = number(&head, "most", usize::MAX);
    let pause = number(&head, "ms", 0) as u64;
    let (mut size, mut total) = (0, 0);
    loop {
        if size >= most {
            drop(body);
            return reply.answer(with_id(&head, 200, Body::Bytes(b"enough".to_vec())));
        }
        match read_on(&mut body) {
            Ok(Some(bytes)) => {
                size += bytes.len();
                total = sum(&bytes, total);
            }
            Ok(None) => return reply.answer(with_id(&head, 200, Body::Bytes(format!("{size} {total}").into_bytes()))),
            Err(_) => return reply.answer(with_id(&head, 400, Body::Bytes(b"cut".to_vec()))),
        }
        if pause > 0 {
            thread::sleep(Duration::from_millis(pause));
        }
    }
}

impl Counting {
    pub fn new(proxy: SocketAddr, limits: ClientLimits, options: &ClientOptions) -> Counting {
        let (group, grouped) = channel::<(Reply, Response)>();
        thread::spawn(move || while let Ok(first) = grouped.recv() {
            thread::sleep(Duration::from_micros(300));
            let mut all = vec![first];
            all.extend(grouped.try_iter());
            answer_all(all);
        });
        let (readers, bodies) = channel::<(Head, Incoming, Reply)>();
        let bodies = Arc::new(Mutex::new(bodies));
        for _ in 0..64 {
            let bodies = bodies.clone();
            thread::spawn(move || loop {
                let next = bodies.lock().unwrap().recv();
                match next {
                    Ok((head, body, reply)) => read_some(head, body, reply),
                    Err(_) => return,
                }
            });
        }
        // The path is good as long as this process runs. The file has no name in the folder any more, so nothing is left of it, however this ends.
        static FILE: std::sync::OnceLock<File> = std::sync::OnceLock::new();
        let file = FILE.get_or_init(|| {
            // Not after this process: in a box of its own it has the same number as another one in the next.
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap();
            let path = std::env::temp_dir().join(format!("attack-file-{}", now.as_nanos()));
            std::fs::write(&path, pattern("file", 3_000_000)).unwrap();
            let file = File::open(&path).unwrap();
            std::fs::remove_file(&path).unwrap();
            file
        });
        let file = format!("/proc/self/fd/{}", file.as_raw_fd()).into();
        Counting {
            counts: Arc::new(Counts::default()),
            ticker: Ticker::start(),
            client: Client::new(proxy, options),
            limits,
            file,
            group: Mutex::new(group),
            readers: Mutex::new(readers),
        }
    }

    fn pieces(&self, head: &Head) -> Pieces {
        let id = head.query_value("id").unwrap_or("none");
        let bytes = pattern(id, made_up(head));
        let fails_at = number(head, "fail", usize::MAX);
        Pieces::new(&self.counts, &self.ticker, bytes, number(head, "piece", 10_000), number(head, "waits", 0), fails_at)
    }
}

impl Handler for Counting {
    fn admit(&self, head: &Head) -> Admit {
        match head.path.as_str() {
            "/upload" | "/through" | "/drop" => Admit::Stream,
            "/refuse" => Admit::Answer(with_id(head, 401, Body::Bytes(b"no".to_vec()))),
            "/unwanted" => Admit::Refuse { max: number(head, "max", 200_000), response: with_id(head, 401, Body::Bytes(b"no".to_vec())) },
            _ => Admit::Body { max: number(head, "max", 200_000) },
        }
    }

    fn handle(&self, request: Request, reply: Reply) {
        self.counts.handled.fetch_add(1, SeqCst);
        let Request { head, body } = request;
        match (head.path.as_str(), body) {
            ("/hello", _) => reply.answer(with_id(&head, 200, Body::Bytes(b"hello".to_vec()))),
            ("/echo", RequestBody::Bytes(bytes)) => reply.answer(with_id(&head, 200, Body::Bytes(bytes))),
            ("/grouped", _) => {
                let response = with_id(&head, 200, Body::Bytes(b"grouped".to_vec()));
                self.group.lock().unwrap().send((reply, response)).unwrap();
            }
            ("/later", _) => {
                let wait = number(&head, "ms", 3) as u64;
                thread::spawn(move || {
                    thread::sleep(Duration::from_millis(wait));
                    reply.answer(with_id(&head, 200, Body::Bytes(b"later".to_vec())));
                });
            }
            ("/bytes", _) => {
                let bytes = pattern(head.query_value("id").unwrap_or("none"), made_up(&head));
                reply.answer(with_id(&head, 200, Body::Bytes(bytes)));
            }
            ("/file", _) => {
                let (offset, length) = (number(&head, "offset", 0) as u64, number(&head, "n", 1000) as u64);
                match File::open(&self.file) {
                    Ok(file) => reply.answer(with_id(&head, 200, Body::File { file: file.into(), offset, length })),
                    Err(error) => reply.answer(with_id(&head, 500, Body::Bytes(error.to_string().into_bytes()))),
                }
            }
            ("/stream", _) => {
                let mut response = with_id(&head, 200, Body::Stream(Box::new(self.pieces(&head))));
                if let Some(length) = head.query_value("length") {
                    response.headers.add("Content-Length", length);
                }
                reply.answer(response);
            }
            ("/events", _) => {
                let mut source = self.pieces(&head);
                source.close = (1008, "enough".into());
                reply.upgrade(Box::new(source));
            }
            ("/upload", RequestBody::Stream(body)) => self.readers.lock().unwrap().send((head, body, reply)).unwrap(),
            ("/drop", _) => reply.answer(with_id(&head, 200, Body::Bytes(b"dropped".to_vec()))),
            ("/through", RequestBody::Stream(body)) => {
                let headers = head.headers.clone();
                let has_body = headers.bytes("content-length").is_some() || headers.bytes("transfer-encoding").is_some();
                let request = ClientRequest {
                    method: head.method,
                    url: format!("https://up.example/{}", head.query_value("to").unwrap_or("/").trim_start_matches('/')),
                    headers,
                    body: if has_body { Body::Stream(Box::new(body)) } else { Body::Empty },
                };
                let mut limits = self.limits.clone();
                limits.gather = head.query_value("gather").and_then(|it| it.parse().ok());
                let pending = Pending::new(&self.counts);
                self.client.send(request, limits, Box::new(move |result| {
                    pending.called();
                    match result {
                        Ok(response) => reply.answer(response),
                        Err(error) => {
                            let mut response = Response::text(502, &format!("{error:?}"));
                            response.headers.add("X-Id", head.query_value("id").unwrap_or("none"));
                            reply.answer(response)
                        }
                    }
                }));
            }
            // The reply is dropped.
            ("/ignore", _) => {}
            ("/stats", _) => reply.answer(Response::text(200, &self.counts.line())),
            _ => reply.answer(with_id(&head, 404, Body::Empty)),
        }
    }
}
