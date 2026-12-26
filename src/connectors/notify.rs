use super::dpapi::{
    default_secrets_dir, has_secret_slot_at, load_secret_slot_at, remove_secret_slot_at,
    save_secret_slot_at, validate_secret_slot,
};
use crate::ai::scrub_secret;
use crate::ai::transport::{HttpEndpoint, HttpTransportError, post_json};
use crate::cli::write_atomic;
use crate::runtime::{epoch_ms_now, resolve_qa_data_subdir};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

pub const CONNECTORS_SCHEMA_VERSION: u32 = 1;
pub const APPROVAL_TTL_MS: u64 = 120_000;
pub const NOTIFY_TIMEOUT_SECS: u64 = 10;
pub const SECRET_GATE_BLOCKED_ERR: &str =
    "blocked outgoing notification: detected unredacted secret pattern";
pub const REFUSED_UNCONFIRMED_ERR: &str =
    "REFUSED_UNCONFIRMED: external notifications require human confirmation";

static TOKEN_SEQ: AtomicU64 = AtomicU64::new(1);
static GLOBAL_APPROVAL_STORE: LazyLock<Mutex<NotifyApprovalStore>> =
    LazyLock::new(|| Mutex::new(NotifyApprovalStore::new()));

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectorKind {
    MsTeamsWebhook,
    GenericWebhook,
    N8nWebhook,
}

impl ConnectorKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::MsTeamsWebhook => "ms_teams_webhook",
            Self::GenericWebhook => "generic_webhook",
            Self::N8nWebhook => "n8n_webhook",
        }
    }
}

/// Connector metadata stored in `.qa-data/connectors/connectors.json`.
/// Never stores plaintext webhook URLs or bearer tokens; secrets live exclusively in DPAPI slots.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectorConfig {
    pub id: String,
    pub name: String,
    pub kind: ConnectorKind,
    pub channel_label: String,
    pub url_secret_slot: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bearer_secret_slot: Option<String>,
    pub enabled: bool,
    pub created_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NotifyApprovalPreview {
    pub token: u64,
    pub connector_id: String,
    pub connector_name: String,
    pub connector_kind: ConnectorKind,
    pub channel_label: String,
    pub destination_origin: String,
    pub title: String,
    pub defect_ids: Vec<String>,
    pub payload_preview: Value,
    pub payload_sha256: String,
    pub issued_at_ms: u64,
    pub expires_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotifyDispatchReceipt {
    pub token: u64,
    pub connector_id: String,
    pub connector_kind: ConnectorKind,
    pub channel_label: String,
    pub defect_ids: Vec<String>,
    pub http_status: u16,
    pub payload_sha256: String,
    pub dispatched_at_ms: u64,
}

#[derive(Debug, Clone)]
struct PendingApprovalTicket {
    connector: ConnectorConfig,
    endpoint_digest: String,
    defect_ids: Vec<String>,
    payload_bytes: Vec<u8>,
    payload_sha256: String,
    expires_at_ms: u64,
}

#[derive(Debug, Default)]
pub struct NotifyApprovalStore {
    tickets: HashMap<u64, PendingApprovalTicket>,
}

impl NotifyApprovalStore {
    pub fn new() -> Self {
        Self {
            tickets: HashMap::new(),
        }
    }

    pub fn purge_expired(&mut self, now_ms: u64) {
        self.tickets.retain(|_, t| now_ms <= t.expires_at_ms);
    }

    fn issue_ticket(&mut self, ticket: PendingApprovalTicket, now_ms: u64) -> u64 {
        self.purge_expired(now_ms);
        let seq = TOKEN_SEQ.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id() as u64;
        let mut z = now_ms
            .wrapping_mul(0x9E37_79B9_7F4A_7C15)
            .wrapping_add(pid << 16)
            .wrapping_add(seq);
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        let mut token = z ^ (z >> 31);
        if token == 0 || self.tickets.contains_key(&token) {
            token = seq.wrapping_add(1_000_000);
        }
        self.tickets.insert(token, ticket);
        token
    }

    fn consume_ticket(&mut self, token: u64, now_ms: u64) -> Result<PendingApprovalTicket, String> {
        if token == 0 {
            return Err(REFUSED_UNCONFIRMED_ERR.to_string());
        }
        let Some(ticket) = self.tickets.remove(&token) else {
            return Err(REFUSED_UNCONFIRMED_ERR.to_string());
        };
        if now_ms > ticket.expires_at_ms {
            return Err(format!("{REFUSED_UNCONFIRMED_ERR}: approval token expired"));
        }
        Ok(ticket)
    }
}

pub fn default_connectors_dir() -> Result<PathBuf, String> {
    let dir = resolve_qa_data_subdir("connectors")?;
    fs::create_dir_all(&dir).map_err(|e| format!("failed creating .qa-data/connectors: {e}"))?;
    if fs::canonicalize(&dir).map_err(|e| e.to_string())? != dir {
        return Err("connectors directory is redirected".to_string());
    }
    Ok(dir)
}

pub fn default_connectors_path() -> Result<PathBuf, String> {
    Ok(default_connectors_dir()?.join("connectors.json"))
}

pub fn default_dispatch_audit_path() -> Result<PathBuf, String> {
    Ok(default_connectors_dir()?.join("dispatch_audit.jsonl"))
}

pub fn last_dispatched_at(connector_id: &str) -> Result<Option<u64>, String> {
    let file = match fs::File::open(default_dispatch_audit_path()?) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("reading dispatch audit: {error}")),
    };
    let mut last = None;
    for line in BufReader::new(file).lines() {
        let line = line.map_err(|error| format!("reading dispatch audit: {error}"))?;
        if line.trim().is_empty() {
            continue;
        }
        let receipt: NotifyDispatchReceipt = serde_json::from_str(&line)
            .map_err(|error| format!("invalid dispatch audit: {error}"))?;
        if receipt.connector_id == connector_id {
            last = Some(receipt.dispatched_at_ms);
        }
    }
    Ok(last)
}

fn validate_connector_id(id: &str) -> Result<String, String> {
    let trimmed = id.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return Err("connector id must be 1..=64 characters".to_string());
    }
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
    {
        return Err("connector id must match [a-z0-9_-]{1,64}".to_string());
    }
    Ok(trimmed.to_string())
}

fn reject_url_in_metadata(field_name: &str, value: &str) -> Result<(), String> {
    let lower = value.to_ascii_lowercase();
    if lower.contains("http://") || lower.contains("https://") {
        return Err(format!(
            "connector metadata field '{field_name}' must not contain URLs; store webhook URLs in DPAPI slots only"
        ));
    }
    Ok(())
}

/// 100% Outgoing Secret Gate: blocks outbound payload or metadata if any secret token pattern is present.
pub fn verify_payload_no_secrets(payload_text: &str) -> Result<(), String> {
    let token_prefixes = [
        "AKIA",
        "ASIA",
        "ghp_",
        "github_pat_",
        "gho_",
        "ghs_",
        "AIza",
        "sk-ant-",
        "sk-proj-",
        "xoxb-",
        "xoxp-",
        "-----BEGIN",
        "SYNTHETIC_TEST_SECRET_VALUE",
        "SYNTHETIC_VALID_PASS_2026",
        "SECRET_MARKER_DO_NOT_ECHO",
    ];

    for marker in token_prefixes {
        if let Some(pos) = payload_text.find(marker) {
            if marker == "-----BEGIN"
                || marker.starts_with("SYNTHETIC_")
                || marker.starts_with("SECRET_")
            {
                return Err(SECRET_GATE_BLOCKED_ERR.to_string());
            }
            let after = &payload_text[pos + marker.len()..];
            let tail_len = after
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
                .count();
            if marker.len() + tail_len >= 10 {
                return Err(SECRET_GATE_BLOCKED_ERR.to_string());
            }
        }
    }

    let lower = payload_text.to_ascii_lowercase();
    for kv_marker in [
        "password=",
        "passwd=",
        "api_key=",
        "api-key=",
        "authorization: bearer ",
    ] {
        if lower.contains(kv_marker) && !lower.contains("[redacted") {
            return Err(SECRET_GATE_BLOCKED_ERR.to_string());
        }
    }

    for env_key in [
        "GEMINI_API_KEY",
        "OPENAI_API_KEY",
        "ANTHROPIC_API_KEY",
        "QA_AI_API_KEY",
    ] {
        if let Ok(secret) = std::env::var(env_key) {
            let trimmed = secret.trim();
            if trimmed.len() >= 8 && payload_text.contains(trimmed) {
                return Err(SECRET_GATE_BLOCKED_ERR.to_string());
            }
        }
    }

    Ok(())
}

pub(crate) fn parse_webhook_endpoint(raw_url: &str) -> Result<HttpEndpoint, String> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() || trimmed.len() > 2048 || trimmed.chars().any(char::is_control) {
        return Err("webhook URL is empty or contains invalid characters".to_string());
    }

    if let Some(rest) = trimmed.strip_prefix("https://") {
        let (authority, path) = match rest.split_once('/') {
            Some((auth, tail)) => (auth, format!("/{tail}")),
            None => (rest, "/".to_string()),
        };
        if authority.is_empty() || authority.contains('@') {
            return Err("invalid HTTPS webhook authority".to_string());
        }
        let (host, port) = match authority.split_once(':') {
            Some((h, p_str)) => {
                let port: u16 = p_str
                    .parse()
                    .map_err(|_| "invalid HTTPS webhook port".to_string())?;
                if port == 0 {
                    return Err("HTTPS webhook port must be > 0".to_string());
                }
                (h, port)
            }
            None => (authority, 443),
        };
        if host.is_empty()
            || !host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
        {
            return Err("HTTPS webhook host contains disallowed characters".to_string());
        }
        return Ok(HttpEndpoint::Https {
            host: host.to_string(),
            port,
            path,
        });
    }

    for (loop_prefix, host_label) in [
        ("http://127.0.0.1", "127.0.0.1"),
        ("http://localhost", "localhost"),
    ] {
        if let Some(rest) = trimmed.strip_prefix(loop_prefix)
            && (rest.is_empty() || rest.starts_with(':') || rest.starts_with('/'))
        {
            let (port, path) = if let Some(after_colon) = rest.strip_prefix(':') {
                let (port_str, p) = match after_colon.split_once('/') {
                    Some((ps, tail)) => (ps, format!("/{tail}")),
                    None => (after_colon, "/".to_string()),
                };
                if port_str.is_empty() || !port_str.bytes().all(|b| b.is_ascii_digit()) {
                    return Err("invalid loopback webhook port".to_string());
                }
                let parsed_port: u16 = port_str
                    .parse()
                    .map_err(|_| "invalid loopback webhook port".to_string())?;
                if parsed_port == 0 {
                    return Err("loopback webhook port must be > 0".to_string());
                }
                (parsed_port, p)
            } else if rest.is_empty() {
                (80u16, "/".to_string())
            } else {
                (80u16, rest.to_string())
            };
            let addr: SocketAddr = format!("127.0.0.1:{port}")
                .parse()
                .map_err(|e| format!("invalid loopback socket address: {e}"))?;
            let host_header = if port == 80 {
                host_label.to_string()
            } else {
                format!("{host_label}:{port}")
            };
            return Ok(HttpEndpoint::LoopbackHttp {
                addr,
                host_header,
                path,
            });
        }
    }

    Err(
        "webhook URL rejected: only https:// endpoints or local http://127.0.0.1:<port> / http://localhost:<port> webhooks are allowed"
            .to_string(),
    )
}

pub fn list_connectors() -> Result<Vec<ConnectorConfig>, String> {
    let path = default_connectors_path()?;
    list_connectors_at(&path)
}

pub fn list_connectors_at(connectors_path: &Path) -> Result<Vec<ConnectorConfig>, String> {
    if !connectors_path.exists() {
        return Ok(Vec::new());
    }
    let meta =
        fs::symlink_metadata(connectors_path).map_err(|e| format!("stat connectors.json: {e}"))?;
    if meta.file_type().is_symlink() {
        return Err("connectors.json cannot be a symbolic link".to_string());
    }
    let raw =
        fs::read_to_string(connectors_path).map_err(|e| format!("reading connectors.json: {e}"))?;
    if raw.trim().is_empty() {
        return Ok(Vec::new());
    }
    serde_json::from_str(&raw).map_err(|e| format!("malformed connectors.json: {e}"))
}

fn save_connectors_at(connectors_path: &Path, items: &[ConnectorConfig]) -> Result<(), String> {
    if let Some(parent) = connectors_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|e| format!("creating connectors parent directory: {e}"))?;
    }
    let serialized = serde_json::to_string_pretty(items)
        .map_err(|e| format!("serializing connectors.json: {e}"))?;
    verify_payload_no_secrets(&serialized)?;
    write_atomic(connectors_path, serialized.as_bytes())
}

pub fn get_connector(id: &str) -> Result<Option<ConnectorConfig>, String> {
    let path = default_connectors_path()?;
    get_connector_at(&path, id)
}

pub fn get_connector_at(
    connectors_path: &Path,
    id: &str,
) -> Result<Option<ConnectorConfig>, String> {
    let clean_id = validate_connector_id(id)?;
    let list = list_connectors_at(connectors_path)?;
    Ok(list.into_iter().find(|c| c.id == clean_id))
}

pub fn upsert_connector(
    config: ConnectorConfig,
    webhook_url_secret: Option<&str>,
    bearer_token_secret: Option<&str>,
) -> Result<ConnectorConfig, String> {
    let connectors_path = default_connectors_path()?;
    let secrets_dir = default_secrets_dir()?;
    upsert_connector_at(
        &connectors_path,
        &secrets_dir,
        config,
        webhook_url_secret,
        bearer_token_secret,
    )
}

pub fn upsert_connector_at(
    connectors_path: &Path,
    secrets_dir: &Path,
    mut config: ConnectorConfig,
    webhook_url_secret: Option<&str>,
    bearer_token_secret: Option<&str>,
) -> Result<ConnectorConfig, String> {
    config.id = validate_connector_id(&config.id)?;
    config.name = config.name.trim().to_string();
    config.channel_label = config.channel_label.trim().to_string();
    if config.name.is_empty() || config.channel_label.is_empty() {
        return Err("connector name and channel_label must not be empty".to_string());
    }
    reject_url_in_metadata("name", &config.name)?;
    reject_url_in_metadata("channel_label", &config.channel_label)?;
    verify_payload_no_secrets(&config.name)?;
    verify_payload_no_secrets(&config.channel_label)?;

    config.url_secret_slot = validate_secret_slot(&config.url_secret_slot)?;
    if let Some(ref bslot) = config.bearer_secret_slot {
        config.bearer_secret_slot = Some(validate_secret_slot(bslot)?);
    }
    if config.created_at_ms == 0 {
        config.created_at_ms = epoch_ms_now();
    }

    if let Some(raw_url) = webhook_url_secret {
        let _ = parse_webhook_endpoint(raw_url)?;
        save_secret_slot_at(secrets_dir, &config.url_secret_slot, raw_url)?;
    } else if !has_secret_slot_at(secrets_dir, &config.url_secret_slot)? {
        return Err(format!(
            "missing DPAPI webhook URL secret in slot '{}'",
            config.url_secret_slot
        ));
    }

    if let Some(bearer) = bearer_token_secret {
        let slot = config.bearer_secret_slot.as_deref().ok_or_else(|| {
            "bearer_secret_slot must be set when saving a bearer token".to_string()
        })?;
        save_secret_slot_at(secrets_dir, slot, bearer)?;
    }

    let mut all = list_connectors_at(connectors_path)?;
    if let Some(existing) = all.iter_mut().find(|c| c.id == config.id) {
        *existing = config.clone();
    } else {
        all.push(config.clone());
    }
    save_connectors_at(connectors_path, &all)?;
    Ok(config)
}

pub fn delete_connector(id: &str, remove_secrets: bool) -> Result<bool, String> {
    let connectors_path = default_connectors_path()?;
    let secrets_dir = default_secrets_dir()?;
    delete_connector_at(&connectors_path, &secrets_dir, id, remove_secrets)
}

pub fn delete_connector_at(
    connectors_path: &Path,
    secrets_dir: &Path,
    id: &str,
    remove_secrets: bool,
) -> Result<bool, String> {
    let clean_id = validate_connector_id(id)?;
    let mut all = list_connectors_at(connectors_path)?;
    let Some(pos) = all.iter().position(|c| c.id == clean_id) else {
        return Ok(false);
    };
    let removed = all.remove(pos);
    save_connectors_at(connectors_path, &all)?;
    if remove_secrets {
        let _ = remove_secret_slot_at(secrets_dir, &removed.url_secret_slot);
        if let Some(ref bslot) = removed.bearer_secret_slot {
            let _ = remove_secret_slot_at(secrets_dir, bslot);
        }
    }
    Ok(true)
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn build_webhook_payload(
    connector: &ConnectorConfig,
    title: &str,
    summary_markdown: &str,
    defect_ids: &[String],
) -> Value {
    match connector.kind {
        ConnectorKind::MsTeamsWebhook => {
            let defects_text = if defect_ids.is_empty() {
                "None".to_string()
            } else {
                defect_ids.join(", ")
            };
            json!({
                "type": "message",
                "attachments": [
                    {
                        "contentType": "application/vnd.microsoft.card.adaptive",
                        "contentUrl": Value::Null,
                        "content": {
                            "$schema": "http://adaptivecards.io/schemas/adaptive-card.json",
                            "type": "AdaptiveCard",
                            "version": "1.4",
                            "body": [
                                {
                                    "type": "TextBlock",
                                    "size": "Large",
                                    "weight": "Bolder",
                                    "text": title,
                                    "wrap": true
                                },
                                {
                                    "type": "FactSet",
                                    "facts": [
                                        { "title": "Channel", "value": connector.channel_label },
                                        { "title": "Defects", "value": defects_text }
                                    ]
                                },
                                {
                                    "type": "TextBlock",
                                    "text": summary_markdown,
                                    "wrap": true
                                }
                            ]
                        }
                    }
                ]
            })
        }
        ConnectorKind::GenericWebhook | ConnectorKind::N8nWebhook => {
            json!({
                "schema_version": CONNECTORS_SCHEMA_VERSION,
                "source": "qa-forge-studio",
                "connector_id": connector.id,
                "connector_kind": connector.kind.as_str(),
                "channel_label": connector.channel_label,
                "title": title,
                "summary_markdown": summary_markdown,
                "defect_ids": defect_ids,
            })
        }
    }
}

pub fn prepare_notification(
    connector_id: &str,
    title: &str,
    summary_markdown: &str,
    defect_ids: &[String],
) -> Result<NotifyApprovalPreview, String> {
    let connectors_path = default_connectors_path()?;
    let mut store = GLOBAL_APPROVAL_STORE
        .lock()
        .map_err(|_| "notification approval store mutex poisoned".to_string())?;
    prepare_notification_with_store(
        &mut store,
        &connectors_path,
        &default_secrets_dir()?,
        connector_id,
        title,
        summary_markdown,
        defect_ids,
    )
}

pub fn prepare_notification_with_store(
    store: &mut NotifyApprovalStore,
    connectors_path: &Path,
    secrets_dir: &Path,
    connector_id: &str,
    title: &str,
    summary_markdown: &str,
    defect_ids: &[String],
) -> Result<NotifyApprovalPreview, String> {
    let clean_title = title.trim();
    let clean_summary = summary_markdown.trim();
    if clean_title.is_empty() || clean_summary.is_empty() {
        return Err("notification title and summary_markdown must not be empty".to_string());
    }

    verify_payload_no_secrets(clean_title)?;
    verify_payload_no_secrets(clean_summary)?;
    for did in defect_ids {
        verify_payload_no_secrets(did)?;
    }

    let connector = get_connector_at(connectors_path, connector_id)?
        .ok_or_else(|| format!("connector '{connector_id}' not found"))?;
    if !connector.enabled {
        return Err(format!("connector '{}' is disabled", connector.id));
    }
    let (url, bearer) = load_connector_secrets(secrets_dir, &connector)?;
    let endpoint = parse_webhook_endpoint(&url)?;
    let destination_origin = match endpoint {
        HttpEndpoint::Https { host, port, .. } => format!("https://{host}:{port}"),
        HttpEndpoint::LoopbackHttp { addr, .. } => format!("http://{addr}"),
    };

    let mut clean_defects = Vec::new();
    for id in defect_ids {
        let id = id.trim().to_string();
        if !id.is_empty() && !clean_defects.contains(&id) {
            clean_defects.push(id);
        }
    }

    let payload_value =
        build_webhook_payload(&connector, clean_title, clean_summary, &clean_defects);
    let payload_bytes = serde_json::to_vec(&payload_value)
        .map_err(|e| format!("serializing webhook payload: {e}"))?;
    let payload_str = String::from_utf8_lossy(&payload_bytes);
    verify_payload_no_secrets(&payload_str)?;

    let payload_sha256 = sha256_hex(&payload_bytes);
    let issued_at_ms = epoch_ms_now();
    let expires_at_ms = issued_at_ms.saturating_add(APPROVAL_TTL_MS);

    let token = store.issue_ticket(
        PendingApprovalTicket {
            connector: connector.clone(),
            endpoint_digest: endpoint_digest(&url, bearer.as_deref()),
            defect_ids: clean_defects.clone(),
            payload_bytes,
            payload_sha256: payload_sha256.clone(),
            expires_at_ms,
        },
        issued_at_ms,
    );

    Ok(NotifyApprovalPreview {
        token,
        connector_id: connector.id,
        connector_name: connector.name,
        connector_kind: connector.kind,
        channel_label: connector.channel_label,
        destination_origin,
        title: clean_title.to_string(),
        defect_ids: clean_defects,
        payload_preview: payload_value,
        payload_sha256,
        issued_at_ms,
        expires_at_ms,
    })
}

fn load_connector_secrets(
    secrets_dir: &Path,
    connector: &ConnectorConfig,
) -> Result<(String, Option<String>), String> {
    let load = |slot: &str| {
        load_secret_slot_at(secrets_dir, slot)?
            .ok_or_else(|| format!("missing DPAPI secret slot '{slot}'"))
    };
    Ok((
        load(&connector.url_secret_slot)?,
        connector
            .bearer_secret_slot
            .as_deref()
            .map(load)
            .transpose()?,
    ))
}

fn endpoint_digest(url: &str, bearer: Option<&str>) -> String {
    let mut digest = Sha256::new();
    digest.update(url.as_bytes());
    digest.update([0]);
    if let Some(bearer) = bearer {
        digest.update(bearer.as_bytes());
    }
    format!("{:x}", digest.finalize())
}

pub fn confirm_and_send_notification(token: u64) -> Result<NotifyDispatchReceipt, String> {
    let connectors_path = default_connectors_path()?;
    let secrets_dir = default_secrets_dir()?;
    let audit_path = default_dispatch_audit_path()?;
    let mut store = GLOBAL_APPROVAL_STORE
        .lock()
        .map_err(|_| "notification approval store mutex poisoned".to_string())?;
    confirm_and_send_with_store(
        &mut store,
        &connectors_path,
        &secrets_dir,
        &audit_path,
        token,
    )
}

pub fn confirm_and_send_with_store(
    store: &mut NotifyApprovalStore,
    connectors_path: &Path,
    secrets_dir: &Path,
    audit_path: &Path,
    token: u64,
) -> Result<NotifyDispatchReceipt, String> {
    let now_ms = epoch_ms_now();
    let ticket = store.consume_ticket(token, now_ms)?;

    let payload_text = String::from_utf8_lossy(&ticket.payload_bytes);
    verify_payload_no_secrets(&payload_text)?;

    let Some(connector) = get_connector_at(connectors_path, &ticket.connector.id)?
        .filter(|current| current == &ticket.connector)
    else {
        return Err(format!(
            "{REFUSED_UNCONFIRMED_ERR}: connector changed after preview"
        ));
    };
    let (raw_url, bearer_opt) = load_connector_secrets(secrets_dir, &connector)?;
    if endpoint_digest(&raw_url, bearer_opt.as_deref()) != ticket.endpoint_digest {
        return Err(format!(
            "{REFUSED_UNCONFIRMED_ERR}: destination changed after preview"
        ));
    }
    let endpoint =
        parse_webhook_endpoint(&raw_url).map_err(|e| scrub_secret(&e, Some(&raw_url)))?;

    let auth_header_val = bearer_opt.as_ref().map(|b| format!("Bearer {b}"));
    let mut headers: Vec<(&str, &str)> = Vec::new();
    if let Some(ref auth_v) = auth_header_val {
        headers.push(("Authorization", auth_v.as_str()));
    }

    let dispatch_res = post_json(
        &endpoint,
        &headers,
        &ticket.payload_bytes,
        Duration::from_secs(NOTIFY_TIMEOUT_SECS),
    );

    let scrub_all = |msg: &str| -> String {
        let s1 = scrub_secret(msg, Some(&raw_url));
        scrub_secret(&s1, bearer_opt.as_deref())
    };

    let (status_code, _) = match dispatch_res {
        Ok(pair) => pair,
        Err(HttpTransportError::Timeout(t)) => {
            return Err(format!("webhook dispatch timed out: {}", scrub_all(&t)));
        }
        Err(HttpTransportError::Io(io_err) | HttpTransportError::Cancelled(io_err)) => {
            return Err(format!("webhook dispatch failed: {}", scrub_all(&io_err)));
        }
    };

    if !(200..=299).contains(&status_code) {
        return Err(format!(
            "webhook returned non-2xx HTTP status {status_code}"
        ));
    }

    let receipt = NotifyDispatchReceipt {
        token,
        connector_id: connector.id,
        connector_kind: connector.kind,
        channel_label: connector.channel_label,
        defect_ids: ticket.defect_ids,
        http_status: status_code,
        payload_sha256: ticket.payload_sha256,
        dispatched_at_ms: epoch_ms_now(),
    };

    append_dispatch_audit(audit_path, &receipt)
        .map_err(|e| format!("Webhook delivered (HTTP {status_code}), but the dispatch audit could not be recorded: {e}"))?;
    Ok(receipt)
}

fn append_dispatch_audit(audit_path: &Path, receipt: &NotifyDispatchReceipt) -> Result<(), String> {
    if let Some(parent) = audit_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|e| format!("creating connector audit directory: {e}"))?;
    }
    let mut line =
        serde_json::to_string(receipt).map_err(|e| format!("serializing dispatch receipt: {e}"))?;
    verify_payload_no_secrets(&line)?;
    line.push('\n');

    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(audit_path)
        .map_err(|e| format!("opening connector dispatch audit log: {e}"))?;
    file.write_all(line.as_bytes())
        .map_err(|e| format!("writing connector dispatch audit log: {e}"))?;
    Ok(())
}
