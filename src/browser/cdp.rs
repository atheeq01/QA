use serde_json::Value;
use std::collections::{HashMap, VecDeque};
use std::io::ErrorKind;
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};
use tungstenite::client::client_with_config;
use tungstenite::http::Request;
use tungstenite::protocol::WebSocketConfig;
use tungstenite::{Error as WsError, Message, WebSocket};

const MAX_BUFFERED_EVENTS: usize = 512;
const MAX_BUFFERED_RESPONSES: usize = 64;
const MAX_CDP_MESSAGE_BYTES: usize = 4 * 1024 * 1024;
const MAX_CDP_FRAME_BYTES: usize = 1024 * 1024;
const WS_POLL_SLICE_MS: u64 = 50;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CdpEvent {
    pub method: String,
    pub params: Value,
}

#[derive(Debug)]
pub struct CdpClient {
    ws: WebSocket<TcpStream>,
    next_id: u64,
    events: VecDeque<CdpEvent>,
    pending_responses: HashMap<u64, Result<Value, String>>,
}

/// Validates that a CDP WebSocket URL is strictly a loopback `ws://127.0.0.1:<port>/devtools/...` endpoint.
pub fn validate_loopback_ws_url(ws_url: &str) -> Result<(SocketAddr, String), String> {
    let rest = ws_url
        .strip_prefix("ws://")
        .ok_or_else(|| format!("rejected non-ws CDP endpoint '{ws_url}'"))?;

    let (authority, path) = rest
        .split_once('/')
        .ok_or_else(|| format!("malformed CDP endpoint '{ws_url}': missing path"))?;

    let (host, port_str) = authority
        .split_once(':')
        .ok_or_else(|| format!("malformed CDP endpoint '{ws_url}': missing port"))?;

    if host != "127.0.0.1" {
        return Err(format!(
            "rejected non-loopback CDP host '{host}'; only 127.0.0.1 is allowed"
        ));
    }

    if port_str.is_empty() || !port_str.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("invalid CDP port '{port_str}' in '{ws_url}'"));
    }

    let port: u16 = port_str
        .parse()
        .map_err(|_| format!("invalid CDP port '{port_str}' in '{ws_url}'"))?;
    if port == 0 {
        return Err("rejected CDP port 0".to_string());
    }

    let full_path = format!("/{path}");
    if !full_path.starts_with("/devtools/") {
        return Err(format!(
            "rejected unexpected CDP path '{full_path}'; expected /devtools/..."
        ));
    }

    let addr: SocketAddr = format!("127.0.0.1:{port}")
        .parse()
        .map_err(|err| format!("invalid CDP socket address: {err}"))?;

    Ok((addr, full_path))
}

impl CdpClient {
    pub(crate) fn dispatch_left_click(
        &mut self,
        x: f64,
        y: f64,
        deadline: Instant,
    ) -> Result<(), String> {
        for (event, buttons) in [("mousePressed", 1), ("mouseReleased", 0)] {
            self.send_command(
                "Input.dispatchMouseEvent",
                serde_json::json!({
                    "type": event, "x": x, "y": y, "button": "left",
                    "buttons": buttons, "clickCount": 1
                }),
                deadline,
            )?;
        }
        Ok(())
    }

    /// Connects to a validated loopback CDP WebSocket endpoint within the given timeout.
    pub fn connect(ws_url: &str, timeout: Duration) -> Result<Self, String> {
        let (addr, _path) = validate_loopback_ws_url(ws_url)?;
        let deadline = Instant::now() + timeout;

        let stream = TcpStream::connect_timeout(&addr, timeout)
            .map_err(|err| format!("failed to connect to CDP TCP endpoint {addr}: {err}"))?;
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err("timed out before CDP WebSocket handshake".to_string());
        }
        let _ = stream.set_read_timeout(Some(remaining));
        let _ = stream.set_write_timeout(Some(remaining));

        let request = Request::builder()
            .uri(ws_url)
            .header("Host", addr.to_string())
            .header("Connection", "Upgrade")
            .header("Upgrade", "websocket")
            .header("Sec-WebSocket-Version", "13")
            .header(
                "Sec-WebSocket-Key",
                tungstenite::handshake::client::generate_key(),
            )
            .body(())
            .map_err(|err| format!("failed to build CDP handshake request: {err}"))?;

        let config = WebSocketConfig::default()
            .max_message_size(Some(MAX_CDP_MESSAGE_BYTES))
            .max_frame_size(Some(MAX_CDP_FRAME_BYTES));

        let (ws, _response) = client_with_config(request, stream, Some(config))
            .map_err(|err| format!("CDP WebSocket handshake failed: {err}"))?;

        Ok(Self {
            ws,
            next_id: 1,
            events: VecDeque::new(),
            pending_responses: HashMap::new(),
        })
    }

    /// Sends a CDP command with monotonic ID correlation and waits until `deadline` for its matching response.
    pub fn send_command(
        &mut self,
        method: &str,
        params: Value,
        deadline: Instant,
    ) -> Result<Value, String> {
        let id = self.next_id;
        self.next_id += 1;

        let payload = serde_json::json!({
            "id": id,
            "method": method,
            "params": params,
        });
        let text = payload.to_string();

        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(format!("timed out before sending CDP command '{method}'"));
        }
        let _ = self.ws.get_ref().set_write_timeout(Some(remaining));
        self.ws
            .send(Message::text(text))
            .map_err(|err| format!("failed to send CDP command '{method}': {err}"))?;

        loop {
            if let Some(res) = self.pending_responses.remove(&id) {
                return res;
            }

            let now = Instant::now();
            if now >= deadline {
                return Err(format!(
                    "timed out waiting for CDP response to '{method}' (id={id})"
                ));
            }
            let slice = deadline
                .saturating_duration_since(now)
                .min(Duration::from_millis(WS_POLL_SLICE_MS));
            self.read_one_message(slice)?;
        }
    }

    /// Waits for a buffered or incoming CDP event matching `expected_method` before `deadline`.
    pub fn wait_for_event(
        &mut self,
        expected_method: &str,
        deadline: Instant,
    ) -> Result<CdpEvent, String> {
        loop {
            if let Some(pos) = self.events.iter().position(|e| e.method == expected_method)
                && let Some(event) = self.events.remove(pos)
            {
                return Ok(event);
            }

            let now = Instant::now();
            if now >= deadline {
                return Err(format!(
                    "timed out waiting for CDP event '{expected_method}'"
                ));
            }
            let slice = deadline
                .saturating_duration_since(now)
                .min(Duration::from_millis(WS_POLL_SLICE_MS));
            self.read_one_message(slice)?;
        }
    }

    /// Drains any buffered or immediately incoming CDP events within `poll_timeout`.
    pub fn drain_events(&mut self, poll_timeout: Duration) -> Vec<CdpEvent> {
        let deadline = Instant::now() + poll_timeout;
        while Instant::now() < deadline {
            let slice = deadline
                .saturating_duration_since(Instant::now())
                .min(Duration::from_millis(20));
            if self.read_one_message(slice).is_err() || self.events.len() >= MAX_BUFFERED_EVENTS {
                break;
            }
        }
        self.events.drain(..).collect()
    }

    /// Closes the WebSocket connection cleanly (best-effort).
    pub fn close(&mut self) {
        let _ = self
            .ws
            .get_ref()
            .set_write_timeout(Some(Duration::from_millis(200)));
        let _ = self.ws.close(None);
    }

    fn read_one_message(&mut self, timeout: Duration) -> Result<(), String> {
        let _ = self.ws.get_ref().set_read_timeout(Some(timeout));
        match self.ws.read() {
            Ok(Message::Text(text)) => {
                self.handle_text_message(text.as_str())?;
                Ok(())
            }
            Ok(Message::Ping(payload)) => {
                let _ = self.ws.send(Message::Pong(payload));
                Ok(())
            }
            Ok(Message::Pong(_)) | Ok(Message::Binary(_)) | Ok(Message::Frame(_)) => Ok(()),
            Ok(Message::Close(_)) => Err("CDP WebSocket closed by browser target".to_string()),
            Err(WsError::Io(ref io_err))
                if matches!(io_err.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
            {
                Ok(())
            }
            Err(err) => Err(format!("CDP WebSocket read error: {err}")),
        }
    }

    fn handle_text_message(&mut self, raw: &str) -> Result<(), String> {
        let val: Value = serde_json::from_str(raw)
            .map_err(|err| format!("malformed JSON from CDP target: {err}"))?;

        if let Some(msg_id) = val.get("id").and_then(|v| v.as_u64()) {
            let outcome = if let Some(err_obj) = val.get("error") {
                Err(format!("CDP protocol error: {err_obj}"))
            } else {
                Ok(val.get("result").cloned().unwrap_or(Value::Null))
            };
            if self.pending_responses.len() >= MAX_BUFFERED_RESPONSES
                && let Some(&oldest_key) = self.pending_responses.keys().next()
            {
                self.pending_responses.remove(&oldest_key);
            }
            self.pending_responses.insert(msg_id, outcome);
            return Ok(());
        }

        if let Some(method) = val.get("method").and_then(|v| v.as_str()) {
            let params = val.get("params").cloned().unwrap_or(Value::Null);
            if self.events.len() >= MAX_BUFFERED_EVENTS {
                self.events.pop_front();
            }
            self.events.push_back(CdpEvent {
                method: method.to_string(),
                params,
            });
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread;
    use tungstenite::accept;

    #[test]
    fn rejects_non_loopback_and_malformed_ws_urls() {
        assert!(validate_loopback_ws_url("ws://127.0.0.1:9222/devtools/page/ABC").is_ok());
        assert!(validate_loopback_ws_url("ws://localhost:9222/devtools/page/ABC").is_err());
        assert!(validate_loopback_ws_url("ws://192.168.1.10:9222/devtools/page/ABC").is_err());
        assert!(validate_loopback_ws_url("wss://127.0.0.1:9222/devtools/page/ABC").is_err());
        assert!(validate_loopback_ws_url("http://127.0.0.1:9222/devtools/page/ABC").is_err());
        assert!(validate_loopback_ws_url("ws://127.0.0.1:0/devtools/page/ABC").is_err());
        assert!(validate_loopback_ws_url("ws://127.0.0.1:+9222/devtools/page/ABC").is_err());
        assert!(validate_loopback_ws_url("ws://127.0.0.1:9222/not-devtools").is_err());
    }

    #[test]
    fn correlates_command_ids_and_buffers_events() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock CDP server");
        let port = listener.local_addr().unwrap().port();
        let ws_url = format!("ws://127.0.0.1:{port}/devtools/page/MOCK1");

        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().expect("accept ws client");
            let mut ws = accept(stream).expect("accept ws handshake");

            let msg1 = ws.read().expect("read cmd 1");
            let v1: Value = serde_json::from_str(msg1.to_text().unwrap()).unwrap();
            let id1 = v1["id"].as_u64().unwrap();
            assert_eq!(v1["method"], "Page.enable");

            // Send an event BEFORE the command response to verify correlation.
            ws.send(Message::text(
                r#"{"method":"Page.loadEventFired","params":{"timestamp":42.5}}"#,
            ))
            .unwrap();
            ws.send(Message::text(format!(r#"{{"id":{id1},"result":{{}}}}"#)))
                .unwrap();

            let msg2 = ws.read().expect("read cmd 2");
            let v2: Value = serde_json::from_str(msg2.to_text().unwrap()).unwrap();
            let id2 = v2["id"].as_u64().unwrap();
            assert_eq!(id2, id1 + 1);
            ws.send(Message::text(format!(
                r#"{{"id":{id2},"error":{{"code":-32000,"message":"simulated"}}}}"#
            )))
            .unwrap();
        });

        let mut client = CdpClient::connect(&ws_url, Duration::from_secs(2)).expect("connect");
        let deadline = Instant::now() + Duration::from_secs(2);
        let res = client
            .send_command("Page.enable", serde_json::json!({}), deadline)
            .expect("Page.enable ok");
        assert_eq!(res, serde_json::json!({}));

        let ev = client
            .wait_for_event("Page.loadEventFired", deadline)
            .expect("buffered event");
        assert_eq!(ev.params["timestamp"], 42.5);

        let err = client
            .send_command("DOM.badMethod", serde_json::json!({}), deadline)
            .expect_err("should return CDP error");
        assert!(err.contains("CDP protocol error"));

        client.close();
        server.join().expect("server thread");
    }

    #[test]
    fn times_out_when_target_does_not_respond() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock CDP server");
        let port = listener.local_addr().unwrap().port();
        let ws_url = format!("ws://127.0.0.1:{port}/devtools/page/HANG");

        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().expect("accept ws client");
            let mut ws = accept(stream).expect("accept ws handshake");
            let _ = ws.read();
            thread::sleep(Duration::from_millis(500));
        });

        let mut client = CdpClient::connect(&ws_url, Duration::from_secs(2)).expect("connect");
        let err = client
            .send_command(
                "Page.enable",
                serde_json::json!({}),
                Instant::now() + Duration::from_millis(200),
            )
            .expect_err("must time out");
        assert!(err.contains("timed out"));

        client.close();
        server.join().expect("server thread");
    }

    #[test]
    fn rejects_oversized_cdp_message() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock CDP server");
        let port = listener.local_addr().unwrap().port();
        let ws_url = format!("ws://127.0.0.1:{port}/devtools/page/BIG");

        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().expect("accept ws client");
            let mut ws = accept(stream).expect("accept ws handshake");
            let _ = ws.read();
            let oversized = "x".repeat(MAX_CDP_FRAME_BYTES + 1024);
            let _ = ws.send(Message::text(oversized));
        });

        let mut client = CdpClient::connect(&ws_url, Duration::from_secs(2)).expect("connect");
        let err = client
            .send_command(
                "Page.enable",
                serde_json::json!({}),
                Instant::now() + Duration::from_secs(2),
            )
            .expect_err("oversized CDP message must be rejected");
        assert!(err.contains("CDP WebSocket read error"));

        client.close();
        server.join().expect("server thread");
    }
}
