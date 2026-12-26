use super::config::{MAX_AI_RESPONSE_BYTES, ValidatedEndpoint};
use crate::run_progress::RunProgress;
use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};

#[derive(Debug)]
pub(crate) enum HttpTransportError {
    Timeout(String),
    Cancelled(String),
    Io(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum HttpEndpoint {
    LoopbackHttp {
        addr: SocketAddr,
        host_header: String,
        path: String,
    },
    Https {
        host: String,
        port: u16,
        path: String,
    },
}

pub(crate) fn post_json(
    endpoint: &HttpEndpoint,
    extra_headers: &[(&str, &str)],
    body: &[u8],
    timeout: Duration,
) -> Result<(u16, String), HttpTransportError> {
    post_json_with_progress(endpoint, extra_headers, body, timeout, None)
}

pub(crate) fn post_json_with_progress(
    endpoint: &HttpEndpoint,
    extra_headers: &[(&str, &str)],
    body: &[u8],
    timeout: Duration,
    progress: Option<&RunProgress>,
) -> Result<(u16, String), HttpTransportError> {
    let (status, _, body) =
        post_json_with_retry_after(endpoint, extra_headers, body, timeout, progress)?;
    Ok((status, body))
}

pub(crate) fn post_json_with_retry_after(
    endpoint: &HttpEndpoint,
    extra_headers: &[(&str, &str)],
    body: &[u8],
    timeout: Duration,
    progress: Option<&RunProgress>,
) -> Result<(u16, Option<u64>, String), HttpTransportError> {
    if let Some(p) = progress {
        if p.is_cancelled() {
            return Err(HttpTransportError::Cancelled("Request stopped.".into()));
        }
        if p.remaining().is_some_and(|r| r.is_zero()) {
            return Err(HttpTransportError::Timeout(
                "HTTP timeout budget exhausted".to_string(),
            ));
        }
    }
    match endpoint {
        HttpEndpoint::LoopbackHttp {
            addr,
            host_header,
            path,
        } => loopback_http_post_full(
            *addr,
            host_header,
            path,
            extra_headers,
            body,
            timeout,
            progress,
        ),
        HttpEndpoint::Https { host, port, path } => {
            let effective = progress
                .and_then(RunProgress::remaining)
                .map_or(timeout, |r| timeout.min(r));
            win_https_post_full(host, *port, path, extra_headers, body, effective)
        }
    }
}

pub(crate) fn get_https_json(
    host: &str,
    path: &str,
    headers: &[(&str, &str)],
    timeout: Duration,
) -> Result<(u16, String), HttpTransportError> {
    win_https_request(host, 443, path, headers, None, timeout)
}

pub(super) fn dispatch_gemini_post(
    endpoint: &ValidatedEndpoint,
    model: &str,
    api_key: &str,
    body: &[u8],
    timeout: Duration,
) -> Result<(u16, String), HttpTransportError> {
    let headers = [("x-goog-api-key", api_key)];
    match endpoint {
        ValidatedEndpoint::LoopbackHttp {
            addr,
            host_header,
            base_path,
        } => {
            let path = format!("{base_path}/models/{model}:generateContent");
            loopback_http_post(*addr, host_header, &path, &headers, body, timeout, None)
        }
        ValidatedEndpoint::GeminiCloudHttps {
            host,
            port,
            base_path,
        } => {
            let path = format!("{base_path}/models/{model}:generateContent");
            win_https_post(host, *port, &path, &headers, body, timeout)
        }
    }
}

fn loopback_http_post(
    addr: SocketAddr,
    host_header: &str,
    path: &str,
    extra_headers: &[(&str, &str)],
    body: &[u8],
    timeout: Duration,
    progress: Option<&RunProgress>,
) -> Result<(u16, String), HttpTransportError> {
    let (status, _, resp_body) = loopback_http_post_full(
        addr,
        host_header,
        path,
        extra_headers,
        body,
        timeout,
        progress,
    )?;
    Ok((status, resp_body))
}

fn loopback_http_post_full(
    addr: SocketAddr,
    host_header: &str,
    path: &str,
    extra_headers: &[(&str, &str)],
    body: &[u8],
    timeout: Duration,
    progress: Option<&RunProgress>,
) -> Result<(u16, Option<u64>, String), HttpTransportError> {
    let effective_timeout = progress
        .and_then(RunProgress::remaining)
        .map_or(timeout, |r| timeout.min(r));
    if effective_timeout.is_zero() {
        return Err(HttpTransportError::Timeout(
            "HTTP timeout budget exhausted".to_string(),
        ));
    }
    let deadline = Instant::now() + effective_timeout;
    let mut stream = TcpStream::connect_timeout(&addr, effective_timeout)
        .map_err(|e| classify_io_err("connect", e))?;
    let _ = stream.set_write_timeout(Some(effective_timeout));

    if path.chars().any(char::is_control) {
        return Err(HttpTransportError::Io(
            "request path contains control characters".to_string(),
        ));
    }
    for (k, v) in extra_headers {
        if k.chars().any(char::is_control) || v.chars().any(char::is_control) {
            return Err(HttpTransportError::Io(
                "HTTP header contains control characters".to_string(),
            ));
        }
    }
    let mut head = format!(
        "POST {path} HTTP/1.1\r\nHost: {host_header}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    for (k, v) in extra_headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");
    stream
        .write_all(head.as_bytes())
        .map_err(|e| classify_io_err("write headers", e))?;
    stream
        .write_all(body)
        .map_err(|e| classify_io_err("write body", e))?;
    stream.flush().map_err(|e| classify_io_err("flush", e))?;

    let mut raw = Vec::new();
    let mut chunk = [0u8; 4096];
    let mut expected_total: Option<usize> = None;
    loop {
        if progress.is_some_and(RunProgress::is_cancelled) {
            return Err(HttpTransportError::Cancelled("Request stopped.".into()));
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero()
            || progress
                .and_then(RunProgress::remaining)
                .is_some_and(|r| r.is_zero())
        {
            return Err(HttpTransportError::Timeout(
                "HTTP timeout budget exhausted".to_string(),
            ));
        }
        let _ = stream.set_read_timeout(Some(remaining.min(Duration::from_millis(50))));
        if raw.len() > MAX_AI_RESPONSE_BYTES {
            return Err(HttpTransportError::Io(
                "HTTP response exceeded MAX_AI_RESPONSE_BYTES".to_string(),
            ));
        }
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                raw.extend_from_slice(&chunk[..n]);
                if expected_total.is_none()
                    && let Some(sep) = raw.windows(4).position(|w| w == b"\r\n\r\n")
                {
                    let head_str = String::from_utf8_lossy(&raw[..sep]);
                    if let Some(cl) = head_str.lines().find_map(|line| {
                        let (k, v) = line.split_once(':')?;
                        if k.trim().eq_ignore_ascii_case("content-length") {
                            v.trim().parse::<usize>().ok()
                        } else {
                            None
                        }
                    }) {
                        if cl > MAX_AI_RESPONSE_BYTES {
                            return Err(HttpTransportError::Io(
                                "HTTP Content-Length exceeded MAX_AI_RESPONSE_BYTES".to_string(),
                            ));
                        }
                        expected_total = Some(sep + 4 + cl);
                    }
                }
                if let Some(total) = expected_total
                    && raw.len() >= total
                {
                    raw.truncate(total);
                    break;
                }
            }
            Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => {
                continue;
            }
            Err(e) => return Err(classify_io_err("read response", e)),
        }
    }

    let Some(sep) = raw.windows(4).position(|w| w == b"\r\n\r\n") else {
        return Err(HttpTransportError::Io(
            "malformed HTTP response missing header separator".to_string(),
        ));
    };
    let head_str = String::from_utf8_lossy(&raw[..sep]);
    let status_line = head_str.lines().next().unwrap_or("");
    let status_code = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| HttpTransportError::Io("invalid HTTP status line".to_string()))?;
    let retry_after = head_str.lines().find_map(|line| {
        let (k, v) = line.split_once(':')?;
        if k.trim().eq_ignore_ascii_case("retry-after") {
            v.trim().parse::<u64>().ok()
        } else {
            None
        }
    });

    let resp_body = String::from_utf8_lossy(&raw[(sep + 4)..]).into_owned();
    Ok((status_code, retry_after, resp_body))
}

fn classify_io_err(stage: &str, err: std::io::Error) -> HttpTransportError {
    if matches!(err.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) {
        HttpTransportError::Timeout(format!("HTTP {stage} timed out"))
    } else {
        HttpTransportError::Io(format!("HTTP {stage} failed: {err}"))
    }
}

fn win_https_post(
    host: &str,
    port: u16,
    path: &str,
    extra_headers: &[(&str, &str)],
    body: &[u8],
    timeout: Duration,
) -> Result<(u16, String), HttpTransportError> {
    let (status, _, body) = win_https_post_full(host, port, path, extra_headers, body, timeout)?;
    Ok((status, body))
}

fn win_https_post_full(
    host: &str,
    port: u16,
    path: &str,
    extra_headers: &[(&str, &str)],
    body: &[u8],
    timeout: Duration,
) -> Result<(u16, Option<u64>, String), HttpTransportError> {
    win_https_request_full(host, port, path, extra_headers, Some(body), timeout)
}

#[cfg(windows)]
fn win_https_request(
    host: &str,
    port: u16,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
    timeout: Duration,
) -> Result<(u16, String), HttpTransportError> {
    let (status, _, resp) = win_http::https_request(host, port, path, headers, body, timeout)?;
    Ok((status, resp))
}

#[cfg(windows)]
fn win_https_request_full(
    host: &str,
    port: u16,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
    timeout: Duration,
) -> Result<(u16, Option<u64>, String), HttpTransportError> {
    win_http::https_request(host, port, path, headers, body, timeout)
}

#[cfg(not(windows))]
fn win_https_request_full(
    _host: &str,
    _port: u16,
    _path: &str,
    _extra_headers: &[(&str, &str)],
    _body: Option<&[u8]>,
    _timeout: Duration,
) -> Result<(u16, Option<u64>, String), HttpTransportError> {
    Err(HttpTransportError::Io(
        "cloud HTTPS transport is implemented via WinHTTP on Windows hosts only".to_string(),
    ))
}

#[cfg(not(windows))]
fn win_https_request(
    _host: &str,
    _port: u16,
    _path: &str,
    _extra_headers: &[(&str, &str)],
    _body: Option<&[u8]>,
    _timeout: Duration,
) -> Result<(u16, String), HttpTransportError> {
    Err(HttpTransportError::Io(
        "cloud HTTPS transport is implemented via WinHTTP on Windows hosts only".to_string(),
    ))
}

#[cfg(windows)]
mod win_http {
    use super::{HttpTransportError, MAX_AI_RESPONSE_BYTES};
    use std::ffi::c_void;
    use std::ptr;
    use std::time::Duration;

    const WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY: u32 = 4;
    const WINHTTP_FLAG_SECURE: u32 = 0x0080_0000;
    const WINHTTP_QUERY_STATUS_CODE: u32 = 19;
    const WINHTTP_QUERY_RETRY_AFTER: u32 = 38;
    const WINHTTP_QUERY_FLAG_NUMBER: u32 = 0x2000_0000;
    const WINHTTP_OPTION_REDIRECT_POLICY: u32 = 88;
    const WINHTTP_OPTION_REDIRECT_POLICY_NEVER: u32 = 0;
    const ERROR_WINHTTP_TIMEOUT: u32 = 12002;

    #[link(name = "winhttp")]
    unsafe extern "system" {
        fn WinHttpOpen(
            psz_agent_w: *const u16,
            dw_access_type: u32,
            psz_proxy_w: *const u16,
            psz_proxy_bypass_w: *const u16,
            dw_flags: u32,
        ) -> *mut c_void;
        fn WinHttpSetTimeouts(
            h_internet: *mut c_void,
            n_resolve_timeout: i32,
            n_connect_timeout: i32,
            n_send_timeout: i32,
            n_receive_timeout: i32,
        ) -> i32;
        fn WinHttpConnect(
            h_session: *mut c_void,
            pswz_server_name: *const u16,
            n_server_port: u16,
            dw_reserved: u32,
        ) -> *mut c_void;
        fn WinHttpOpenRequest(
            h_connect: *mut c_void,
            pwsz_verb: *const u16,
            pwsz_object_name: *const u16,
            pwsz_version: *const u16,
            pwsz_referrer: *const u16,
            ppwsz_accept_types: *const *const u16,
            dw_flags: u32,
        ) -> *mut c_void;
        fn WinHttpSendRequest(
            h_request: *mut c_void,
            lpsz_headers: *const u16,
            dw_headers_length: u32,
            lp_optional: *const c_void,
            dw_optional_length: u32,
            dw_total_length: u32,
            dw_context: usize,
        ) -> i32;
        fn WinHttpSetOption(
            h_internet: *mut c_void,
            dw_option: u32,
            lp_buffer: *const c_void,
            dw_buffer_length: u32,
        ) -> i32;
        fn WinHttpReceiveResponse(h_request: *mut c_void, lp_reserved: *mut c_void) -> i32;
        fn WinHttpQueryHeaders(
            h_request: *mut c_void,
            dw_info_level: u32,
            pwsz_name: *const u16,
            lp_buffer: *mut c_void,
            lpdw_buffer_length: *mut u32,
            lpdw_index: *mut u32,
        ) -> i32;
        fn WinHttpReadData(
            h_request: *mut c_void,
            lp_buffer: *mut c_void,
            dw_number_of_bytes_to_read: u32,
            lpdw_number_of_bytes_read: *mut u32,
        ) -> i32;
        fn WinHttpCloseHandle(h_internet: *mut c_void) -> i32;
    }

    unsafe extern "system" {
        fn GetLastError() -> u32;
    }

    struct WinHttpHandle(*mut c_void);
    impl Drop for WinHttpHandle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = WinHttpCloseHandle(self.0);
                }
            }
        }
    }

    fn to_wide_null(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn last_winhttp_err(stage: &str) -> HttpTransportError {
        let code = unsafe { GetLastError() };
        if code == ERROR_WINHTTP_TIMEOUT {
            HttpTransportError::Timeout(format!("WinHTTP {stage} timed out (code={code})"))
        } else {
            HttpTransportError::Io(format!("WinHTTP {stage} failed (code={code})"))
        }
    }

    pub fn https_request(
        host: &str,
        port: u16,
        path: &str,
        extra_headers: &[(&str, &str)],
        body: Option<&[u8]>,
        timeout: Duration,
    ) -> Result<(u16, Option<u64>, String), HttpTransportError> {
        if path.chars().any(char::is_control) {
            return Err(HttpTransportError::Io(
                "request path contains control characters".to_string(),
            ));
        }
        for (k, v) in extra_headers {
            if k.chars().any(char::is_control) || v.chars().any(char::is_control) {
                return Err(HttpTransportError::Io(
                    "HTTP header contains control characters".to_string(),
                ));
            }
        }
        let deadline = std::time::Instant::now() + timeout;
        let timeout_ms = timeout.as_millis().clamp(100, 120_000) as i32;
        let agent_w = to_wide_null("qa-forge/0.1");
        let host_w = to_wide_null(host);
        let verb_w = to_wide_null(if body.is_some() { "POST" } else { "GET" });
        let path_w = to_wide_null(path);
        let mut headers_str = String::from("Content-Type: application/json\r\n");
        for (k, v) in extra_headers {
            headers_str.push_str(&format!("{k}: {v}\r\n"));
        }
        let headers_w: Vec<u16> = headers_str.encode_utf16().collect();

        let session_raw = unsafe {
            WinHttpOpen(
                agent_w.as_ptr(),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                ptr::null(),
                ptr::null(),
                0,
            )
        };
        if session_raw.is_null() {
            return Err(last_winhttp_err("open session"));
        }
        let session = WinHttpHandle(session_raw);

        let ok_timeout = unsafe {
            WinHttpSetTimeouts(session.0, timeout_ms, timeout_ms, timeout_ms, timeout_ms)
        };
        if ok_timeout == 0 {
            return Err(last_winhttp_err("set timeouts"));
        }

        let connect_raw = unsafe { WinHttpConnect(session.0, host_w.as_ptr(), port, 0) };
        if connect_raw.is_null() {
            return Err(last_winhttp_err("connect"));
        }
        let connect = WinHttpHandle(connect_raw);

        let req_raw = unsafe {
            WinHttpOpenRequest(
                connect.0,
                verb_w.as_ptr(),
                path_w.as_ptr(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                WINHTTP_FLAG_SECURE,
            )
        };
        if req_raw.is_null() {
            return Err(last_winhttp_err("open request"));
        }
        let req = WinHttpHandle(req_raw);
        let redirect_policy = WINHTTP_OPTION_REDIRECT_POLICY_NEVER;
        if unsafe {
            WinHttpSetOption(
                req.0,
                WINHTTP_OPTION_REDIRECT_POLICY,
                (&raw const redirect_policy).cast(),
                size_of::<u32>() as u32,
            )
        } == 0
        {
            return Err(last_winhttp_err("disable redirects"));
        }

        let body_len = u32::try_from(body.map_or(0, <[u8]>::len))
            .map_err(|_| HttpTransportError::Io("request body too large".to_string()))?;
        let sent = unsafe {
            WinHttpSendRequest(
                req.0,
                headers_w.as_ptr(),
                headers_w.len() as u32,
                body.map_or(ptr::null(), |bytes| bytes.as_ptr().cast()),
                body_len,
                body_len,
                0,
            )
        };
        if sent == 0 {
            return Err(last_winhttp_err("send request"));
        }

        let received = unsafe { WinHttpReceiveResponse(req.0, ptr::null_mut()) };
        if received == 0 {
            return Err(last_winhttp_err("receive response"));
        }

        let mut status_code: u32 = 0;
        let mut status_len = std::mem::size_of::<u32>() as u32;
        let queried = unsafe {
            WinHttpQueryHeaders(
                req.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                ptr::null(),
                (&mut status_code as *mut u32) as *mut c_void,
                &mut status_len,
                ptr::null_mut(),
            )
        };
        if queried == 0 {
            return Err(last_winhttp_err("query status code"));
        }

        let mut retry_after_num: u32 = 0;
        let mut retry_after_len = std::mem::size_of::<u32>() as u32;
        let retry_after = unsafe {
            let ok = WinHttpQueryHeaders(
                req.0,
                WINHTTP_QUERY_RETRY_AFTER | WINHTTP_QUERY_FLAG_NUMBER,
                ptr::null(),
                (&mut retry_after_num as *mut u32) as *mut c_void,
                &mut retry_after_len,
                ptr::null_mut(),
            );
            (ok != 0).then_some(u64::from(retry_after_num))
        };

        let mut out = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            if std::time::Instant::now() >= deadline {
                return Err(HttpTransportError::Timeout(
                    "HTTPS response read exceeded overall deadline".to_string(),
                ));
            }
            let mut n_read: u32 = 0;
            let ok = unsafe {
                WinHttpReadData(
                    req.0,
                    buf.as_mut_ptr() as *mut c_void,
                    buf.len() as u32,
                    &mut n_read,
                )
            };
            if ok == 0 {
                return Err(last_winhttp_err("read response body"));
            }
            if n_read == 0 {
                break;
            }
            if out.len() + (n_read as usize) > MAX_AI_RESPONSE_BYTES {
                return Err(HttpTransportError::Io(
                    "HTTPS response exceeded MAX_AI_RESPONSE_BYTES".to_string(),
                ));
            }
            out.extend_from_slice(&buf[..(n_read as usize)]);
        }

        Ok((
            status_code as u16,
            retry_after,
            String::from_utf8_lossy(&out).into_owned(),
        ))
    }
}
