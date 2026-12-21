//! A server that answers each request with what it read, for `differ/main.go`: the field `X-Read` has the method, the target, the
//! host, the body's length and its sum, and the other fields' sum.
//!
//!     rt --crate-name mirror --extern http tools/net/attack/mirror.rs -o $S/out/mirror && $S/out/mirror

use std::net::TcpListener;
use std::sync::Arc;

use http::*;

struct Mirror;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|it| format!("{it:02x}")).collect::<String>() + "."
}

fn method(it: &Method) -> &'static str {
    match it {
        Method::Get => "GET",
        Method::Head => "HEAD",
        Method::Post => "POST",
        Method::Put => "PUT",
        Method::Delete => "DELETE",
        Method::Options => "OPTIONS",
        Method::Patch => "PATCH",
        Method::Other => "OTHER",
    }
}

impl Handler for Mirror {
    fn admit(&self, _head: &Head) -> Admit {
        Admit::Body { max: 1 << 20 }
    }

    fn handle(&self, request: Request, reply: Reply) {
        let Request { head, body } = request;
        let RequestBody::Bytes(body) = body else { unreachable!() };
        let mut fields: Vec<String> = (0..head.headers.len())
            .map(|index| head.headers.at(index))
            .map(|(name, value)| (name.to_ascii_lowercase(), value))
            .filter(|(name, _)| name.starts_with(b"x-"))
            .map(|(name, value)| format!("{}={}", hex(&name), hex(value)))
            .collect();
        fields.sort();
        let mut response = Response::new(200, Body::Bytes(b"read".to_vec()));
        response.headers.add("X-Read", &format!(
            "{} {} {} {} {}",
            method(&head.method), hex(head.target.as_bytes()), hex(head.headers.bytes("host").unwrap_or(b"")), hex(&body), fields.join(",")
        ));
        reply.answer(response);
    }
}

fn main() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    println!("{}", listener.local_addr().unwrap());
    let mut options = ServerOptions::new();
    options.loops = 1;
    options.head_ms = 1_000;
    options.pause_ms = 1_000;
    std::thread::spawn(|| {
        let _ = std::io::Read::read(&mut std::io::stdin(), &mut [0]);
        std::process::exit(0);
    });
    serve(listener, Arc::new(Mirror), &options).unwrap();
}
