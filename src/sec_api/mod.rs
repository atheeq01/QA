pub mod audit_repo;
pub mod hurl;
pub mod load;
pub mod probes;

pub use audit_repo::{
    GitSecretFinding, GitSecretScanReport, LockfileAuditFinding, LockfileAuditReport,
    audit_repo_lockfiles, redact_secret_token, scan_git_history_secrets,
};
pub use hurl::{HurlAssertionResult, HurlRunReport, HurlStepResult, run_hurl_suite};
pub use load::{SmokeLoadReport, run_smoke_load};
pub use probes::{
    SecurityFinding, SecurityProbeReport, audit_http_security_headers, run_security_probes,
};

use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
use std::time::{Duration, Instant};

pub const LOOPBACK_ONLY_ERR: &str =
    "security/API probes only allow loopback http://127.0.0.1 or localhost targets";
pub const MAX_LOOPBACK_TIMEOUT_MS: u64 = 5_000;
pub const MAX_LOOPBACK_RESPONSE_BYTES: usize = 256 * 1024;
pub const MAX_LOOPBACK_REQUEST_BODY_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum HttpMethod {
    Get,
    Post,
    Put,
    Delete,
}

impl HttpMethod {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim() {
            "GET" => Ok(Self::Get),
            "POST" => Ok(Self::Post),
            "PUT" => Ok(Self::Put),
            "DELETE" => Ok(Self::Delete),
            other => Err(format!(
                "unsupported HTTP method '{other}'; expected GET, POST, PUT, or DELETE"
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Delete => "DELETE",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoopbackTarget {
    pub host: String,
    pub port: u16,
    pub path_and_query: String,
}

impl LoopbackTarget {
    pub fn origin(&self) -> String {
        format!("http://{}:{}", self.host, self.port)
    }

    pub fn full_url(&self) -> String {
        format!("http://{}:{}{}", self.host, self.port, self.path_and_query)
    }

    fn candidate_socket_addrs(&self) -> Result<Vec<SocketAddr>, String> {
        if self.port == 0 {
            return Err(LOOPBACK_ONLY_ERR.to_string());
        }
        match self.host.as_str() {
            "127.0.0.1" => Ok(vec![SocketAddr::new(
                IpAddr::V4(Ipv4Addr::LOCALHOST),
                self.port,
            )]),
            "[::1]" => Ok(vec![SocketAddr::new(
                IpAddr::V6(Ipv6Addr::LOCALHOST),
                self.port,
            )]),
            h if h.eq_ignore_ascii_case("localhost") => Ok(vec![
                SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), self.port),
                SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), self.port),
            ]),
            _ => Err(LOOPBACK_ONLY_ERR.to_string()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoopbackHttpRequest {
    pub method: HttpMethod,
    pub target: LoopbackTarget,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub timeout_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoopbackHttpResponse {
    pub status: u16,
    pub reason: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub duration_ms: u64,
    pub truncated: bool,
}

impl LoopbackHttpResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn body_text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

/// Strictly validates that `raw_url` targets `http://127.0.0.1:<port>[...]`,
/// `http://localhost:<port>[...]`, or `http://[::1]:<port>[...]`.
/// Any external host, HTTPS URL, userinfo credentials, or port 0 fails closed immediately.
pub fn parse_loopback_base_url(raw_url: &str) -> Result<LoopbackTarget, String> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty()
        || trimmed
            .bytes()
            .any(|b| b.is_ascii_control() || b == b' ' || b == b'\\')
    {
        return Err(LOOPBACK_ONLY_ERR.to_string());
    }

    let Some(after_scheme) = trimmed.strip_prefix("http://") else {
        return Err(LOOPBACK_ONLY_ERR.to_string());
    };

    // Reject fragments or userinfo (`user:pass@host`) unconditionally.
    if after_scheme.contains('#') {
        return Err(LOOPBACK_ONLY_ERR.to_string());
    }

    let authority_end = after_scheme.find(['/', '?']).unwrap_or(after_scheme.len());
    let authority = &after_scheme[..authority_end];
    let remainder = &after_scheme[authority_end..];

    if authority.is_empty() || authority.contains('@') {
        return Err(LOOPBACK_ONLY_ERR.to_string());
    }

    let (host, port_str) = if let Some(rest) = authority.strip_prefix("[::1]:") {
        ("[::1]".to_string(), rest)
    } else if let Some((h, p)) = authority.split_once(':') {
        if h == "127.0.0.1" {
            ("127.0.0.1".to_string(), p)
        } else if h.eq_ignore_ascii_case("localhost") {
            ("localhost".to_string(), p)
        } else {
            return Err(LOOPBACK_ONLY_ERR.to_string());
        }
    } else {
        return Err(LOOPBACK_ONLY_ERR.to_string());
    };

    if port_str.is_empty() || !port_str.bytes().all(|b| b.is_ascii_digit()) {
        return Err(LOOPBACK_ONLY_ERR.to_string());
    }
    let port: u16 = port_str
        .parse::<u16>()
        .map_err(|_| LOOPBACK_ONLY_ERR.to_string())?;
    if port == 0 {
        return Err(LOOPBACK_ONLY_ERR.to_string());
    }

    let path_and_query = if remainder.is_empty() {
        "/".to_string()
    } else if remainder.starts_with('?') {
        format!("/{remainder}")
    } else {
        remainder.to_string()
    };

    Ok(LoopbackTarget {
        host,
        port,
        path_and_query,
    })
}

/// Resolves either a relative path (`/api/items?x=1`) against `base` or validates a full loopback URL.
pub fn resolve_loopback_target(
    base: &LoopbackTarget,
    path_or_url: &str,
) -> Result<LoopbackTarget, String> {
    let trimmed = path_or_url.trim();
    if trimmed.is_empty() {
        return Ok(base.clone());
    }
    if trimmed.contains("://") || trimmed.starts_with("//") {
        return parse_loopback_base_url(trimmed);
    }
    if trimmed
        .bytes()
        .any(|b| b.is_ascii_control() || b == b' ' || b == b'#')
    {
        return Err(
            "invalid HTTP request path: control characters, spaces, and fragments are disallowed"
                .to_string(),
        );
    }

    // Re-verify base itself is loopback before deriving any target.
    let _ = base.candidate_socket_addrs()?;

    let path_and_query = if trimmed.starts_with('/') {
        trimmed.to_string()
    } else if trimmed.starts_with('?') {
        let base_path = base
            .path_and_query
            .split_once('?')
            .map(|(p, _)| p)
            .unwrap_or(base.path_and_query.as_str());
        format!("{base_path}{trimmed}")
    } else {
        let base_prefix = base
            .path_and_query
            .split_once('?')
            .map(|(p, _)| p)
            .unwrap_or(base.path_and_query.as_str())
            .trim_end_matches('/');
        format!("{base_prefix}/{trimmed}")
    };

    Ok(LoopbackTarget {
        host: base.host.clone(),
        port: base.port,
        path_and_query,
    })
}

/// Sends a single bounded HTTP/1.1 request over raw `TcpStream` strictly to a loopback socket.
/// Enforces `timeout <= 5s`, `response <= 256 KiB`, `Connection: close`, and zero redirect following.
pub fn send_loopback_request(req: &LoopbackHttpRequest) -> Result<LoopbackHttpResponse, String> {
    let addrs = req.target.candidate_socket_addrs()?;
    if req.body.len() > MAX_LOOPBACK_REQUEST_BODY_BYTES {
        return Err(format!(
            "request body ({} bytes) exceeds 256 KiB limit",
            req.body.len()
        ));
    }
    if req.target.path_and_query.is_empty()
        || !req.target.path_and_query.starts_with('/')
        || req
            .target
            .path_and_query
            .bytes()
            .any(|b| b.is_ascii_control() || b == b' ')
    {
        return Err("invalid HTTP request target path".to_string());
    }

    for (k, v) in &req.headers {
        if k.trim().is_empty()
            || k.bytes()
                .any(|b| b.is_ascii_control() || b == b':' || b == b' ')
            || v.bytes().any(|b| b == b'\r' || b == b'\n')
        {
            return Err(format!("invalid HTTP header '{k}'"));
        }
    }

    let timeout = Duration::from_millis(req.timeout_ms.clamp(50, MAX_LOOPBACK_TIMEOUT_MS));
    let started = Instant::now();
    let deadline = started + timeout;

    let mut last_connect_err = None;
    let mut connected_stream = None;
    for addr in addrs {
        if !addr.ip().is_loopback() {
            return Err(LOOPBACK_ONLY_ERR.to_string());
        }
        let rem = deadline.saturating_duration_since(Instant::now());
        if rem.is_zero() {
            return Err("loopback HTTP connect timed out".to_string());
        }
        match TcpStream::connect_timeout(&addr, rem) {
            Ok(s) => {
                connected_stream = Some(s);
                break;
            }
            Err(err) => last_connect_err = Some(err),
        }
    }

    let mut stream = connected_stream.ok_or_else(|| match last_connect_err {
        Some(err) => format!(
            "failed connecting to loopback target {}:{}: {err}",
            req.target.host, req.target.port
        ),
        None => LOOPBACK_ONLY_ERR.to_string(),
    })?;

    let io_timeout = deadline
        .saturating_duration_since(Instant::now())
        .max(Duration::from_millis(25));
    let _ = stream.set_write_timeout(Some(io_timeout));
    let _ = stream.set_read_timeout(Some(io_timeout));

    let mut wire = Vec::with_capacity(256 + req.body.len());
    write!(
        &mut wire,
        "{} {} HTTP/1.1\r\nHost: {}:{}\r\nConnection: close\r\nAccept-Encoding: identity\r\nUser-Agent: qa-forge-sec-api/0.1\r\n",
        req.method.as_str(),
        req.target.path_and_query,
        req.target.host,
        req.target.port
    )
    .map_err(|e| format!("formatting HTTP request line: {e}"))?;

    let mut has_content_length = false;
    for (k, v) in &req.headers {
        if k.eq_ignore_ascii_case("host")
            || k.eq_ignore_ascii_case("connection")
            || k.eq_ignore_ascii_case("accept-encoding")
        {
            continue;
        }
        if k.eq_ignore_ascii_case("content-length") {
            has_content_length = true;
        }
        write!(&mut wire, "{}: {}\r\n", k.trim(), v.trim())
            .map_err(|e| format!("formatting HTTP header: {e}"))?;
    }

    if !has_content_length
        && (!req.body.is_empty() || matches!(req.method, HttpMethod::Post | HttpMethod::Put))
    {
        write!(&mut wire, "Content-Length: {}\r\n", req.body.len())
            .map_err(|e| format!("formatting Content-Length: {e}"))?;
    }
    wire.extend_from_slice(b"\r\n");
    wire.extend_from_slice(&req.body);

    stream
        .write_all(&wire)
        .map_err(|err| format!("writing HTTP request failed: {err}"))?;
    let _ = stream.flush();

    let mut raw = Vec::new();
    let mut chunk = [0_u8; 4096];
    let mut truncated = false;
    let mut expected_end: Option<usize> = None;

    loop {
        let rem = deadline.saturating_duration_since(Instant::now());
        if rem.is_zero() {
            return Err("loopback HTTP response read timed out".to_string());
        }
        let _ = stream.set_read_timeout(Some(rem));
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                let space = MAX_LOOPBACK_RESPONSE_BYTES.saturating_sub(raw.len());
                if n > space {
                    raw.extend_from_slice(&chunk[..space]);
                    truncated = true;
                    break;
                }
                raw.extend_from_slice(&chunk[..n]);

                if expected_end.is_none()
                    && let Some((hdr_end, sep_len)) = find_header_end(&raw)
                    && let Some(cl) = parse_content_length_bytes(&raw[..hdr_end])
                {
                    expected_end = Some(hdr_end + sep_len + cl);
                }

                if let Some(total_needed) = expected_end
                    && raw.len() >= total_needed
                {
                    raw.truncate(total_needed.min(MAX_LOOPBACK_RESPONSE_BYTES));
                    break;
                }
            }
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                return Err(format!("loopback HTTP read timed out: {err}"));
            }
            Err(err) => {
                if !raw.is_empty() {
                    break;
                }
                return Err(format!("reading loopback HTTP response failed: {err}"));
            }
        }
    }

    let duration_ms = started.elapsed().as_millis() as u64;
    parse_raw_http_response(&raw, duration_ms, truncated)
}

fn find_header_end(buf: &[u8]) -> Option<(usize, usize)> {
    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
        return Some((pos, 4));
    }
    buf.windows(2)
        .position(|w| w == b"\n\n")
        .map(|pos| (pos, 2))
}

fn parse_content_length_bytes(header_bytes: &[u8]) -> Option<usize> {
    let text = String::from_utf8_lossy(header_bytes);
    for line in text.lines().skip(1) {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        if k.trim().eq_ignore_ascii_case("content-length") {
            return v.trim().parse::<usize>().ok();
        }
    }
    None
}

fn parse_raw_http_response(
    raw: &[u8],
    duration_ms: u64,
    truncated: bool,
) -> Result<LoopbackHttpResponse, String> {
    if raw.is_empty() {
        return Err("empty HTTP response from loopback server".to_string());
    }
    let Some((hdr_end, sep_len)) = find_header_end(raw) else {
        return Err("malformed HTTP response: missing header terminator".to_string());
    };

    let head_str = String::from_utf8_lossy(&raw[..hdr_end]);
    let mut lines = head_str.lines();
    let status_line = lines
        .next()
        .ok_or_else(|| "missing HTTP status line".to_string())?;
    let mut parts = status_line.splitn(3, ' ');
    let proto = parts.next().unwrap_or("");
    if !proto.starts_with("HTTP/1.") {
        return Err(format!("unsupported HTTP protocol version '{proto}'"));
    }
    let status: u16 = parts
        .next()
        .ok_or_else(|| "missing HTTP status code".to_string())?
        .parse()
        .map_err(|_| "invalid HTTP status code".to_string())?;
    let reason = parts.next().unwrap_or("").trim().to_string();

    let mut headers = Vec::new();
    let mut is_chunked = false;
    for line in lines {
        let trimmed = line.trim_end_matches('\r');
        if trimmed.is_empty() {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            let name = k.trim().to_string();
            let val = v.trim().to_string();
            if name.eq_ignore_ascii_case("transfer-encoding")
                && val.to_ascii_lowercase().contains("chunked")
            {
                is_chunked = true;
            }
            headers.push((name, val));
        }
    }

    let raw_body = &raw[hdr_end + sep_len..];
    let body = if is_chunked && !truncated {
        decode_chunked_body(raw_body)
    } else {
        raw_body.to_vec()
    };

    Ok(LoopbackHttpResponse {
        status,
        reason,
        headers,
        body,
        duration_ms,
        truncated,
    })
}

fn decode_chunked_body(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut cursor = 0usize;
    while cursor < raw.len() {
        let rest = &raw[cursor..];
        let Some(line_end) = rest.windows(2).position(|w| w == b"\r\n") else {
            out.extend_from_slice(rest);
            break;
        };
        let size_line = String::from_utf8_lossy(&rest[..line_end]);
        let hex_part = size_line.split(';').next().unwrap_or("").trim();
        let Ok(chunk_len) = usize::from_str_radix(hex_part, 16) else {
            out.extend_from_slice(rest);
            break;
        };
        cursor += line_end + 2;
        if chunk_len == 0 {
            break;
        }
        let available = raw.len().saturating_sub(cursor);
        let take_n = chunk_len.min(available);
        out.extend_from_slice(&raw[cursor..cursor + take_n]);
        cursor += take_n;
        if cursor + 2 <= raw.len() && &raw[cursor..cursor + 2] == b"\r\n" {
            cursor += 2;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::net::TcpListener;
    use std::process::Command;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread;

    fn spawn_mock_loopback_server() -> (String, Arc<AtomicBool>, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral loopback");
        let port = listener.local_addr().expect("local addr").port();
        listener
            .set_nonblocking(true)
            .expect("set nonblocking listener");
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);

        let handle = thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(12);
            while !stop_bg.load(Ordering::Relaxed) && Instant::now() < deadline {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        // Winsock can carry the listener's nonblocking mode into accepted sockets.
                        stream
                            .set_nonblocking(false)
                            .expect("set blocking connection");
                        let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                        let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
                        let mut buf = [0_u8; 4096];
                        let mut received = 0;
                        let request = loop {
                            match stream.read(&mut buf[received..]) {
                                Ok(0) | Err(_) => break None,
                                Ok(n) => received += n,
                            }
                            if let Some((header_end, separator_len)) =
                                find_header_end(&buf[..received])
                            {
                                let body_len =
                                    parse_content_length_bytes(&buf[..header_end]).unwrap_or(0);
                                let request_len =
                                    (header_end + separator_len).saturating_add(body_len);
                                if received >= request_len {
                                    break Some(&buf[..request_len]);
                                }
                            }
                            if received == buf.len() {
                                break None;
                            }
                        };
                        let Some(request) = request else {
                            continue;
                        };
                        let req_text = String::from_utf8_lossy(request);
                        let first_line = req_text.lines().next().unwrap_or("");
                        let mut parts = first_line.split_whitespace();
                        let method = parts.next().unwrap_or("GET");
                        let path = parts.next().unwrap_or("/");
                        let has_evil_origin = req_text.lines().any(|l| {
                            l.to_ascii_lowercase()
                                .starts_with("origin: https://evil.example")
                        });

                        let resp = if method == "POST" && path == "/api/login" {
                            let body = r#"{"ok":true,"token":"tok_local_123"}"#;
                            format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nX-Session: sess-42\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                body.len(),
                                body
                            )
                        } else if path == "/api/profile?token=tok_local_123" {
                            let body = r#"{"ok":true,"user":"alice"}"#;
                            format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                body.len(),
                                body
                            )
                        } else if path == "/health" {
                            let body = r#"{"ok":true}"#;
                            format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                body.len(),
                                body
                            )
                        } else if path == "/.git/HEAD" {
                            let body = "ref: refs/heads/main\n";
                            format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                body.len(),
                                body
                            )
                        } else if path.contains("<qaforge-xss-canary>") {
                            let body = "<html><body>Echo: <qaforge-xss-canary></body></html>";
                            format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                body.len(),
                                body
                            )
                        } else if path.contains("id=1'") {
                            let body = "SQLITE_ERROR: near \"1\": syntax error at or near input";
                            format!(
                                "HTTP/1.1 500 Internal Server Error\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                body.len(),
                                body
                            )
                        } else {
                            let cors = if has_evil_origin {
                                "Access-Control-Allow-Origin: https://evil.example\r\n"
                            } else {
                                ""
                            };
                            let body = "<html><body>Hello local fixture</body></html>";
                            format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n{cors}Content-Length: {}\r\nConnection: close\r\n\r\n{}",
                                body.len(),
                                body
                            )
                        };
                        let _ = stream.write_all(resp.as_bytes());
                        let _ = stream.flush();
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        (format!("http://127.0.0.1:{port}"), stop, handle)
    }

    #[test]
    fn rejects_non_loopback_and_malformed_targets() {
        for bad in [
            "https://example.com",
            "http://example.com:8080",
            "http://192.168.1.10:3000",
            "https://127.0.0.1:8443",
            "http://127.0.0.1:0",
            "http://user:pass@127.0.0.1:8080",
            "http://127.0.0.1",
        ] {
            let err = parse_loopback_base_url(bad).expect_err("must reject non-loopback");
            assert_eq!(err, LOOPBACK_ONLY_ERR, "unexpected error for {bad}");
        }

        assert!(parse_loopback_base_url("http://127.0.0.1:4173/").is_ok());
        assert!(parse_loopback_base_url("http://localhost:3000/api").is_ok());
        assert!(parse_loopback_base_url("http://[::1]:8080/health").is_ok());
    }

    #[test]
    fn runs_header_audit_hurl_chain_and_smoke_load_against_ephemeral_loopback() {
        let (base_url, stop, handle) = spawn_mock_loopback_server();

        // 1. Response-header baseline
        let probe_report = audit_http_security_headers(&base_url).expect("header baseline");
        assert_eq!(probe_report.verdict, "WARN");
        assert_eq!(probe_report.probes_executed, 1);
        assert!(
            probe_report
                .findings
                .iter()
                .any(|f| f.category == "headers")
        );

        // 2. 2-step chained Hurl suite with [Captures] + [Asserts]
        let hurl_script = r#"
POST /api/login
Content-Type: application/json
{"username":"alice"}
HTTP 200
[Captures]
auth_token: jsonpath $.token
sess_id: header X-Session
[Asserts]
status == 200
jsonpath "$.ok" == true
header "Content-Type" contains "json"

GET /api/profile?token={{auth_token}}
X-Trace-Session: {{sess_id}}
HTTP 200
[Asserts]
status == 200
body contains "alice"
body not_contains "password"
duration_ms < 2000
"#;
        let hurl_report = run_hurl_suite(&base_url, hurl_script).expect("hurl ok");
        assert!(hurl_report.passed, "hurl report: {hurl_report:?}");
        assert_eq!(hurl_report.total_steps, 2);
        assert_eq!(hurl_report.passed_steps, 2);
        assert_eq!(
            hurl_report.steps[0]
                .captures
                .get("auth_token")
                .map(String::as_str),
            Some("tok_local_123")
        );

        // 3. Bounded smoke load (1s, 2 VUs)
        let load_url = format!("{base_url}/health");
        let load_report = run_smoke_load(&load_url, 2, 1, 2_000).expect("smoke load ok");
        assert!(load_report.total_requests > 0);
        assert_eq!(load_report.failed, 0, "smoke load report: {load_report:?}");
        assert!(load_report.budget_passed);

        stop.store(true, Ordering::Relaxed);
        let _ = handle.join();
    }

    #[test]
    fn scans_git_secrets_with_redaction_and_audits_lockfiles() {
        let temp_repo = std::env::temp_dir().join(format!(
            "qa_forge_sec_audit_{}_{}",
            std::process::id(),
            crate::runtime::epoch_ms_now()
        ));
        fs::create_dir_all(&temp_repo).expect("create temp repo");

        let run_git = |args: &[&str]| {
            let mut cmd = Command::new("git");
            crate::runtime::apply_sanitized_env(&mut cmd);
            cmd.current_dir(&temp_repo).args(args);
            let out = cmd.output().expect("git output");
            assert!(
                out.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            );
        };

        run_git(&["init"]);
        run_git(&["config", "user.email", "qa@example.local"]);
        run_git(&["config", "user.name", "QA Tester"]);

        // Construct synthetic token dynamically so source scanners never flag test literals.
        let fake_aws = format!("AKIA{}", "IOSFODNN7EXAMPLE");
        let fake_ghp = format!("ghp_{}", "1234567890abcdefghijklmnopqrstuv");
        fs::write(
            temp_repo.join("config.txt"),
            format!("aws_key={fake_aws}\ngithub={fake_ghp}\n"),
        )
        .expect("write config");
        fs::write(
            temp_repo.join("Cargo.lock"),
            r#"version = 3

[[package]]
name = "playwright"
version = "0.1.0"
source = "git+https://github.com/example/playwright.git"
"#,
        )
        .expect("write Cargo.lock");

        run_git(&["add", "."]);
        run_git(&["commit", "-m", "synthetic test commit"]);

        let secret_report = scan_git_history_secrets(&temp_repo, 5).expect("secret scan ok");
        assert!(!secret_report.findings.is_empty());
        let serialized = serde_json::to_string(&secret_report).expect("serialize");
        assert!(!serialized.contains(&fake_aws), "plaintext AWS key leaked!");
        assert!(
            !serialized.contains(&fake_ghp),
            "plaintext GitHub key leaked!"
        );
        assert!(serialized.contains("[REDACTED]"));

        let lock_report = audit_repo_lockfiles(&temp_repo).expect("lockfile audit ok");
        assert!(!lock_report.passed);
        assert_eq!(lock_report.cargo_packages, 1);
        assert!(
            lock_report
                .findings
                .iter()
                .any(|f| f.kind == "forbidden_dependency")
        );
        assert!(
            lock_report
                .findings
                .iter()
                .any(|f| f.kind == "unpinned_git_source")
        );

        let _ = fs::remove_dir_all(&temp_repo);
    }
}
