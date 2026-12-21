//! What the attacks share: a server of its own, and small tools for sockets.
#![allow(dead_code)]

use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::os::fd::{AsRawFd, FromRawFd};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use http::*;

#[path = "alone.rs"]
pub mod alone;
#[path = "handler.rs"]
pub mod handler;
pub use handler::*;

unsafe extern "C" {
    fn setrlimit(what: i32, limit: *const [u64; 2]) -> i32;
    fn getrlimit(what: i32, limit: *mut [u64; 2]) -> i32;
    fn setsockopt(socket: i32, level: i32, name: i32, value: *const i32, size: u32) -> i32;
}

mod c {
    unsafe extern "C" {
        pub fn socket(family: i32, kind: i32, protocol: i32) -> i32;
        pub fn connect(socket: i32, address: *const [u8; 16], size: u32) -> i32;
    }
}

/// Sets how many descriptors this process may have.
pub fn limit_descriptors(most: u64) {
    alone::go_alone();
    let mut limit = [0; 2];
    unsafe {
        assert_eq!(getrlimit(7, &mut limit), 0);
        limit[0] = most;
        assert_eq!(setrlimit(7, &limit), 0);
    }
}

/// Closing it then sends a reset.
pub fn reset_on_close(stream: &TcpStream) {
    let value = [1, 0];
    assert_eq!(unsafe { setsockopt(stream.as_raw_fd(), 1, 13, value.as_ptr(), 8) }, 0);
}

pub fn receive_little(stream: &TcpStream, bytes: i32) {
    unsafe { setsockopt(stream.as_raw_fd(), 1, 8, &bytes, 4) };
}

/// A connection whose kernel keeps about twice `bytes` for it from the start.
///
/// `receive_little` comes after the kernel has offered more, so that it then drops what it had asked for. A client that also sends a large body in small pieces, behind the request that is
/// being answered, then often stops its own answer (crates/http/DESIGN.md, "While an answer goes out nothing is read"). With as much room as Linux gives it, it does so too, but rarely:
/// 8 of 640 with pieces of 878 bytes. Linux counts what it throws away then as `BeyondWindow` in /proc/net/netstat.
pub fn connect_with_little(address: SocketAddr, bytes: i32) -> TcpStream {
    let SocketAddr::V4(to) = address else { panic!("{address} isn't IPv4") };
    let mut encoded = [0; 16];
    encoded[0] = 2;
    encoded[2..4].copy_from_slice(&to.port().to_be_bytes());
    encoded[4..8].copy_from_slice(&to.ip().octets());
    unsafe {
        let number = c::socket(2, 1 | 0x8_0000, 0);
        assert!(number >= 0, "{}", std::io::Error::last_os_error());
        let stream = TcpStream::from_raw_fd(number);
        receive_little(&stream, bytes);
        assert_eq!(c::connect(number, &encoded, 16), 0, "{}", std::io::Error::last_os_error());
        stream
    }
}

/// TCP_NOTSENT_LOWAT for the connections of a server: how much may wait in the kernel that isn't on its way yet.
pub fn send_little(server: &Server, bytes: i32) {
    assert_eq!(unsafe { setsockopt(server.listener, 6, 25, &bytes, 4) }, 0);
}

pub fn resident() -> usize {
    let text = std::fs::read_to_string("/proc/self/statm").unwrap();
    text.split(' ').nth(1).unwrap().parse::<usize>().unwrap() * 4096
}

pub fn descriptors() -> usize {
    std::fs::read_dir("/proc/self/fd").unwrap().count() - 1
}

// ---- A server of its own

pub struct Server {
    pub address: SocketAddr,
    pub listener: i32,
    pub handler: Arc<Counting>,
    pub stop: Stop,
    pub thread: Option<thread::JoinHandle<std::io::Result<()>>>,
}

pub fn nowhere() -> SocketAddr {
    "127.0.0.1:1".parse().unwrap()
}

pub fn server_with(proxy: SocketAddr, limits: ClientLimits, change: impl FnOnce(&mut ServerOptions)) -> Server {
    alone::go_alone();
    let mut client = ClientOptions::new();
    client.idle_ms = 2_000;
    let handler = Arc::new(Counting::new(proxy, limits, &client));
    let stop = Stop::new();
    let mut options = ServerOptions::new();
    options.stop = Some(stop.clone());
    // All that these programs do comes from one address.
    options.client_connections = usize::MAX;
    options.client_memory = options.memory;
    change(&mut options);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let number = listener.as_raw_fd();
    let there = handler.clone();
    let thread = Some(thread::spawn(move || serve(listener, there, &options)));
    Server { address, listener: number, handler, stop, thread }
}

pub fn server(change: impl FnOnce(&mut ServerOptions)) -> Server {
    server_with(nowhere(), ClientLimits::new(), change)
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.stop();
        if let Some(thread) = self.thread.take() {
            let result = thread.join();
            if !thread::panicking() {
                result.unwrap().unwrap();
            }
        }
    }
}

impl Server {
    pub fn connect(&self) -> TcpStream {
        connect(self.address)
    }

    /// Sends it all on a new connection, and gives what comes until the end or until `quiet` passes.
    pub fn ask(&self, bytes: &[u8], quiet: Duration) -> (String, End) {
        let mut stream = self.connect();
        let _ = stream.write_all(bytes);
        read_for(&mut stream, quiet)
    }
}

pub fn connect(address: SocketAddr) -> TcpStream {
    let stream = TcpStream::connect(address).unwrap();
    stream.set_nodelay(true).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    stream
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum End {
    Closed,
    Reset,
    Quiet,
}

/// What comes until the other side ends it, or says nothing for so long.
pub fn read_for(stream: &mut TcpStream, quiet: Duration) -> (String, End) {
    stream.set_read_timeout(Some(quiet)).unwrap();
    let mut out = Vec::new();
    let mut buffer = vec![0; 1 << 16];
    let end = loop {
        match stream.read(&mut buffer) {
            Ok(0) => break End::Closed,
            Ok(size) => out.extend_from_slice(&buffer[..size]),
            Err(error) if error.kind() == ErrorKind::WouldBlock => break End::Quiet,
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(_) => break End::Reset,
        }
    };
    (String::from_utf8_lossy(&out).into_owned(), end)
}

pub fn eventually(what: &str, seconds: u64, check: impl Fn() -> bool) -> bool {
    let start = Instant::now();
    while !check() {
        if start.elapsed() > Duration::from_secs(seconds) {
            println!("never: {what}");
            return false;
        }
        thread::sleep(Duration::from_millis(5));
    }
    true
}

/// An upstream that reads one head on each connection, and then does as it is told.
pub fn upstream(act: impl Fn(&mut TcpStream, &str, usize) + Send + Sync + 'static) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let act = Arc::new(act);
    thread::spawn(move || for (index, stream) in listener.incoming().enumerate() {
        let act = act.clone();
        thread::spawn(move || {
            let mut stream = stream.unwrap();
            stream.set_nodelay(true).unwrap();
            while let Some(head) = read_head(&mut stream) {
                act(&mut stream, &head, index);
            }
        });
    });
    address
}

pub fn read_head(stream: &mut TcpStream) -> Option<String> {
    let mut head = Vec::new();
    let mut byte = [0];
    while !head.ends_with(b"\r\n\r\n") {
        if stream.read(&mut byte).unwrap_or(0) == 0 {
            return None;
        }
        head.push(byte[0]);
    }
    Some(String::from_utf8_lossy(&head).into_owned())
}

pub fn frame(first: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = vec![first];
    match payload.len() {
        0..126 => out.push(0x80 | payload.len() as u8),
        126..0x1_0000 => {
            out.push(0x80 | 126);
            out.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        }
        _ => {
            out.push(0x80 | 127);
            out.extend_from_slice(&(payload.len() as u64).to_be_bytes());
        }
    }
    let mask = [1, 2, 3, 4];
    out.extend_from_slice(&mask);
    out.extend(payload.iter().enumerate().map(|(at, it)| it ^ mask[at % 4]));
    out
}

pub const UPGRADE: &str = "Connection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n";
