//! The demo handler as a server of its own: serve PORT FILE [PROXY_PORT]. `/emit?n=..&size=..&every_us=..` adds events.

mod demo;

use std::net::TcpListener;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use demo::Demo;
use http::*;

struct WithEvents(Demo);

impl Handler for WithEvents {
    fn admit(&self, head: &Head) -> Admit {
        self.0.admit(head)
    }

    fn handle(&self, request: Request, reply: Reply) {
        if request.head.path != "/emit" {
            return self.0.handle(request, reply);
        }
        let number = |name| request.head.query_value(name).and_then(|it| it.parse().ok()).unwrap_or(0u64);
        let (count, size, pause) = (number("n"), number("size") as usize, number("every_us"));
        let log = self.0.log.clone();
        thread::spawn(move || {
            for _ in 0..count {
                log.append([vec![7; size]]);
                if pause > 0 {
                    thread::sleep(Duration::from_micros(pause));
                }
            }
            reply.answer(Response::text(200, "emitted"));
        });
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let proxy = args.get(3).map_or(1, |it| it.parse().unwrap());
    let demo = Demo::new(([127, 0, 0, 1], proxy).into(), args[2].clone().into());
    let listener = TcpListener::bind(("127.0.0.1", args[1].parse().unwrap())).unwrap();
    println!("{} {}", listener.local_addr().unwrap(), std::process::id());
    // Whoever measures it does so from one address.
    let mut options = ServerOptions::new();
    options.client_connections = usize::MAX;
    // What tools/net/attack/places.py, shortage.py and ahead.py set
    let set = |name: &str| std::env::var(name).ok();
    options.client_header = set("CLIENT_HEADER");
    for (name, to) in [("LOOPS", &mut options.loops), ("CONNECTIONS", &mut options.connections), ("CLIENT_CONNECTIONS", &mut options.client_connections), ("MEMORY", &mut options.memory)] {
        if let Some(text) = set(name) {
            *to = text.parse().unwrap();
        }
    }
    options.client_memory = set("CLIENT_MEMORY").map_or(options.memory, |it| it.parse().unwrap());
    serve(listener, Arc::new(WithEvents(demo)), &options).unwrap();
}
