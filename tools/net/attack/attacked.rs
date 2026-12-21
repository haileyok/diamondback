//! The server that fuzz.rs attacks, as a process of its own.

use std::io::Read;
use std::net::TcpListener;
use std::sync::Arc;
use std::thread;

use http::*;

use crate::handler::Counting;

/// Prints its address, and runs until its standard input ends.
pub fn serve_alone(proxy: u16, memory: usize) {
    let mut client = ClientOptions::new();
    client.idle_ms = 2_000;
    let limits = ClientLimits { head_ms: 1_500, pause_ms: 3_000, whole_ms: None, gather: None };
    let handler = Arc::new(Counting::new(([127, 0, 0, 1], proxy).into(), limits, &client));
    let mut options = ServerOptions::new();
    options.loops = 2;
    options.head_ms = 6_000;
    options.idle_ms = 6_000;
    // While the server answers it doesn't read. What a client sends then may be dropped, and its kernel waits longer and longer to send it again, over 6 s here. That isn't its fault.
    options.pause_ms = std::env::var("PAUSE_MS").map_or(20_000, |it| it.parse().unwrap());
    options.ping_ms = 1_000;
    options.pong_ms = 5_000;
    options.memory = memory;
    // All that the attacks do comes from one address.
    options.client_connections = usize::MAX;
    options.client_memory = memory;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    println!("{}", listener.local_addr().unwrap());
    thread::spawn(move || {
        let _ = std::io::stdin().read(&mut [0]);
        std::process::exit(0);
    });
    serve(listener, handler, &options).unwrap();
}
