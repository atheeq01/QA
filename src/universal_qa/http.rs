use crate::workspace::profile::validate_loopback_http_url;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};

const MAX_BODY: usize = 262_144;
const MAX_METADATA: usize = 32_768;
const MAX_LINE: u64 = 8192;

pub(crate) fn connect_loopback(host: &str, port: u16, timeout: Duration) -> io::Result<TcpStream> {
    let v4 = SocketAddr::from(([127, 0, 0, 1], port));
    let v6 = SocketAddr::from(([0, 0, 0, 0, 0, 0, 0, 1], port));
    let addrs = if host.eq_ignore_ascii_case("localhost") {
        [v6, v4]
    } else {
        [v4, v6]
    };
    let per_attempt = timeout.min(Duration::from_millis(1500));
    let mut last_err = None;
    for addr in addrs {
        match TcpStream::connect_timeout(&addr, per_attempt) {
            Ok(stream) => return Ok(stream),
            Err(err) => last_err = Some(err),
        }
    }
    Err(last_err.unwrap_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "connect failed")))
}

pub(crate) fn probe_loopback_http(
    method: &str,
    url: &str,
    body: Option<&str>,
    request_id: &str,
) -> Result<(u16, String), String> {
    let (host, port, path) = validate_loopback_http_url(url)?;
    let host = if url.trim().starts_with("http://localhost:") {
        "localhost".to_owned()
    } else {
        host
    };
    if !method.bytes().all(|b| b.is_ascii_alphabetic())
        || method.is_empty()
        || request_id.bytes().any(|b| b.is_ascii_control())
    {
        return Err("Invalid HTTP method or request ID".into());
    }
    let deadline = Instant::now() + Duration::from_secs(6);
    let mut stream = connect_loopback(&host, port, Duration::from_secs(3))
        .map_err(|e| format!("Connecting to {url}: {e}"))?;
    let method = method.to_ascii_uppercase();
    let mut request = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host}:{port}\r\nX-Request-Id: {request_id}\r\nAccept-Encoding: identity\r\nConnection: close\r\n"
    );
    if let Some(body) = body {
        use std::fmt::Write as _;
        let _ = write!(
            request,
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            body.len()
        );
    }
    request.push_str("\r\n");
    request.push_str(body.unwrap_or_default());
    let result = (|| {
        let mut pending = request.as_bytes();
        while !pending.is_empty() {
            stream.set_write_timeout(Some(remaining(deadline)?))?;
            let count = stream.write(pending)?;
            if count == 0 {
                return Err(io::ErrorKind::WriteZero.into());
            }
            pending = &pending[count..];
        }
        let mut reader = BufReader::new(DeadlineReader { stream, deadline });
        let (status, body) = read_response(&mut reader, &method)?;
        let body = String::from_utf8(body).map_err(|_| invalid("HTTP body is not UTF-8 text"))?;
        Ok((status, body))
    })();
    result.map_err(|e: io::Error| format!("HTTP transport error for {url}: {e}"))
}

struct DeadlineReader {
    stream: TcpStream,
    deadline: Instant,
}

impl Read for DeadlineReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        self.stream
            .set_read_timeout(Some(remaining(self.deadline)?))?;
        self.stream.read(out).map_err(|err| match err.kind() {
            io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => {
                io::Error::new(io::ErrorKind::TimedOut, "HTTP response deadline expired")
            }
            _ => err,
        })
    }
}

fn remaining(deadline: Instant) -> io::Result<Duration> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "HTTP deadline expired",
        ));
    }
    Ok(remaining)
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn read_line(reader: &mut impl BufRead, metadata: &mut usize) -> io::Result<Vec<u8>> {
    let mut line = Vec::new();
    let count = reader.take(MAX_LINE + 1).read_until(b'\n', &mut line)?;
    *metadata += count;
    if count as u64 > MAX_LINE || *metadata > MAX_METADATA {
        return Err(invalid("HTTP framing exceeds size limit"));
    }
    if !line.ends_with(b"\r\n") {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "incomplete HTTP line",
        ));
    }
    line.truncate(count - 2);
    Ok(line)
}

fn parse_field(line: &[u8]) -> io::Result<(&str, &[u8])> {
    let colon = line
        .iter()
        .position(|b| *b == b':')
        .ok_or_else(|| invalid("invalid HTTP header"))?;
    let name = &line[..colon];
    let value = &line[colon + 1..];
    if name.is_empty()
        || !name
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(b))
        || value.iter().any(|b| b.is_ascii_control() && *b != b'\t')
    {
        return Err(invalid("invalid HTTP header"));
    }
    Ok((
        std::str::from_utf8(name).map_err(|_| invalid("invalid HTTP header name"))?,
        value.trim_ascii(),
    ))
}

fn read_response(reader: &mut impl BufRead, method: &str) -> io::Result<(u16, Vec<u8>)> {
    let mut metadata = 0;
    loop {
        let line = read_line(reader, &mut metadata)?;
        let mut words = line.splitn(3, |b| *b == b' ');
        if !matches!(words.next(), Some(b"HTTP/1.0" | b"HTTP/1.1")) {
            return Err(invalid("unsupported HTTP response version"));
        }
        let code = words.next().ok_or_else(|| invalid("missing HTTP status"))?;
        let status = if let [
            first @ b'1'..=b'5',
            second @ b'0'..=b'9',
            third @ b'0'..=b'9',
        ] = code
        {
            u16::from(first - b'0') * 100 + u16::from(second - b'0') * 10 + u16::from(third - b'0')
        } else {
            return Err(invalid("invalid HTTP status"));
        };
        let mut length = None;
        let mut chunked = false;
        let mut unsupported_encoding = false;
        loop {
            let line = read_line(reader, &mut metadata)?;
            if line.is_empty() {
                break;
            }
            let (name, value) = parse_field(&line)?;
            if name.eq_ignore_ascii_case("content-length") {
                for value in value.split(|b| *b == b',') {
                    let value = value.trim_ascii();
                    let parsed = std::str::from_utf8(value)
                        .ok()
                        .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
                        .and_then(|s| s.parse::<usize>().ok())
                        .ok_or_else(|| invalid("invalid HTTP Content-Length"))?;
                    if length
                        .replace(parsed)
                        .is_some_and(|previous| previous != parsed)
                    {
                        return Err(invalid("conflicting HTTP Content-Length values"));
                    }
                }
            } else if name.eq_ignore_ascii_case("transfer-encoding") {
                if chunked || !value.eq_ignore_ascii_case(b"chunked") {
                    return Err(invalid("unsupported HTTP Transfer-Encoding"));
                }
                chunked = true;
            } else if name.eq_ignore_ascii_case("content-encoding") {
                unsupported_encoding |= !value.eq_ignore_ascii_case(b"identity");
            }
        }
        if chunked && length.is_some() {
            return Err(invalid("conflicting HTTP response framing"));
        }
        if status == 101 || method == "CONNECT" && (200..300).contains(&status) {
            return Err(invalid("unsupported HTTP protocol switch"));
        }
        if status < 200 {
            continue;
        }
        if method == "HEAD" || matches!(status, 204 | 304) {
            return Ok((status, Vec::new()));
        }
        if unsupported_encoding {
            return Err(invalid("unsupported HTTP Content-Encoding"));
        }
        let mut body = Vec::new();
        if chunked {
            read_chunks(reader, &mut metadata, &mut body)?;
        } else if let Some(length) = length {
            read_body_bytes(reader, &mut body, length)?;
        } else {
            // HTTP/1.0 and some HTTP/1.1 servers delimit the body by closing the connection.
            reader.take((MAX_BODY + 1) as u64).read_to_end(&mut body)?;
            if body.len() > MAX_BODY {
                return Err(invalid("HTTP body exceeds size limit"));
            }
        }
        return Ok((status, body));
    }
}

fn read_body_bytes(reader: &mut impl Read, body: &mut Vec<u8>, length: usize) -> io::Result<()> {
    let start = body.len();
    if length > MAX_BODY - start {
        return Err(invalid("HTTP body exceeds size limit"));
    }
    body.resize(start + length, 0);
    reader.read_exact(&mut body[start..]).map_err(|err| {
        if err.kind() == io::ErrorKind::UnexpectedEof {
            io::Error::new(err.kind(), "incomplete HTTP body")
        } else {
            err
        }
    })
}

fn read_chunks(
    reader: &mut impl BufRead,
    metadata: &mut usize,
    body: &mut Vec<u8>,
) -> io::Result<()> {
    loop {
        let line = read_line(reader, metadata)?;
        let size = line.split(|b| *b == b';').next().unwrap_or_default();
        let size = std::str::from_utf8(size)
            .ok()
            .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .and_then(|s| usize::from_str_radix(s, 16).ok())
            .ok_or_else(|| invalid("invalid HTTP chunk size"))?;
        if size == 0 {
            loop {
                let trailer = read_line(reader, metadata)?;
                if trailer.is_empty() {
                    return Ok(());
                }
                let (name, _) = parse_field(&trailer)?;
                if name.eq_ignore_ascii_case("content-length")
                    || name.eq_ignore_ascii_case("transfer-encoding")
                {
                    return Err(invalid("invalid HTTP framing trailer"));
                }
            }
        }
        read_body_bytes(reader, body, size)?;
        let mut end = [0; 2];
        reader.read_exact(&mut end)?;
        if end != *b"\r\n" {
            return Err(invalid("invalid HTTP chunk terminator"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{net::TcpListener, sync::mpsc, thread};

    #[test]
    fn reads_supported_http_framing() {
        let cases: &[(&[u8], &str, u16, &[u8])] = &[
            (b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok", "GET", 200, b"ok"),
            (b"HTTP/1.1 103 Early Hints\r\nLink: </foo>\r\n\r\nHTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n1;key=value\r\no\r\n1\r\nk\r\n0\r\nX-Note: done\r\n\r\n", "GET", 200, b"ok"),
            (b"HTTP/1.0 200 OK\r\n\r\nok", "GET", 200, b"ok"),
            (b"HTTP/1.1 200 OK\r\nContent-Length: 9000\r\n\r\n", "HEAD", 200, b""),
            (b"HTTP/1.1 204 No Content\r\n\r\n", "GET", 204, b""),
            (b"HTTP/1.1 304 Not Modified\r\nContent-Length: 9000\r\n\r\n", "GET", 304, b""),
        ];
        for &(wire, method, status, body) in cases {
            let mut reader = BufReader::with_capacity(3, wire);
            assert_eq!(
                read_response(&mut reader, method).unwrap(),
                (status, body.to_vec())
            );
        }
    }

    #[test]
    fn rejects_incomplete_or_oversized_responses() {
        let cases: &[(&[u8], io::ErrorKind)] = &[
            (
                b"HTTP/1.1 200 OK\r\nContent-Length: 32\r\n\r\n{\"total\":42}",
                io::ErrorKind::UnexpectedEof,
            ),
            (
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nok\r\n",
                io::ErrorKind::UnexpectedEof,
            ),
            (
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nokxx0\r\n\r\n",
                io::ErrorKind::InvalidData,
            ),
            (
                b"HTTP/1.1 200 OK\r\nContent-Length: 300000\r\n\r\n",
                io::ErrorKind::InvalidData,
            ),
            (
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nfffff\r\n",
                io::ErrorKind::InvalidData,
            ),
            (
                b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nTransfer-Encoding: chunked\r\n\r\n",
                io::ErrorKind::InvalidData,
            ),
            (
                b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nContent-Length: 8\r\n\r\nok",
                io::ErrorKind::InvalidData,
            ),
        ];
        for &(mut wire, kind) in cases {
            assert_eq!(read_response(&mut wire, "GET").unwrap_err().kind(), kind);
        }
        let wire = [
            b"HTTP/1.0 200 OK\r\n\r\n".as_slice(),
            &vec![b'x'; MAX_BODY + 1],
        ]
        .concat();
        assert_eq!(
            read_response(&mut wire.as_slice(), "GET")
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn a_stalled_response_cannot_supply_partial_evidence() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let (ready, received) = mpsc::channel();
        let (finished, release) = mpsc::channel();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 32\r\n\r\n{\"total\":42}")
                .unwrap();
            ready.send(()).unwrap();
            let _ = release.recv_timeout(Duration::from_secs(2));
        });
        let stream = TcpStream::connect(addr).unwrap();
        received.recv_timeout(Duration::from_secs(2)).unwrap();
        let deadline = Instant::now() + Duration::from_millis(100);
        let mut reader = BufReader::new(DeadlineReader { stream, deadline });
        let result = read_response(&mut reader, "GET");
        let _ = finished.send(());
        server.join().unwrap();
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
    }
}
