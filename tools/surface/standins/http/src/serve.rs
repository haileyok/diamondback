use crate::incoming::Pipe;
use crate::{Admit, Answered, Body, Handler, Head, Headers, Method, Next, Reply, Request, RequestBody, Response, ServerOptions, Source, Waker, standin_client};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

pub fn serve<H: Handler + 'static>(listener: TcpListener, handler: Arc<H>, options: &ServerOptions) -> io::Result<()> {
    listener.set_nonblocking(true)?;
    loop {
        if options.stop.as_ref().is_some_and(|stop| *stop.0.lock().unwrap()) {
            return Ok(());
        }
        match listener.accept() {
            Ok((stream, peer)) => {
                let (handler, header) = (handler.clone(), options.client_header.clone());
                stream.set_nonblocking(false)?;
                std::thread::spawn(move || {
                    let _ = connection(stream, peer, header.as_deref(), &*handler);
                });
            }
            Err(_) => std::thread::sleep(std::time::Duration::from_millis(2)),
        }
    }
}

pub fn read_head(reader: &mut impl BufRead) -> Option<(String, Headers)> {
    let mut first = String::new();
    let mut line = Vec::new();
    let mut headers = Headers::new();
    loop {
        line.clear();
        if reader.read_until(b'\n', &mut line).ok()? == 0 {
            return None;
        }
        let text = line.strip_suffix(b"\n")?;
        let text = text.strip_suffix(b"\r").unwrap_or(text);
        if text.is_empty() {
            return if first.is_empty() { None } else { Some((first, headers)) };
        } else if first.is_empty() {
            first = String::from_utf8_lossy(text).into_owned();
        } else {
            let colon = text.iter().position(|b| *b == b':')?;
            headers.add_bytes(&text[..colon], &text[colon + 1..]);
        }
    }
}

/// `Err(true)`: over `max`.
pub fn read_body(reader: &mut impl BufRead, headers: &Headers, max: usize, to_close: bool) -> Result<Vec<u8>, bool> {
    let mut out = Vec::new();
    if headers.get("transfer-encoding").is_some_and(|coding| coding.eq_ignore_ascii_case("chunked")) {
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).map_err(|_| false)?;
            let size = usize::from_str_radix(line.trim().split(';').next().unwrap(), 16).map_err(|_| false)?;
            let start = out.len();
            if start + size > max {
                return Err(true);
            }
            out.resize(start + size, 0);
            reader.read_exact(&mut out[start..]).map_err(|_| false)?;
            line.clear();
            reader.read_line(&mut line).map_err(|_| false)?;
            if size == 0 {
                return Ok(out);
            }
        }
    }
    let Some(length) = headers.get("content-length") else {
        if to_close {
            reader.take(max as u64 + 1).read_to_end(&mut out).map_err(|_| false)?;
        }
        return if out.len() > max { Err(true) } else { Ok(out) };
    };
    let length: usize = length.parse().map_err(|_| false)?;
    if length > max {
        return Err(true);
    }
    out.resize(length, 0);
    reader.read_exact(&mut out).map_err(|_| false)?;
    Ok(out)
}

fn percent(text: &str, plus: bool) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let hex = |i: usize| bytes.get(i).and_then(|b| (*b as char).to_digit(16));
        if bytes[at] == b'%'
            && let (Some(high), Some(low)) = (hex(at + 1), hex(at + 2))
        {
            out.push((high * 16 + low) as u8);
            at += 3;
        } else {
            out.push(if plus && bytes[at] == b'+' { b' ' } else { bytes[at] });
            at += 1;
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| text.to_string())
}

/// The peer, or whom the proxy names in this header.
fn client_of(headers: &Headers, peer: SocketAddr, header: Option<&str>) -> Option<IpAddr> {
    let Some(header) = header else { return Some(standin_client(peer.ip())) };
    if headers.count(header) != 1 {
        return None;
    }
    Some(standin_client(headers.get(header)?.trim().parse().ok()?))
}

pub fn parse_head(line: &str, headers: Headers, peer: SocketAddr, header: Option<&str>) -> Option<Head> {
    let mut words = line.split(' ');
    let method = match words.next()? {
        "GET" => Method::Get,
        "HEAD" => Method::Head,
        "POST" => Method::Post,
        "PUT" => Method::Put,
        "DELETE" => Method::Delete,
        "OPTIONS" => Method::Options,
        "PATCH" => Method::Patch,
        _ => Method::Other,
    };
    let target = words.next()?.to_string();
    let (path, query) = target.split_once('?').unwrap_or((&target, ""));
    let path = percent(path, false);
    let pairs = query.split('&').filter(|pair| !pair.is_empty()).map(|pair| {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        (percent(key, true), percent(value, true))
    });
    let query = pairs.collect();
    let upgrades = headers.get("upgrade").is_some_and(|upgrade| upgrade.eq_ignore_ascii_case("websocket"));
    let client = client_of(&headers, peer, header);
    Some(Head { method, path, query, target, headers, peer, client, upgrades, note: OnceLock::new() })
}

fn connection<H: Handler>(stream: TcpStream, peer: SocketAddr, header: Option<&str>, handler: &H) -> io::Result<()> {
    let _ = stream.set_nodelay(true);
    let mut writer = stream.try_clone()?;
    let mut reader = BufReader::new(stream);
    while let Some((line, headers)) = read_head(&mut reader) {
        let closes = headers.get("connection").is_some_and(|connection| connection.eq_ignore_ascii_case("close"));
        let Some(head) = parse_head(&line, headers, peer, header) else { return Ok(()) };
        let is_head = head.method == Method::Head;
        let key = head.headers.get("sec-websocket-key").unwrap_or("").to_string();
        let max = match handler.admit(&head) {
            Admit::Body { max } => Some(max),
            Admit::Stream => None,
            // The real one gathers a body in chunks up to here too.
            Admit::Either { max } => Some(max).filter(|max| head.headers.get("content-length").is_none_or(|length| length.parse::<usize>().is_ok_and(|length| length <= *max)) && head.headers.get("transfer-encoding").is_none()),
            Admit::Answer(response) | Admit::Refuse { response, .. } => {
                write_response(&mut writer, response, is_head, true)?;
                return drain(reader);
            }
        };
        if head.headers.get("expect").is_some() {
            writer.write_all(b"HTTP/1.1 100 Continue\r\n\r\n")?;
        }
        let (reply, receiver) = Reply::standin();
        let (mut is_broken, mut early) = (false, None);
        if let Some(max) = max {
            let body = match read_body(&mut reader, &head.headers, max, false) {
                Ok(body) => body,
                Err(true) => {
                    write_response(&mut writer, handler.too_large(&head), is_head, true)?;
                    return drain(reader);
                }
                Err(false) => return Ok(()),
            };
            handler.handle(Request { head, body: RequestBody::Bytes(body) }, reply);
        } else {
            let headers = head.headers.clone();
            let (pipe, incoming) = Pipe::new(None, None);
            handler.handle(Request { head, body: RequestBody::Stream(incoming) }, reply);
            let answered = std::thread::scope(|scope| {
                let filling = scope.spawn(|| pipe.fill(&mut reader, &headers, false));
                let answered = receiver.recv();
                // The body's last bytes may be on their way.
                let (soon, late) = (Instant::now() + Duration::from_millis(50), Instant::now() + Duration::from_secs(2));
                while !filling.is_finished() && Instant::now() < soon {
                    std::thread::sleep(Duration::from_millis(1));
                }
                if filling.is_finished() {
                    is_broken = !filling.join().unwrap();
                    return Ok(Some(answered));
                }
                // An answer doesn't wait for a body that nobody wants.
                if let Ok(Answered::Response(response)) = answered {
                    write_response(&mut writer, response, is_head, true)?;
                }
                writer.shutdown(Shutdown::Write)?;
                while !filling.is_finished() && Instant::now() < late {
                    std::thread::sleep(Duration::from_millis(1));
                }
                let _ = writer.shutdown(Shutdown::Both);
                io::Result::Ok(None)
            })?;
            let Some(answered) = answered else { return Ok(()) };
            early = Some(answered);
        }
        match early.unwrap_or_else(|| receiver.recv()) {
            Ok(Answered::Response(response)) => {
                write_response(&mut writer, response, is_head, closes || is_broken)?;
                if is_broken {
                    return drain(reader);
                }
            }
            Ok(Answered::Upgrade(source)) => return websocket(writer, reader, source, &key),
            Err(_) => return Ok(()),
        }
        if closes {
            return Ok(());
        }
    }
    Ok(())
}

/// So that the client can read the answer before the connection is reset.
fn drain(mut reader: BufReader<TcpStream>) -> io::Result<()> {
    let _ = reader.get_ref().shutdown(std::net::Shutdown::Write);
    let _ = reader.get_ref().set_read_timeout(Some(std::time::Duration::from_secs(1)));
    let mut rest = vec![0; 1 << 16];
    while reader.read(&mut rest).is_ok_and(|count| count > 0) {}
    Ok(())
}

fn write_response(writer: &mut TcpStream, response: Response, is_head: bool, closes: bool) -> io::Result<()> {
    let date = "Thu, 01 Jan 2026 00:00:00 GMT";
    let mut out = format!("HTTP/1.1 {} X\r\nDate: {date}\r\n", response.status).into_bytes();
    response.headers.write(&mut out);
    out.extend_from_slice(if closes { b"Connection: close\r\n" } else { b"Connection: keep-alive\r\n" });
    let mut source = None;
    let body = match response.body {
        Body::Empty => Vec::new(),
        Body::Bytes(bytes) => bytes,
        Body::Shared(bytes) => bytes.to_vec(),
        Body::File { file, offset, length } => {
            let mut file = std::fs::File::from(file);
            file.seek(SeekFrom::Start(offset))?;
            let mut bytes = vec![0; length as usize];
            file.read_exact(&mut bytes)?;
            bytes
        }
        Body::Stream(stream) => {
            source = Some(stream);
            Vec::new()
        }
    };
    let Some(mut source) = source else {
        if response.status != 204 && response.status != 304 {
            let length = match response.headers.get("content-length") {
                Some(length) if is_head => length.to_string(),
                _ => body.len().to_string(),
            };
            out.extend_from_slice(format!("Content-Length: {length}\r\n").as_bytes());
        }
        out.extend_from_slice(b"\r\n");
        if !is_head {
            out.extend_from_slice(&body);
        }
        return writer.write_all(&out);
    };
    let length = response.headers.get("content-length");
    match length {
        Some(length) => out.extend_from_slice(format!("Content-Length: {length}\r\n\r\n").as_bytes()),
        None => out.extend_from_slice(b"Transfer-Encoding: chunked\r\n\r\n"),
    }
    writer.write_all(&out)?;
    if is_head {
        return Ok(());
    }
    let waker = Waker::standin();
    source.start(waker.clone());
    loop {
        match source.next(1 << 16) {
            Next::Data(bytes) if bytes.is_empty() => {}
            Next::Data(bytes) if length.is_some() => writer.write_all(&bytes)?,
            Next::Data(bytes) => {
                writer.write_all(format!("{:x}\r\n", bytes.len()).as_bytes())?;
                writer.write_all(&bytes)?;
                writer.write_all(b"\r\n")?;
            }
            Next::Wait => {
                waker.standin_wait(100);
            }
            Next::End if length.is_some() => return Ok(()),
            Next::End => return writer.write_all(b"0\r\n\r\n"),
            Next::Fail => return Err(io::Error::from(io::ErrorKind::BrokenPipe)),
        }
    }
}

fn websocket(mut writer: TcpStream, reader: BufReader<TcpStream>, mut source: Box<dyn Source + Send>, key: &str) -> io::Result<()> {
    let accept = hash::sha1(format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11").as_bytes());
    let mut accept = encoding::base64_encode(&accept);
    while accept.len() % 4 != 0 {
        accept.push('=');
    }
    writer.write_all(format!("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n").as_bytes())?;
    let waker = Waker::standin();
    source.start(waker.clone());
    // Whatever the client sends, this only notices that it left.
    let gone = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (there, wake) = (gone.clone(), waker.clone());
    std::thread::spawn(move || {
        let mut reader = reader;
        let mut bytes = [0; 256];
        while reader.read(&mut bytes).is_ok_and(|count| count > 0 && bytes[0] & 0x0f != 8) {}
        there.store(true, std::sync::atomic::Ordering::SeqCst);
        wake.wake();
    });
    loop {
        if gone.load(std::sync::atomic::Ordering::SeqCst) {
            return Ok(());
        }
        match source.next(1 << 20) {
            Next::Data(bytes) => frame(&mut writer, 0x82, &bytes)?,
            Next::Wait => {
                waker.standin_wait(1000);
            }
            Next::End | Next::Fail => {
                let (code, reason) = source.close();
                let mut payload = code.to_be_bytes().to_vec();
                payload.extend_from_slice(reason.as_bytes());
                frame(&mut writer, 0x88, &payload)?;
                std::thread::sleep(std::time::Duration::from_millis(50));
                return Ok(());
            }
        }
    }
}

fn frame(writer: &mut TcpStream, first: u8, payload: &[u8]) -> io::Result<()> {
    let mut out = vec![first];
    match payload.len() {
        length if length < 126 => out.push(length as u8),
        length if length < 1 << 16 => {
            out.push(126);
            out.extend_from_slice(&(length as u16).to_be_bytes());
        }
        length => {
            out.push(127);
            out.extend_from_slice(&(length as u64).to_be_bytes());
        }
    }
    out.extend_from_slice(payload);
    writer.write_all(&out)
}
