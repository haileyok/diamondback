//! A body that is read while it comes in.

use crate::{Body, Headers, Next, Source, Waker};
use std::collections::VecDeque;
use std::io::BufRead;
use std::net::{Shutdown, TcpStream};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// Whoever fills it waits while there is so much in it.
const FULL: usize = 256 * 1024;

struct Queue {
    pieces: VecDeque<Vec<u8>>,
    size: usize,
    /// `Some(false)`: it was cut short.
    end: Option<bool>,
    is_dropped: bool,
    waker: Option<Waker>,
    /// Where it comes from, if that ends with it. Whoever fills it may be waiting there.
    socket: Option<TcpStream>,
    /// When it is cut short, however far it is.
    time: Option<Instant>,
    /// Called if it is cut short.
    call: Option<Box<dyn FnOnce() + Send>>,
}

#[derive(Clone)]
pub(crate) struct Pipe(Arc<(Mutex<Queue>, Condvar)>);

/// Dropping it before its end closes the connection that it comes from.
pub struct Incoming(Pipe);

impl Queue {
    fn is_over(&self) -> bool {
        self.time.is_some_and(|time| Instant::now() >= time)
    }
}

impl Pipe {
    pub fn new(socket: Option<TcpStream>, time: Option<Instant>) -> (Pipe, Incoming) {
        let queue = Queue { pieces: VecDeque::new(), size: 0, end: None, is_dropped: false, waker: None, socket, time, call: None };
        let pipe = Pipe(Arc::new((Mutex::new(queue), Condvar::new())));
        (pipe.clone(), Incoming(pipe))
    }

    fn change(&self, how: impl FnOnce(&mut Queue)) {
        let (waker, call) = {
            let mut queue = self.0.0.lock().unwrap();
            how(&mut queue);
            (queue.waker.clone(), if queue.end == Some(false) { queue.call.take() } else { None })
        };
        if let Some(waker) = waker {
            waker.wake();
        }
        if let Some(call) = call {
            call();
        }
    }

    /// `false`: nobody wants it any more.
    fn push(&self, bytes: &[u8]) -> bool {
        let mut queue = self.0.0.lock().unwrap();
        while queue.size >= FULL && !queue.is_dropped && !queue.is_over() {
            queue = match queue.time {
                Some(time) => self.0.1.wait_timeout(queue, time.saturating_duration_since(Instant::now())).unwrap().0,
                None => self.0.1.wait(queue).unwrap(),
            };
        }
        if queue.is_dropped || queue.is_over() {
            return false;
        }
        drop(queue);
        self.change(|queue| {
            queue.size += bytes.len();
            queue.pieces.push_back(bytes.to_vec());
        });
        true
    }

    /// Fills it from the connection. `false`: that can't be used any more.
    pub fn fill(&self, reader: &mut impl BufRead, headers: &Headers, to_close: bool) -> bool {
        let is_whole = self.read(reader, headers, to_close).is_some();
        self.change(|queue| queue.end = Some(is_whole));
        is_whole
    }

    fn read(&self, reader: &mut impl BufRead, headers: &Headers, to_close: bool) -> Option<()> {
        if headers.get("transfer-encoding").is_some_and(|coding| coding.eq_ignore_ascii_case("chunked")) {
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).ok()?;
                let size = usize::from_str_radix(line.trim().split(';').next()?, 16).ok()?;
                self.copy(reader, size as u64)?;
                line.clear();
                reader.read_line(&mut line).ok()?;
                if size == 0 {
                    return Some(());
                }
            }
        }
        match headers.get("content-length") {
            Some(length) => self.copy(reader, length.parse().ok()?),
            None if to_close => loop {
                let here = reader.fill_buf().ok()?;
                let count = here.len();
                if count == 0 {
                    return Some(());
                }
                if !self.push(here) {
                    return None;
                }
                reader.consume(count);
            },
            None => Some(()),
        }
    }

    fn copy(&self, reader: &mut impl BufRead, length: u64) -> Option<()> {
        let mut left = length;
        while left > 0 {
            let here = reader.fill_buf().ok()?;
            let count = here.len().min(usize::try_from(left).unwrap_or(usize::MAX));
            if count == 0 || !self.push(&here[..count]) {
                return None;
            }
            reader.consume(count);
            left -= count as u64;
        }
        Some(())
    }
}

/// Where a body comes from.
pub struct Line(Pipe);

impl Line {
    pub fn when_broken(self, call: Box<dyn FnOnce() + Send>) {
        self.0.change(|queue| queue.call = Some(call));
    }

    /// Whoever sends it goes.
    pub fn standin_break(self) {
        self.0.change(|queue| queue.end = Some(false));
    }
}

impl Incoming {
    pub fn line(&self) -> Line {
        Line(self.0.clone())
    }

    /// One that has all of this already. Unless `is_whole` says so, it was cut short after that.
    pub fn standin(bytes: &[u8], is_whole: bool) -> Incoming {
        let (pipe, incoming) = Pipe::new(None, None);
        pipe.change(|queue| {
            queue.pieces = bytes.chunks(FULL).map(|piece| piece.to_vec()).collect();
            queue.size = bytes.len();
            queue.end = Some(is_whole);
        });
        incoming
    }

    /// One of which nothing more comes, though it isn't at its end.
    pub fn standin_stalls(bytes: &[u8]) -> Incoming {
        let incoming = Incoming::standin(bytes, false);
        incoming.0.change(|queue| queue.end = None);
        incoming
    }

    /// This so many times, which is made while it is read, and then it is cut short.
    pub fn standin_often(piece: Vec<u8>, times: usize) -> Incoming {
        let (pipe, incoming) = Pipe::new(None, None);
        std::thread::spawn(move || {
            if (0..times).all(|_| pipe.push(&piece)) {
                pipe.change(|queue| queue.end = Some(false));
            }
        });
        incoming
    }

    /// The next piece, for a thread that may wait.
    pub fn read(&mut self) -> std::io::Result<Option<Arc<Vec<u8>>>> {
        self.read_until(None)
    }

    /// The same, but no longer than this.
    pub fn read_within(&mut self, most: Duration) -> std::io::Result<Option<Arc<Vec<u8>>>> {
        self.read_until(Instant::now().checked_add(most))
    }

    fn read_until(&mut self, until: Option<Instant>) -> std::io::Result<Option<Arc<Vec<u8>>>> {
        loop {
            match self.next(FULL) {
                Next::Data(piece) => return Ok(Some(piece)),
                Next::End => return Ok(None),
                Next::Fail => return Err(std::io::ErrorKind::UnexpectedEof.into()),
                Next::Wait if until.is_some_and(|until| Instant::now() >= until) => return Err(std::io::ErrorKind::TimedOut.into()),
                Next::Wait => std::thread::sleep(Duration::from_millis(1)),
            }
        }
    }
}

/// The body of another server's answer.
pub struct Reading {
    first: Option<Vec<u8>>,
    source: Option<Box<dyn Source + Send>>,
}

impl Reading {
    pub fn new(body: Body) -> Reading {
        match body {
            Body::Stream(source) => Reading { first: None, source: Some(source) },
            Body::Bytes(bytes) => Reading { first: Some(bytes), source: None },
            Body::Shared(bytes) => Reading { first: Some(bytes.to_vec()), source: None },
            Body::Empty | Body::File { .. } => Reading { first: None, source: None },
        }
    }

    pub fn read_within(&mut self, most: Duration) -> std::io::Result<Option<Arc<Vec<u8>>>> {
        if let Some(bytes) = self.first.take().filter(|bytes| !bytes.is_empty()) {
            return Ok(Some(Arc::new(bytes)));
        }
        let Some(source) = &mut self.source else { return Ok(None) };
        let until = Instant::now() + most;
        loop {
            match source.next(FULL) {
                Next::Data(piece) => return Ok(Some(piece)),
                Next::End => return Ok(None),
                Next::Fail => return Err(std::io::ErrorKind::UnexpectedEof.into()),
                Next::Wait if Instant::now() >= until => return Err(std::io::ErrorKind::TimedOut.into()),
                Next::Wait => std::thread::sleep(Duration::from_millis(1)),
            }
        }
    }
}

impl Source for Incoming {
    fn start(&mut self, waker: Waker) {
        self.0.0.0.lock().unwrap().waker = Some(waker);
    }

    fn next(&mut self, _room: usize) -> Next {
        let mut queue = self.0.0.0.lock().unwrap();
        match (queue.pieces.pop_front(), queue.end) {
            (Some(piece), _) => {
                queue.size -= piece.len();
                self.0.0.1.notify_all();
                Next::Data(Arc::new(piece))
            }
            (None, None) => Next::Wait,
            (None, Some(true)) => Next::End,
            (None, Some(false)) => Next::Fail,
        }
    }

    fn held(&self) -> usize {
        self.0.0.0.lock().unwrap().size
    }
}

impl Drop for Incoming {
    fn drop(&mut self) {
        let mut queue = self.0.0.0.lock().unwrap();
        queue.is_dropped = true;
        queue.pieces.clear();
        if let Some(socket) = &queue.socket {
            let _ = socket.shutdown(Shutdown::Both);
        }
        self.0.0.1.notify_all();
    }
}
