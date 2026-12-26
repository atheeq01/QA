use super::{FixtureRequest, FixtureResponse};
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    net::TcpStream,
    time::{Duration, Instant},
};

const MAX_REQUEST: usize = 16 * 1024;

pub(super) fn exchange(
    stream: &mut TcpStream,
    handle: impl FnOnce(FixtureRequest) -> FixtureResponse,
) {
    let response = parse(stream).map_or_else(
        || FixtureResponse {
            status: 400,
            content_type: "application/json",
            headers: vec![],
            body: br#"{"error":"invalid_request"}"#.to_vec(),
        },
        handle,
    );
    let reason = match response.status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        415 => "Unsupported Media Type",
        422 => "Unprocessable Content",
        _ => "Server Error",
    };
    let mut head = format!(
        "HTTP/1.1 {} {reason}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nContent-Security-Policy: default-src 'self'\r\n",
        response.status,
        response.content_type,
        response.body.len(),
    );
    for (name, value) in response.headers {
        if value.bytes().any(|byte| byte.is_ascii_control()) {
            return;
        }
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    if stream.write_all(head.as_bytes()).is_ok() {
        let _ = stream.write_all(&response.body);
    }
}

fn parse(stream: &mut TcpStream) -> Option<FixtureRequest> {
    let authority = stream.local_addr().ok()?.to_string();
    let deadline = Instant::now() + Duration::from_secs(1);
    let mut raw = Vec::new();
    let mut chunk = [0; 2048];
    let end = loop {
        append(stream, deadline, &mut raw, &mut chunk)?;
        if let Some(offset) = raw.windows(4).position(|part| part == b"\r\n\r\n") {
            break offset;
        }
    };
    let mut lines = std::str::from_utf8(&raw[..end]).ok()?.split("\r\n");
    let mut first = lines.next()?.split_ascii_whitespace();
    let method = first.next()?.to_owned();
    let path = first.next()?.to_owned();
    if first.next()? != "HTTP/1.1" || first.next().is_some() || !path.starts_with('/') {
        return None;
    }
    let mut headers = BTreeMap::new();
    for line in lines {
        let (name, value) = line.split_once(':')?;
        if headers
            .insert(name.to_ascii_lowercase(), value.trim().to_owned())
            .is_some()
        {
            return None;
        }
    }
    if headers.get("host")? != &authority
        || headers.contains_key("transfer-encoding")
        || headers
            .get("origin")
            .is_some_and(|value| value != &format!("http://{authority}"))
    {
        return None;
    }
    let length = match headers.get("content-length") {
        Some(value) => value.parse::<usize>().ok()?,
        None => 0,
    };
    let start = end + 4;
    let total = start.checked_add(length)?;
    if total > MAX_REQUEST {
        return None;
    }
    while raw.len() < total {
        append(stream, deadline, &mut raw, &mut chunk)?;
    }
    if raw.len() != total {
        return None;
    }
    Some(FixtureRequest {
        method,
        path,
        headers,
        body: raw[start..total].to_vec(),
    })
}

fn append(
    stream: &mut TcpStream,
    deadline: Instant,
    raw: &mut Vec<u8>,
    chunk: &mut [u8],
) -> Option<()> {
    let remaining = deadline.checked_duration_since(Instant::now())?;
    stream
        .set_read_timeout(Some(remaining.max(Duration::from_millis(1))))
        .ok()?;
    let read = stream.read(chunk).ok()?;
    if read == 0 || raw.len() + read > MAX_REQUEST {
        return None;
    }
    raw.extend_from_slice(&chunk[..read]);
    Some(())
}
