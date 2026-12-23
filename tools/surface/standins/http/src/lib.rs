//! Stands in for crates/http: its interface over blocking sockets, with a thread for each connection. Enough to run the
//! server in the conformance harness, and nothing that should face a stranger.

mod client;
mod headers;
mod incoming;
mod serve;

pub use client::{Client, ClientError, ClientLimits, ClientOptions, ClientRequest};
pub use headers::Headers;
pub use incoming::{Incoming, Line, Reading};
pub use serve::serve;

use std::os::fd::OwnedFd;
use std::net::{IpAddr, SocketAddr};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Method {
    Get,
    Head,
    Post,
    Put,
    Delete,
    Options,
    Patch,
    Other,
}

pub struct Head {
    pub method: Method,
    pub target: String,
    pub path: String,
    pub query: Vec<(String, String)>,
    pub headers: Headers,
    pub peer: SocketAddr,
    pub client: Option<IpAddr>,
    pub upgrades: bool,
    pub note: OnceLock<String>,
}

impl Head {
    pub fn query_value(&self, name: &str) -> Option<&str> {
        self.query.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str())
    }

    pub fn content_length(&self) -> Option<u64> {
        self.headers.get("content-length")?.parse().ok()
    }
}

/// One address for all that a client has, as in crates/http.
pub fn standin_client(address: IpAddr) -> IpAddr {
    match address.to_canonical() {
        IpAddr::V6(address) => IpAddr::from((u128::from(address) >> 64 << 64).to_be_bytes()),
        address => address,
    }
}

pub struct Request {
    pub head: Head,
    pub body: RequestBody,
}
pub enum RequestBody {
    Bytes(Vec<u8>),
    Stream(Incoming),
}
pub enum Admit {
    Body { max: usize },
    Stream,
    Either { max: usize },
    Answer(Response),
    Refuse { max: usize, response: Response },
}
pub struct Response {
    pub status: u16,
    pub headers: Headers,
    pub body: Body,
}
impl Response {
    pub fn new(status: u16, body: Body) -> Response {
        Response { status, headers: Headers::new(), body }
    }
    pub fn text(status: u16, text: &str) -> Response {
        let mut response = Response::new(status, Body::Bytes(text.as_bytes().to_vec()));
        response.headers.add("Content-Type", "text/plain; charset=utf-8");
        response
    }
}
pub enum Body {
    Empty,
    Bytes(Vec<u8>),
    Shared(Arc<Vec<u8>>),
    File { file: OwnedFd, offset: u64, length: u64 },
    Stream(Box<dyn Source + Send>),
}
impl Body {
    /// All of it, on a thread of its own if it is a stream.
    pub fn gather(self, most: usize, done: Box<dyn FnOnce(Result<Vec<u8>, ClientError>) + Send>) {
        let bytes = match self {
            Body::Empty => Vec::new(),
            Body::Bytes(bytes) => bytes,
            Body::Shared(bytes) => bytes.to_vec(),
            Body::File { .. } => return done(Err(ClientError::Broken)),
            Body::Stream(source) => {
                std::thread::spawn(move || done(read_all(source, most)));
                return;
            }
        };
        done(if bytes.len() > most { Err(ClientError::TooLarge) } else { Ok(bytes) });
    }
}

fn read_all(mut source: Box<dyn Source + Send>, most: usize) -> Result<Vec<u8>, ClientError> {
    let (waker, mut all) = (Waker::standin(), Vec::new());
    source.start(waker.clone());
    loop {
        match source.next(1 << 16) {
            Next::Data(bytes) => all.extend_from_slice(&bytes),
            Next::Wait => drop(waker.standin_wait(100)),
            Next::End => return Ok(all),
            Next::Fail => return Err(ClientError::Broken),
        }
        if all.len() > most {
            return Err(ClientError::TooLarge);
        }
    }
}

pub enum Next {
    Data(Arc<Vec<u8>>),
    Wait,
    End,
    Fail,
}
pub trait Source {
    fn start(&mut self, waker: Waker);
    fn next(&mut self, room: usize) -> Next;
    fn held(&self) -> usize {
        0
    }
    fn too_slow(&mut self) -> bool {
        false
    }
    fn close(&mut self) -> (u16, String) {
        (1000, String::new())
    }
}
pub trait Handler: Send + Sync {
    fn admit(&self, head: &Head) -> Admit;
    fn handle(&self, request: Request, reply: Reply);
    fn too_large(&self, _head: &Head) -> Response {
        Response::text(413, "413 Payload Too Large")
    }
}

#[derive(Clone)]
pub struct Waker(Arc<(Mutex<bool>, Condvar)>);
impl Waker {
    /// A waker that a test or a connection's thread waits on.
    pub fn standin() -> Waker {
        Waker(Arc::new((Mutex::new(false), Condvar::new())))
    }
    pub fn wake(&self) {
        *self.0.0.lock().unwrap() = true;
        self.0.1.notify_all();
    }
    pub fn standin_wait(&self, ms: u64) -> bool {
        let woken = self.0.0.lock().unwrap();
        // The notification for the wake-up before this one may come only now, and says nothing.
        let mut woken = self.0.1.wait_timeout_while(woken, std::time::Duration::from_millis(ms), |woken| !*woken).unwrap().0;
        std::mem::replace(&mut *woken, false)
    }
}
pub fn wake_all(wakers: &[Waker]) {
    for waker in wakers {
        waker.wake();
    }
}

pub enum Answered {
    Response(Response),
    Upgrade(Box<dyn Source + Send>),
}
pub struct Reply(Sender<Answered>);
impl Reply {
    pub fn standin() -> (Reply, Receiver<Answered>) {
        let (sender, receiver) = channel();
        (Reply(sender), receiver)
    }
    pub fn answer(self, response: Response) {
        let _ = self.0.send(Answered::Response(response));
    }
    pub fn upgrade(self, source: Box<dyn Source + Send>) {
        let _ = self.0.send(Answered::Upgrade(source));
    }
}

#[derive(Clone)]
pub struct Stop(Arc<Mutex<bool>>);
impl Stop {
    pub fn new() -> Stop {
        Stop(Arc::new(Mutex::new(false)))
    }
    pub fn stop(&self) {
        *self.0.lock().unwrap() = true;
    }
}
#[derive(Clone)]
pub struct HeadLimits {
    pub bytes: usize,
    pub fields: usize,
}

/// How many descriptors this process may have. The real one asks Linux, and this one has as many as anybody could want.
pub fn most_descriptors() -> Option<u64> {
    Some(1 << 20)
}

#[derive(Clone)]
pub struct ServerOptions {
    pub loops: usize,
    pub head: HeadLimits,
    pub connections: usize,
    pub client_header: Option<String>,
    pub client_connections: usize,
    pub client_memory: usize,
    pub head_ms: u64,
    pub idle_ms: u64,
    pub pause_ms: u64,
    pub bytes_per_second: u64,
    pub ping_ms: u64,
    pub pong_ms: u64,
    pub memory: usize,
    pub send_buffer: u32,
    pub receive_buffer: u32,
    pub stop: Option<Stop>,
    pub grace_ms: u64,
}
impl ServerOptions {
    pub fn new() -> ServerOptions {
        ServerOptions {
            loops: 1,
            head: HeadLimits { bytes: 20 * 1024, fields: 1000 },
            connections: 50_000,
            client_header: None,
            client_connections: 1_000,
            client_memory: 64 << 20,
            head_ms: 60_000,
            idle_ms: 300_000,
            pause_ms: 300_000,
            bytes_per_second: 16 * 1024,
            ping_ms: 30_000,
            pong_ms: 90_000,
            memory: 512 << 20,
            send_buffer: 128 * 1024,
            receive_buffer: 128 * 1024,
            stop: None,
            grace_ms: 10_000,
        }
    }
}
