use crate::incoming::Pipe;
use crate::serve::{read_body, read_head};
use crate::{Body, Headers, Method, Next, Response, Waker};
use std::io::{BufReader, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};

#[derive(Clone)]
pub struct ClientOptions {
    pub idle_ms: u64,
    pub idle_most: usize,
    pub connect_ms: u64,
}
impl ClientOptions {
    pub fn new() -> ClientOptions {
        ClientOptions { idle_ms: 50_000, idle_most: 256, connect_ms: 5_000 }
    }
}
pub struct ClientRequest {
    pub method: Method,
    pub url: String,
    pub headers: Headers,
    pub body: Body,
}
#[derive(Clone)]
pub struct ClientLimits {
    pub head_ms: u64,
    pub pause_ms: u64,
    pub gather: Option<usize>,
    pub whole_ms: Option<u64>,
}
impl ClientLimits {
    pub fn new() -> ClientLimits {
        ClientLimits { head_ms: 30_000, pause_ms: 30_000, gather: None, whole_ms: None }
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ClientError {
    Url,
    Connect,
    Timeout,
    Broken,
    Malformed,
    TooLarge,
    Stopped,
}
#[derive(Clone)]
pub struct Client {
    proxy: SocketAddr,
    options: ClientOptions,
}

/// A body that came whole with its head, and isn't longer, is handed on as it is.
const SHORT: usize = 64 * 1024;

/// The time for one wait, which ends with the whole exchange.
fn left(most_ms: u64, end: Option<Instant>) -> Duration {
    let most = Duration::from_millis(most_ms);
    match end {
        Some(end) => most.min(end.saturating_duration_since(Instant::now())).max(Duration::from_millis(1)),
        None => most,
    }
}

type Done = Box<dyn FnOnce(Result<Response, ClientError>) + Send>;

impl Client {
    pub fn new(proxy: SocketAddr, options: &ClientOptions) -> Client {
        Client { proxy, options: options.clone() }
    }

    pub fn send(&self, request: ClientRequest, limits: ClientLimits, done: Done) {
        let me = self.clone();
        std::thread::spawn(move || me.exchange(request, &limits, done));
    }

    pub fn send_and_wait(&self, request: ClientRequest, limits: ClientLimits) -> Result<Response, ClientError> {
        let (sender, receiver) = std::sync::mpsc::channel();
        self.send(request, limits, Box::new(move |result| drop(sender.send(result))));
        receiver.recv().unwrap_or(Err(ClientError::Stopped))
    }

    /// On a thread of its own, which also fills the answer's body if that is a stream.
    fn exchange(&self, request: ClientRequest, limits: &ClientLimits, done: Done) {
        let is_head = request.method == Method::Head;
        let end = limits.whole_ms.map(|whole| Instant::now() + Duration::from_millis(whole));
        let (mut reader, status, headers) = match self.ask(request, limits, end) {
            Ok(answered) => answered,
            Err(error) => return done(Err(error)),
        };
        let _ = reader.get_ref().set_read_timeout(Some(left(limits.pause_ms, end)));
        if is_head {
            return done(Ok(Response { status, headers, body: Body::Empty }));
        }
        let is_here = headers.get("content-length").and_then(|length| length.parse::<usize>().ok());
        let is_here = is_here.is_some_and(|length| length <= SHORT && length <= reader.buffer().len());
        if limits.gather.is_none() && !is_here {
            let (pipe, incoming) = Pipe::new(reader.get_ref().try_clone().ok(), end);
            let body = Body::Stream(Box::new(incoming));
            let copy = headers.clone();
            done(Ok(Response { status, headers, body }));
            pipe.fill(&mut reader, &copy, true);
            return;
        }
        let body = read_body(&mut reader, &headers, limits.gather.unwrap_or(SHORT), true);
        done(match body {
            Ok(body) if body.is_empty() => Ok(Response { status, headers, body: Body::Empty }),
            Ok(body) => Ok(Response { status, headers, body: Body::Bytes(body) }),
            Err(true) => Err(ClientError::TooLarge),
            Err(false) => Err(ClientError::Broken),
        });
    }

    fn ask(&self, request: ClientRequest, limits: &ClientLimits, end: Option<Instant>) -> Result<(BufReader<TcpStream>, u16, Headers), ClientError> {
        if !request.url.bytes().all(|byte| byte > b' ' && byte < 0x7f && byte != b'#') {
            return Err(ClientError::Url);
        }
        let host = request.url.split('/').nth(2).ok_or(ClientError::Url)?;
        let connect = Duration::from_millis(self.options.connect_ms);
        let mut stream = TcpStream::connect_timeout(&self.proxy, connect).map_err(|_| ClientError::Connect)?;
        let method = match request.method {
            Method::Post => "POST",
            Method::Head => "HEAD",
            _ => "GET",
        };
        let promised = request.headers.get("content-length").map(|length| length.to_string());
        let mut out = format!("{method} {} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n", request.url).into_bytes();
        request.headers.write(&mut out);
        let mut source = None;
        let body = match request.body {
            Body::Empty => Vec::new(),
            Body::Bytes(bytes) => bytes,
            Body::Shared(bytes) => bytes.to_vec(),
            Body::Stream(stream) => {
                source = Some(stream);
                Vec::new()
            }
            Body::File { .. } => return Err(ClientError::Broken),
        };
        let length = if source.is_some() { promised } else { Some(body.len().to_string()) };
        match &length {
            Some(length) => out.extend_from_slice(format!("Content-Length: {length}\r\n\r\n").as_bytes()),
            None => out.extend_from_slice(b"Transfer-Encoding: chunked\r\n\r\n"),
        }
        out.extend_from_slice(&body);
        stream.write_all(&out).map_err(|_| ClientError::Broken)?;
        if let Some(mut source) = source {
            let waker = Waker::standin();
            source.start(waker.clone());
            loop {
                if end.is_some_and(|end| Instant::now() >= end) {
                    return Err(ClientError::Timeout);
                }
                let mut piece = match source.next(1 << 16) {
                    Next::Data(bytes) if bytes.is_empty() => continue,
                    Next::Data(bytes) => bytes.to_vec(),
                    Next::Wait => {
                        // As the real one: whoever wants to be asked again has to say so.
                        waker.standin_wait(left(3_600_000, end).as_millis() as u64 + 1);
                        continue;
                    }
                    Next::End => break,
                    Next::Fail => return Err(ClientError::Broken),
                };
                if length.is_none() {
                    piece = [format!("{:x}\r\n", piece.len()).as_bytes(), &piece, b"\r\n"].concat();
                }
                // It may have answered already, and take no more.
                if stream.write_all(&piece).is_err() {
                    break;
                }
            }
            if length.is_none() {
                let _ = stream.write_all(b"0\r\n\r\n");
            }
        }
        let _ = stream.set_read_timeout(Some(left(limits.head_ms, end)));
        let mut reader = BufReader::new(stream);
        let (line, headers) = read_head(&mut reader).ok_or(ClientError::Timeout)?;
        let status = line.split(' ').nth(1).and_then(|status| status.parse().ok()).ok_or(ClientError::Malformed)?;
        Ok((reader, status, headers))
    }
}
