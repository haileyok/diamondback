//! A handler that uses all of crates/http, for the tests and the benchmarks.

use std::fs::File;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use http::*;

/// A log that grows, and the consumers that wait at its end, as the store's log of events will be.
pub struct Log {
    pub events: Mutex<Vec<Arc<Vec<u8>>>>,
    waiting: Mutex<Vec<Waker>>,
}

impl Log {
    pub fn append(&self, events: impl IntoIterator<Item = Vec<u8>>) {
        self.events.lock().unwrap().extend(events.into_iter().map(Arc::new));
        let waiting = std::mem::take(&mut *self.waiting.lock().unwrap());
        wake_all(&waiting);
    }
}

pub struct Consumer {
    log: Arc<Log>,
    at: usize,
    waker: Option<Waker>,
    /// Ends after this many.
    most: usize,
    is_too_slow: bool,
    gone: Arc<AtomicUsize>,
}

impl Source for Consumer {
    fn start(&mut self, waker: Waker) {
        self.waker = Some(waker);
    }

    fn next(&mut self, _room: usize) -> Next {
        if self.is_too_slow {
            return if std::mem::replace(&mut self.at, usize::MAX) == usize::MAX { Next::End } else { Next::Data(Arc::new(b"too slow".to_vec())) };
        }
        if self.at >= self.most {
            return Next::End;
        }
        let events = self.log.events.lock().unwrap();
        if let Some(event) = events.get(self.at) {
            self.at += 1;
            return Next::Data(event.clone());
        }
        self.log.waiting.lock().unwrap().push(self.waker.clone().unwrap());
        Next::Wait
    }

    fn too_slow(&mut self) -> bool {
        self.is_too_slow = true;
        true
    }

    fn close(&mut self) -> (u16, String) {
        (1008, "ConsumerTooSlow".into())
    }
}

impl Drop for Consumer {
    fn drop(&mut self) {
        self.gone.fetch_add(1, Ordering::SeqCst);
    }
}

/// `left` bytes, in pieces of 10000.
pub struct Counted {
    pub left: usize,
    pub fails_at: usize,
    /// How many bytes were taken from it.
    pub taken: Arc<AtomicU64>,
}

impl Source for Counted {
    fn start(&mut self, _waker: Waker) {}

    fn next(&mut self, _room: usize) -> Next {
        if self.left == 0 {
            return Next::End;
        }
        if self.left <= self.fails_at {
            return Next::Fail;
        }
        let size = self.left.min(10_000);
        self.left -= size;
        self.taken.fetch_add(size as u64, Ordering::Relaxed);
        Next::Data(Arc::new(vec![b's'; size]))
    }
}

/// Single bytes with a wait of 100 ms before each, and then `last` bytes at once.
struct Hesitant {
    waits: usize,
    each: Duration,
    last: usize,
    may_go_on: Arc<AtomicUsize>,
    waker: Option<Waker>,
}

impl Source for Hesitant {
    fn start(&mut self, waker: Waker) {
        self.waker = Some(waker);
    }

    fn next(&mut self, _room: usize) -> Next {
        if self.waits == 0 {
            let last = std::mem::take(&mut self.last);
            return if last == 0 { Next::End } else { Next::Data(Arc::new(vec![0; last])) };
        }
        if self.may_go_on.swap(0, Ordering::SeqCst) == 1 {
            self.waits -= 1;
            return Next::Data(Arc::new(b"h".to_vec()));
        }
        let (each, may_go_on, waker) = (self.each, self.may_go_on.clone(), self.waker.clone().unwrap());
        thread::spawn(move || {
            thread::sleep(each);
            may_go_on.store(1, Ordering::SeqCst);
            wake_all(&[waker]);
        });
        Next::Wait
    }
}

/// Something with a text, which it tells at once.
struct Text(Option<String>);

impl Source for Text {
    fn start(&mut self, _waker: Waker) {}

    fn next(&mut self, _room: usize) -> Next {
        match self.0.take() {
            Some(text) => Next::Data(Arc::new(text.into_bytes())),
            None => Next::End,
        }
    }
}

pub type Held = (String, Box<dyn FnOnce() + Send>);

pub struct Demo {
    pub client: Client,
    /// Answers that wait until a test calls them, with the name that the request gave itself.
    pub held: Arc<Mutex<Vec<Held>>>,
    /// How many requests have kept the loop from everybody else.
    pub blocked: AtomicUsize,
    /// How many have come whose body is kept.
    pub kept: AtomicUsize,
    /// And how many of these have their answer.
    pub given_back: Arc<AtomicUsize>,
    /// `/keep` waits no longer.
    pub lets_go: Arc<AtomicBool>,
    pub log: Arc<Log>,
    /// Takes answers and gives them together after a while, as the thread that syncs the disk will.
    sync: Mutex<Sender<(Reply, Response)>>,
    pub file: std::path::PathBuf,
    pub handled: AtomicU64,
    pub streamed: Arc<AtomicU64>,
    pub taken: Arc<AtomicU64>,
    pub consumers_gone: Arc<AtomicUsize>,
    pub failed_reads: Arc<AtomicU64>,
    /// Requests whose body nobody reads yet, and the names of those that broke off.
    pub unread: Mutex<Vec<(Reply, Incoming)>>,
    pub broken: Arc<Mutex<Vec<String>>>,
}

impl Demo {
    pub fn new(proxy: SocketAddr, file: std::path::PathBuf) -> Demo {
        let (sender, receiver) = channel::<(Reply, Response)>();
        thread::spawn(move || {
            while let Ok(first) = receiver.recv() {
                thread::sleep(Duration::from_millis(1));
                let mut group = vec![first];
                group.extend(receiver.try_iter());
                answer_all(group);
            }
        });
        Demo {
            client: Client::new(proxy, &ClientOptions::new()),
            held: Arc::new(Mutex::new(Vec::new())),
            blocked: AtomicUsize::new(0),
            kept: AtomicUsize::new(0),
            given_back: Arc::new(AtomicUsize::new(0)),
            lets_go: Default::default(),
            log: Arc::new(Log { events: Mutex::new(Vec::new()), waiting: Mutex::new(Vec::new()) }),
            sync: Mutex::new(sender),
            file,
            handled: AtomicU64::new(0),
            streamed: Arc::new(AtomicU64::new(0)),
            taken: Arc::new(AtomicU64::new(0)),
            consumers_gone: Arc::new(AtomicUsize::new(0)),
            failed_reads: Arc::new(AtomicU64::new(0)),
            unread: Mutex::new(Vec::new()),
            broken: Arc::new(Mutex::new(Vec::new())),
        }
    }
}

fn number(head: &Head, name: &str, default: usize) -> usize {
    head.query_value(name).and_then(|it| it.parse().ok()).unwrap_or(default)
}

fn typed(status: u16, body: Body) -> Response {
    let mut response = Response::new(status, body);
    response.headers.add("Content-Type", "application/json");
    response
}

impl Handler for Demo {
    fn admit(&self, head: &Head) -> Admit {
        if let Some(word) = head.query_value("word") {
            head.note.set(word.repeat(number(head, "times", 1))).unwrap();
        }
        match head.path.as_str() {
            "/upload" | "/through" | "/drop" | "/hold-body" | "/hold-upload" | "/noted-stream" | "/not-yet" => Admit::Stream,
            "/either" => Admit::Either { max: number(head, "max", 100_000) },
            "/refuse" => Admit::Answer(Response::text(401, "no")),
            _ => Admit::Body { max: number(head, "max", 100_000) },
        }
    }

    fn too_large(&self, head: &Head) -> Response {
        Response::text(413, &format!("{:?}", head.note.get()))
    }

    fn handle(&self, request: Request, reply: Reply) {
        self.handled.fetch_add(1, Ordering::Relaxed);
        let Request { head, body } = request;
        match (head.path.as_str(), body) {
            // Which loop has the connection
            ("/where", _) => reply.answer(typed(200, Body::Bytes(format!("{:?}", thread::current().id()).into_bytes()))),
            // And which thread that is, for who looks in /proc
            ("/task", _) => {
                let task = std::fs::read_link("/proc/thread-self").unwrap();
                reply.answer(typed(200, Body::Bytes(task.to_str().unwrap().as_bytes().to_vec())))
            }
            ("/hello", _) => reply.answer(typed(200, Body::Bytes(b"{\"version\":\"0.4.0\"}".to_vec()))),
            ("/echo", RequestBody::Bytes(bytes)) => {
                let mut response = Response::new(200, Body::Bytes(bytes));
                for index in 0..head.headers.len() {
                    let (name, value) = head.headers.at(index);
                    let name = format!("Echo-{}", String::from_utf8_lossy(name));
                    response.headers.add_bytes(name.as_bytes(), value);
                }
                let method = match head.method {
                    Method::Get => "GET",
                    Method::Post => "POST",
                    _ => "another",
                };
                response.headers.add("Echo-Method", method);
                response.headers.add("Echo-Target", &head.target);
                response.headers.add("Echo-Path", &head.path);
                response.headers.add("Echo-Query", &format!("{:?}", head.query));
                reply.answer(response);
            }
            ("/synced", _) => {
                self.sync.lock().unwrap().send((reply, typed(200, Body::Bytes(b"{}".to_vec())))).unwrap();
            }
            ("/later", _) => {
                let wait = number(&head, "ms", 10) as u64;
                thread::spawn(move || {
                    thread::sleep(Duration::from_millis(wait));
                    reply.answer(Response::text(200, "later"));
                });
            }
            // Keeps the loop from everybody else.
            ("/block", _) => {
                self.blocked.fetch_add(1, Ordering::SeqCst);
                thread::sleep(Duration::from_millis(number(&head, "ms", 10) as u64));
                reply.answer(Response::text(200, "blocked"));
            }
            // Keeps the body until it answers: after so long, or once the test says so.
            ("/keep", RequestBody::Bytes(bytes)) => {
                self.kept.fetch_add(1, Ordering::SeqCst);
                let given_back = self.given_back.clone();
                let (wait, lets_go) = (number(&head, "ms", 10) as u64, self.lets_go.clone());
                thread::spawn(move || {
                    let start = Instant::now();
                    while start.elapsed() < Duration::from_millis(wait) && !lets_go.load(Ordering::SeqCst) {
                        thread::sleep(Duration::from_millis(wait.min(10)));
                    }
                    reply.answer(Response::text(200, &bytes.len().to_string()));
                    given_back.fetch_add(1, Ordering::SeqCst);
                });
            }
            ("/bytes", _) => reply.answer(typed(200, Body::Bytes(vec![b'b'; number(&head, "n", 0)]))),
            ("/shared", _) => reply.answer(typed(200, Body::Shared(Arc::new(vec![b'h'; number(&head, "n", 0)])))),
            ("/file", _) => {
                let file = File::open(&self.file).unwrap();
                let size = file.metadata().unwrap().len();
                let offset = number(&head, "offset", 0) as u64;
                let length = number(&head, "n", (size - offset) as usize) as u64;
                reply.answer(Response::new(200, Body::File { file: file.into(), offset, length }));
            }
            ("/stream", _) => {
                let left = number(&head, "n", 0);
                let source = Counted { left, fails_at: number(&head, "fail", 0), taken: self.taken.clone() };
                let mut response = Response::new(200, Body::Stream(Box::new(source)));
                if let Some(length) = head.query_value("length") {
                    response.headers.add("Content-Length", length);
                }
                reply.answer(response);
            }
            ("/hesitant", _) => {
                let each = Duration::from_millis(number(&head, "ms", 100) as u64);
                let source = Hesitant { waits: number(&head, "waits", 0), each, last: number(&head, "last", 0), may_go_on: Arc::new(AtomicUsize::new(0)), waker: None };
                reply.answer(Response::new(200, Body::Stream(Box::new(source))));
            }
            ("/either", RequestBody::Bytes(bytes)) => {
                let sum = bytes.iter().fold(0u64, |sum, &it| sum.wrapping_mul(31).wrapping_add(it as u64));
                reply.answer(Response::text(200, &format!("at once: {} {sum}", bytes.len())));
            }
            // Nobody reads the body before a test says so, and meanwhile it is told if that breaks off.
            ("/not-yet", RequestBody::Stream(body)) => {
                let (broken, name) = (self.broken.clone(), head.query_value("name").unwrap_or("").to_string());
                body.line().when_broken(Box::new(move || broken.lock().unwrap().push(name)));
                self.unread.lock().unwrap().push((reply, body));
            }
            ("/upload" | "/either", RequestBody::Stream(mut body)) => {
                let (streamed, failed) = (self.streamed.clone(), self.failed_reads.clone());
                let pause = number(&head, "ms", 0) as u64;
                let late = number(&head, "late", 0) as u64;
                let within = head.query_value("within").map(|it| Duration::from_millis(it.parse().unwrap()));
                thread::spawn(move || {
                    thread::sleep(Duration::from_millis(late));
                    let (mut size, mut sum, mut gave_up) = (0, 0u64, 0);
                    loop {
                        let next = match within {
                            Some(within) => body.read_within(within),
                            None => body.read(),
                        };
                        match next {
                            Ok(Some(bytes)) => {
                                size += bytes.len();
                                streamed.fetch_add(bytes.len() as u64, Ordering::Relaxed);
                                sum = bytes.iter().fold(sum, |sum, &it| sum.wrapping_mul(31).wrapping_add(it as u64));
                                if pause > 0 {
                                    thread::sleep(Duration::from_millis(pause));
                                }
                            }
                            Ok(None) if within.is_some() => return reply.answer(Response::text(200, &format!("{size} {sum}, gave up {gave_up}"))),
                            Ok(None) => return reply.answer(Response::text(200, &format!("{size} {sum}"))),
                            Err(error) if error.kind() == std::io::ErrorKind::TimedOut => gave_up += 1,
                            Err(_) => {
                                failed.fetch_add(1, Ordering::SeqCst);
                                return reply.answer(Response::text(400, "cut short"));
                            }
                        }
                    }
                });
            }
            // An answer with the request's name in it, in each way in which there are answers, but not before a test says so.
            ("/hold", _) => {
                let text = head.query_value("as").unwrap().to_string();
                let (name, how) = (text.clone(), head.query_value("how").unwrap().to_string());
                let hold = |answer: Box<dyn FnOnce() + Send>| self.held.lock().unwrap().push((name.clone(), answer));
                let bytes = Response::text(200, &text);
                match how.as_str() {
                    "bytes" => hold(Box::new(move || reply.answer(bytes))),
                    "group" => hold(Box::new(move || answer_all(vec![(reply, bytes)]))),
                    "stream" => hold(Box::new(move || reply.answer(Response::new(200, Body::Stream(Box::new(Text(Some(text)))))))),
                    "socket" => hold(Box::new(move || reply.upgrade(Box::new(Text(Some(text)))))),
                    // The handler gives up on requests with an `a`.
                    "dropped" if text.contains('a') => hold(Box::new(move || drop(reply))),
                    "dropped" => hold(Box::new(move || reply.answer(bytes))),
                    "upstream" => {
                        let request = ClientRequest {
                            method: Method::Get,
                            url: format!("https://up.example/{text}"),
                            headers: Headers::new(),
                            body: Body::Empty,
                        };
                        let held = self.held.clone();
                        self.client.send(request, ClientLimits::new(), Box::new(move |result| {
                            held.lock().unwrap().push((name, Box::new(move || reply.answer(result.ok().unwrap()))));
                        }));
                    }
                    other => panic!("{other}"),
                }
            }
            // A worker reads the body, and has an answer once it has ended or was cut short.
            ("/hold-upload", RequestBody::Stream(mut body)) => {
                let name = head.query_value("as").unwrap().to_string();
                let held = self.held.clone();
                thread::spawn(move || {
                    let mut text = format!("{name} sent ");
                    while let Ok(Some(bytes)) = body.read() {
                        text.push_str(std::str::from_utf8(&bytes).unwrap());
                    }
                    held.lock().unwrap().push((name, Box::new(move || reply.answer(Response::text(200, &text)))));
                });
            }
            ("/drop", _) => reply.answer(Response::text(200, "dropped")),
            // Nobody reads the body. The test says when it is dropped, and when the answer comes.
            ("/hold-body", body) => self.held.lock().unwrap().extend([
                (String::from("drop"), Box::new(move || drop(body)) as Box<dyn FnOnce() + Send>),
                (String::from("answer"), Box::new(move || reply.answer(Response::text(200, "dropped")))),
            ]),
            // Passes the request on, body and all, and its answer back.
            ("/through", RequestBody::Stream(body)) => {
                let mut headers = head.headers.clone();
                headers.add("Via", "demo");
                let has_body = headers.bytes("content-length").is_some() || headers.bytes("transfer-encoding").is_some();
                let request = ClientRequest {
                    method: head.method,
                    url: format!("https://up.example{}", head.query_value("to").unwrap_or("/")),
                    headers,
                    body: if has_body { Body::Stream(Box::new(body)) } else { Body::Empty },
                };
                let mut limits = ClientLimits::new();
                limits.head_ms = number(&head, "head_ms", 3_000) as u64;
                limits.pause_ms = number(&head, "pause_ms", 3_000) as u64;
                if let Some(most) = head.query_value("gather") {
                    limits.gather = most.parse().ok();
                }
                let late = number(&head, "late", 0) as u64;
                self.client.send(request, limits, Box::new(move |result| match result {
                    // Something else has to be done first.
                    Ok(response) if late > 0 => drop(thread::spawn(move || {
                        thread::sleep(Duration::from_millis(late));
                        reply.answer(response);
                    })),
                    Ok(response) => reply.answer(response),
                    Err(error) => reply.answer(Response::text(502, &format!("{error:?}"))),
                }));
            }
            // Has the response first and its body later, from upstream or from here.
            ("/gather", _) => {
                let most = number(&head, "most", 1_000_000);
                let done = Box::new(move |result: Result<Vec<u8>, ClientError>| match result {
                    Ok(bytes) => reply.answer(Response::new(200, Body::Bytes(bytes))),
                    Err(error) => reply.answer(Response::text(502, &format!("{error:?}"))),
                });
                let Some(to) = head.query_value("to") else {
                    let n = number(&head, "n", 0);
                    return match head.query_value("of").unwrap() {
                        "nothing" => Body::Empty,
                        "bytes" => Body::Bytes(vec![b'b'; n]),
                        "shared" => Body::Shared(Arc::new(vec![b'h'; n])),
                        "file" => Body::File { file: File::open(&self.file).unwrap().into(), offset: 10, length: n as u64 },
                        _ => Body::Stream(Box::new(Counted { left: n, fails_at: number(&head, "fail", 0), taken: self.taken.clone() })),
                    }.gather(most, done);
                };
                let request =
                    ClientRequest { method: Method::Get, url: format!("https://up.example{to}"), headers: Headers::new(), body: Body::Empty };
                let limits = ClientLimits { head_ms: 3_000, pause_ms: 1_000, whole_ms: None, gather: None };
                self.client.send(request, limits, Box::new(move |result| result.ok().unwrap().body.gather(most, done)));
            }
            ("/events", _) => reply.upgrade(Box::new(Consumer {
                log: self.log.clone(),
                at: number(&head, "cursor", 0),
                waker: None,
                most: number(&head, "most", usize::MAX),
                is_too_slow: false,
                gone: self.consumers_gone.clone(),
            })),
            ("/who", _) => reply.answer(Response::text(200, &format!("{:?}", head.client))),
            ("/ignore", _) => {}
            // What `admit` left with it
            ("/noted" | "/noted-stream", _) => reply.answer(Response::text(200, &format!("{:?}", head.note.get().map(|it| (it.len(), &it[..it.len().min(9)]))))),
            _ => reply.answer(Response::text(404, "nothing here")),
        }
    }
}
