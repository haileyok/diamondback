//! What happens when descriptors run out. Each test takes them all from its process, so each needs one of its own:
//!
//!     rt --test --crate-name starved --extern http tools/net/attack/starved.rs -o $S/out/starved
//!     for name in $($S/out/starved --list | sed -n "s/: test//p"); do on $S/out/starved --exact $name; done

mod kit;

use std::fs::File;
use std::io::Write;
use std::net::{SocketAddr, TcpStream};
use std::sync::mpsc::channel;
use std::thread;
use std::time::Duration;

use http::*;
use kit::*;

/// Takes all descriptors but for so many.
fn take_all_but(left: usize) -> Vec<File> {
    limit_descriptors(256);
    let mut taken = Vec::new();
    while let Ok(file) = File::open("/dev/null") {
        taken.push(file);
    }
    taken.truncate(taken.len() - left);
    taken
}

const HELLO: &[u8] = b"GET /hello HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n";

/// The one client comes while others have all descriptors, and stays. No connection is open, so nothing has a time limit,
/// and the loop waits without one, although its listener is paused.
#[test]
fn deaf_after_one_failure() {
    recovers(false);
}

/// The control: with one connection open, the loop wakes each second and listens again.
#[test]
fn hears_again_beside_another_connection() {
    recovers(true);
}

fn recovers(beside_another: bool) {
    let server = server(|_| {});
    let _other = if beside_another { Some(connect(server.address)) } else { None };
    thread::sleep(Duration::from_millis(100));
    let taken = take_all_but(1);
    // This socket is the last one, so `accept` fails.
    let mut stream = connect(server.address);
    stream.write_all(HELLO).unwrap();
    thread::sleep(Duration::from_millis(300));
    drop(taken);
    let (answer, end) = read_for(&mut stream, Duration::from_secs(8));
    println!("8 s after there were descriptors again: {end:?} {:?}", answer.lines().next());
    let (other, end) = server.ask(HELLO, Duration::from_secs(4));
    println!("and another client: {end:?} {:?}", other.lines().next());
    assert!(answer.starts_with("HTTP/1.1 200 ") && other.starts_with("HTTP/1.1 200 "));
}

/// With two loops, the one that had no descriptor never listens again, although the other goes on.
#[test]
fn other_loop_stays_deaf() {
    two_loops(true);
}

/// The control
#[test]
fn both_loops_take_their_share() {
    two_loops(false);
}

fn two_loops(starved: bool) {
    let server = server(|options| {
        options.loops = 2;
        options.connections = 4;
    });
    thread::sleep(Duration::from_millis(200));
    let taken = if starved { take_all_but(1) } else { Vec::new() };
    // Each is refused by the loop that it wakes, and both pause.
    let mut first = connect(server.address);
    thread::sleep(Duration::from_millis(1_300));
    drop(taken);
    first.write_all(HELLO).unwrap();
    let _ = read_for(&mut first, Duration::from_secs(3));
    // There is room for 8.
    let mut kept: Vec<TcpStream> = (0..8).map(|_| connect(server.address)).collect();
    let mut answered = 0;
    for stream in &mut kept {
        stream.write_all(b"GET /hello HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
    }
    for stream in &mut kept {
        answered += read_for(stream, Duration::from_millis(1_500)).0.starts_with("HTTP/1.1 200 ") as usize;
    }
    assert_eq!(answered, 8, "of 8 clients, with room for 4 on each of 2 loops");
}

/// One of two loops gets no epoll. A server that said nothing of it would go on with one.
#[test]
fn a_loop_that_cannot_start() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let handler = std::sync::Arc::new(Counting::new(nowhere(), ClientLimits::new(), &ClientOptions::new()));
    // One for each loop's mailbox, and one of the two for epoll
    let _taken = take_all_but(3);
    let mut options = ServerOptions::new();
    options.loops = 2;
    let running = thread::spawn(move || serve(listener, handler, &options));
    assert!(eventually("the end of `serve`", 5, || running.is_finished()));
    println!("{:?}", running.join().unwrap());
}

/// A client that is used where no loop runs starts one. If that fails, nobody ever calls `done`.
#[test]
fn own_loop_that_cannot_start() {
    let client = Client::new(nowhere(), &ClientOptions::new());
    // Enough for the mailbox, and none for epoll
    let taken = take_all_but(1);
    let request = || ClientRequest { method: Method::Get, url: "https://a/".into(), headers: Headers::new(), body: Body::Empty };
    let (sender, results) = channel();
    let there = sender.clone();
    client.send(request(), ClientLimits::new(), Box::new(move |result| there.send(result.err()).unwrap()));
    let first = results.recv_timeout(Duration::from_secs(3));
    drop(taken);
    client.send(request(), ClientLimits::new(), Box::new(move |result| sender.send(result.err()).unwrap()));
    let second = results.recv_timeout(Duration::from_secs(3));
    println!("without descriptors: {first:?}, and with them again: {second:?}");
    assert!(first.is_ok() && second.is_ok());
}

/// More clients than descriptors, over and over. Everyone is served once there is room, and the loop doesn't spin.
#[test]
fn connections_beyond_the_limit() {
    let server = server(|options| options.idle_ms = 1_000);
    limit_descriptors(100);
    let address: SocketAddr = server.address;
    // The clients are another process's, as they would need descriptors too.
    let script = format!("
import socket,time,resource
resource.setrlimit(resource.RLIMIT_NOFILE,(5000,5000))
def one():
    s=socket.create_connection(('127.0.0.1',{}));s.settimeout(30);return s
all=[one() for _ in range(300)]
for s in all: s.sendall(b'GET /hello HTTP/1.1\\r\\nHost: a\\r\\nConnection: close\\r\\n\\r\\n')
t=time.time();ok=0
for s in all:
    try: ok+=s.recv(12)==b'HTTP/1.1 200'
    except Exception as e: pass
print(ok, round(time.time()-t,1))
idle=[one() for _ in range(300)]
c=open('/proc/{}/stat').read().split();time.sleep(3);d=open('/proc/{}/stat').read().split()
print(int(d[13])+int(d[14])-int(c[13])-int(c[14]))
", address.port(), std::process::id(), std::process::id());
    let mut child = std::process::Command::new("python3").arg("-c").arg(script).stdout(std::process::Stdio::piped()).spawn().unwrap();
    let mut out = String::new();
    std::io::Read::read_to_string(&mut child.stdout.take().unwrap(), &mut out).unwrap();
    child.wait().unwrap();
    let mut lines = out.lines();
    let served = lines.next().unwrap();
    let ticks: u64 = lines.next().unwrap().parse().unwrap();
    println!("300 clients at once with 100 descriptors: {served} (served, seconds); {ticks} ticks of 10 ms in 3 s while 300 idle ones waited");
    assert!(served.starts_with("300 ") && ticks < 30);
}

/// Clients that have had their answer and stay take all descriptors, though there are places left. They have to go for the next one, and not only after `idle_ms`.
#[test]
fn idle_clients_give_descriptors_back() {
    let server = server(|_| {});
    limit_descriptors(100);
    let script = format!("
import socket,time,resource
resource.setrlimit(resource.RLIMIT_NOFILE,(5000,5000))
def one():
    s=socket.create_connection(('127.0.0.1',{}));s.settimeout(30);s.sendall(b'GET /hello HTTP/1.1\\r\\nHost: a\\r\\n\\r\\n');return s
kept=[];slowest=0;ok=0
for _ in range(200):
    t=time.time();s=one();ok+=s.recv(12)==b'HTTP/1.1 200';slowest=max(slowest,time.time()-t);kept.append(s)
print(ok,round(slowest,1))
", server.address.port());
    let out = std::process::Command::new("python3").arg("-c").arg(script).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    println!("200 clients that stay, with 100 descriptors: {} (served, the longest wait in seconds)", text.trim());
    let (served, slowest) = text.trim().split_once(' ').unwrap();
    assert!(served == "200" && slowest.parse::<f32>().unwrap() < 5.0);
}
