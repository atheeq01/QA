use crate::runtime::{self, LifecycleStatus, RunState};
use crate::scenario::loopback_oracle_request;
use crate::write_atomic;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{ErrorKind, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

pub const OBSERVABILITY_SCHEMA_VERSION: u32 = 1;
const MAX_CURSOR_READ_BYTES: usize = 64 * 1024;
const MAX_INCIDENT_SCAN_BYTES: usize = 64 * 1024;
const MAX_INCIDENT_SCAN_LINES: usize = 500;
const MAX_INCIDENTS_RETURNED: usize = 32;
const MAX_RETURNED_LOG_LINES: usize = 200;
const MAX_MONITOR_ID_LEN: usize = 64;
const DEFAULT_HEALTH_TIMEOUT_MS: u64 = 2_000;
const MAX_HEALTH_TIMEOUT_MS: u64 = 10_000;

static MONITOR_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MonitorSession {
    pub schema_version: u32,
    pub monitor_id: String,
    pub run_id: String,
    pub component_id: String,
    pub status: String,
    pub started_at_epoch_ms: u64,
    pub stopped_at_epoch_ms: Option<u64>,
    pub initial_stdout_bytes: u64,
    pub initial_stderr_bytes: u64,
    pub final_stdout_bytes: Option<u64>,
    pub final_stderr_bytes: Option<u64>,
    pub attached_sources: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RedactedLogEntry {
    pub stream: String,
    pub line_index: usize,
    pub level: String,
    pub message: String,
    pub redacted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CursorLogsReport {
    pub schema_version: u32,
    pub run_id: String,
    pub stream: String,
    pub cursor_start: u64,
    pub next_cursor: u64,
    pub truncated: bool,
    pub entries: Vec<RedactedLogEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProcessStatusReport {
    pub schema_version: u32,
    pub run_id: String,
    pub component_id: String,
    pub pid: Option<u32>,
    pub process_start_time_100ns: Option<u64>,
    pub alive: bool,
    pub lifecycle_status: LifecycleStatus,
    pub exit_code: Option<i32>,
    pub expected_shutdown: bool,
    pub cleanup_confirmed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HealthReport {
    pub schema_version: u32,
    pub run_id: String,
    pub endpoint: String,
    pub healthy: bool,
    pub http_status: Option<u16>,
    pub latency_ms: u64,
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IncidentKind {
    ExpectedShutdown,
    ProcessCrash,
    StartupTimeout,
    BuildOrStartFailure,
    HandledError,
    SuspectedHang,
    ProtocolError,
    ExpectedValidationRejection,
    LostCollector,
    UncertainClassification,
    MissingEvidence,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IncidentRecord {
    pub id: String,
    pub run_id: String,
    pub component_id: String,
    pub kind: IncidentKind,
    pub severity: String,
    pub is_product_defect: bool,
    pub verdict_impact: String,
    pub correlation: String,
    pub summary: String,
    pub evidence_refs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IncidentsReport {
    pub schema_version: u32,
    pub run_id: String,
    pub lifecycle_status: LifecycleStatus,
    pub truncated: bool,
    pub log_pressure: bool,
    pub rotation_detected: bool,
    pub missing_correlation_count: usize,
    pub incidents: Vec<IncidentRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TraceSpanEvent {
    pub event_id: String,
    pub run_id: String,
    pub component_id: String,
    pub step_id: Option<String>,
    pub kind: String,
    pub correlation: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TraceReport {
    pub schema_version: u32,
    pub run_id: String,
    pub truncated: bool,
    pub missing_correlation_count: usize,
    pub events: Vec<TraceSpanEvent>,
}

fn validate_monitor_id(monitor_id: &str) -> Result<(), String> {
    if monitor_id.is_empty() || monitor_id.len() > MAX_MONITOR_ID_LEN {
        return Err("invalid monitor_id length".to_string());
    }
    if !monitor_id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err("invalid monitor_id characters".to_string());
    }
    Ok(())
}

fn monitor_file_path(monitor_id: &str) -> Result<PathBuf, String> {
    validate_monitor_id(monitor_id)?;
    let dir = runtime::resolve_qa_data_subdir("observability")?;
    fs::create_dir_all(&dir).map_err(|e| format!("failed creating .qa-data/observability: {e}"))?;
    Ok(dir.join(format!("{monitor_id}.json")))
}

/// Scrubs secret-like key/value pairs and known synthetic secret markers from log text.
pub fn redact_log_line(raw: &str) -> (String, bool) {
    let mut out = raw.to_string();
    let mut redacted = false;

    for literal in [
        "SYNTHETIC_TEST_SECRET_VALUE",
        "SYNTHETIC_VALID_PASS_2026",
        "SECRET_MARKER_DO_NOT_ECHO",
    ] {
        if out.contains(literal) {
            out = out.replace(literal, "[REDACTED]");
            redacted = true;
        }
    }

    // Scrub key=value / key: value / JSON / query-param / Bearer patterns for sensitive keys.
    const SECRET_KEYS: &[&str] = &[
        "password",
        "passwd",
        "secret",
        "token",
        "api_key",
        "api-key",
        "gemini_api_key",
        "openai_api_key",
        "anthropic_api_key",
        "opencode_api_key",
        "nvidia_api_key",
        "qa_gemini_embedding_api_key",
    ];
    let tokens: Vec<&str> = out.split_whitespace().collect();
    let mut rebuilt = Vec::with_capacity(tokens.len());
    let mut prev_was_bearer = false;
    for tok in tokens {
        if prev_was_bearer {
            rebuilt.push("[REDACTED]".to_string());
            redacted = true;
            prev_was_bearer = false;
            continue;
        }
        let lower = tok.to_ascii_lowercase();
        if lower == "bearer" {
            rebuilt.push(tok.to_string());
            prev_was_bearer = true;
            continue;
        }
        let mut replaced = None;
        for key in SECRET_KEYS {
            if let Some(pos) = lower.find(key) {
                let after = pos + key.len();
                let bytes = tok.as_bytes();
                if after < bytes.len() && (bytes[after] == b'=' || bytes[after] == b':') {
                    let prefix_end = after + 1;
                    replaced = Some(format!("{}[REDACTED]", &tok[..prefix_end]));
                    break;
                }
                if lower.get(after..after + 3) == Some("\":\"") {
                    let prefix_end = after + 3;
                    let suffix = if tok.ends_with("\",") {
                        "\","
                    } else if tok.ends_with('"') {
                        "\""
                    } else {
                        ""
                    };
                    replaced = Some(format!("{}[REDACTED]{suffix}", &tok[..prefix_end]));
                    break;
                }
            }
        }
        if let Some(r) = replaced {
            rebuilt.push(r);
            redacted = true;
        } else {
            rebuilt.push(tok.to_string());
        }
    }

    if redacted {
        (rebuilt.join(" "), true)
    } else {
        (out, false)
    }
}

fn infer_log_level(line: &str, default_stream: &str) -> String {
    let upper = line.to_ascii_uppercase();
    if upper.contains("[ERROR]")
        || upper.contains("FATAL")
        || upper.contains("EXCEPTION")
        || upper.contains("UNHANDLEDPROMISEREJECTION")
    {
        "error".to_string()
    } else if upper.contains("[WARN")
        || upper.contains("WARNING")
        || (default_stream == "stderr" && !line.trim().is_empty())
    {
        "warn".to_string()
    } else {
        "info".to_string()
    }
}

fn file_len_opt(path: &Path) -> Option<u64> {
    fs::metadata(path).ok().map(|m| m.len())
}

/// `monitor_start`: attaches an observability session to an approved runtime `run_id`.
pub fn monitor_start(run_id: Option<&str>) -> Result<MonitorSession, String> {
    let (state, dir) = runtime::inspect_run_state_and_dir(run_id)?;
    let seq = MONITOR_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let ts = runtime::epoch_ms_now();
    let monitor_id = format!("mon-{ts}-{pid}-{seq}");

    let session = MonitorSession {
        schema_version: OBSERVABILITY_SCHEMA_VERSION,
        monitor_id: monitor_id.clone(),
        run_id: state.run_id,
        component_id: state.component_id,
        status: "monitoring".to_string(),
        started_at_epoch_ms: ts,
        stopped_at_epoch_ms: None,
        initial_stdout_bytes: file_len_opt(&dir.join("stdout.log")).unwrap_or(0),
        initial_stderr_bytes: file_len_opt(&dir.join("stderr.log")).unwrap_or(0),
        final_stdout_bytes: None,
        final_stderr_bytes: None,
        attached_sources: vec![
            "owned-process-stdout".to_string(),
            "owned-process-stderr".to_string(),
        ],
    };

    let path = monitor_file_path(&monitor_id)?;
    let bytes = serde_json::to_vec_pretty(&session)
        .map_err(|e| format!("failed serializing monitor session: {e}"))?;
    write_atomic(&path, &bytes)?;
    Ok(session)
}

/// `monitor_stop`: finalizes an active observability session and records final log offsets.
pub fn monitor_stop(monitor_id: &str) -> Result<MonitorSession, String> {
    let path = monitor_file_path(monitor_id)?;
    let raw = fs::read_to_string(&path)
        .map_err(|e| format!("failed reading monitor '{monitor_id}': {e}"))?;
    let mut session: MonitorSession =
        serde_json::from_str(&raw).map_err(|e| format!("corrupt monitor state: {e}"))?;

    if let Ok((_state, dir)) = runtime::inspect_run_state_and_dir(Some(&session.run_id)) {
        session.final_stdout_bytes = file_len_opt(&dir.join("stdout.log"));
        session.final_stderr_bytes = file_len_opt(&dir.join("stderr.log"));
    }
    session.status = "stopped".to_string();
    session.stopped_at_epoch_ms = Some(runtime::epoch_ms_now());

    let bytes = serde_json::to_vec_pretty(&session)
        .map_err(|e| format!("failed serializing monitor session: {e}"))?;
    write_atomic(&path, &bytes)?;
    Ok(session)
}

/// `logs_read`: cursor-based, bounded, secret-redacted log reader (`stdout` or `stderr`).
pub fn logs_read(
    run_id: Option<&str>,
    stream: &str,
    cursor: u64,
    max_lines: usize,
    level_filter: Option<&str>,
) -> Result<CursorLogsReport, String> {
    if stream != "stdout" && stream != "stderr" {
        return Err("stream must be 'stdout' or 'stderr'".to_string());
    }
    if max_lines == 0 || max_lines > MAX_RETURNED_LOG_LINES {
        return Err(format!(
            "max_lines must be between 1 and {MAX_RETURNED_LOG_LINES}"
        ));
    }

    let (state, dir) = runtime::inspect_run_state_and_dir(run_id)?;
    let file_name = if stream == "stdout" {
        "stdout.log"
    } else {
        "stderr.log"
    };
    let log_path = dir.join(file_name);

    let mut file = match File::open(&log_path) {
        Ok(f) => f,
        Err(err) if err.kind() == ErrorKind::NotFound => {
            return Err(format!(
                "missing log evidence '{}' for run '{}'",
                file_name, state.run_id
            ));
        }
        Err(err) => return Err(format!("failed opening log: {err}")),
    };

    let total_len = file
        .metadata()
        .map_err(|e| format!("failed reading log metadata: {e}"))?
        .len();
    let start_pos = cursor.min(total_len);
    file.seek(SeekFrom::Start(start_pos))
        .map_err(|e| format!("failed seeking log: {e}"))?;

    let mut buf = Vec::new();
    file.take((MAX_CURSOR_READ_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|e| format!("failed reading log bytes: {e}"))?;

    let mut truncated = false;
    if buf.len() > MAX_CURSOR_READ_BYTES {
        buf.truncate(MAX_CURSOR_READ_BYTES);
        truncated = true;
    }

    let text = String::from_utf8_lossy(&buf);
    let mut entries = Vec::new();
    let mut consumed_bytes = 0usize;

    for (idx, raw_line) in text.split_inclusive('\n').enumerate() {
        if entries.len() >= max_lines {
            truncated = true;
            break;
        }
        consumed_bytes += raw_line.len();
        let trimmed = raw_line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            continue;
        }
        let (clean, was_redacted) = redact_log_line(trimmed);
        let level = infer_log_level(&clean, stream);
        if let Some(filter) = level_filter
            && !level.eq_ignore_ascii_case(filter)
        {
            continue;
        }
        entries.push(RedactedLogEntry {
            stream: stream.to_string(),
            line_index: idx,
            level,
            message: clean,
            redacted: was_redacted,
        });
    }

    let next_cursor = start_pos.saturating_add(consumed_bytes as u64);
    Ok(CursorLogsReport {
        schema_version: OBSERVABILITY_SCHEMA_VERSION,
        run_id: state.run_id,
        stream: stream.to_string(),
        cursor_start: start_pos,
        next_cursor,
        truncated,
        entries,
    })
}

/// `process_status`: checks live PID + creation-time identity and distinguishes expected shutdown vs unexpected exit.
pub fn process_status(run_id: Option<&str>) -> Result<ProcessStatusReport, String> {
    let (state, _dir) = runtime::inspect_run_state_and_dir(run_id)?;
    let alive = state
        .pid
        .is_some_and(|pid| runtime::is_owned_process_alive(pid, state.process_start_time_100ns));
    let expected_shutdown = matches!(
        state.status,
        LifecycleStatus::Stopped | LifecycleStatus::Built
    );

    Ok(ProcessStatusReport {
        schema_version: OBSERVABILITY_SCHEMA_VERSION,
        run_id: state.run_id,
        component_id: state.component_id,
        pid: state.pid,
        process_start_time_100ns: state.process_start_time_100ns,
        alive,
        lifecycle_status: state.status,
        exit_code: state.exit_code,
        expected_shutdown,
        cleanup_confirmed: state.cleanup_confirmed,
    })
}

/// `health_read`: probes ONLY the reviewed loopback health endpoint for an owned run.
pub fn health_read(run_id: Option<&str>, timeout_ms: Option<u64>) -> Result<HealthReport, String> {
    let resolved_timeout = timeout_ms.unwrap_or(DEFAULT_HEALTH_TIMEOUT_MS);
    if resolved_timeout == 0 || resolved_timeout > MAX_HEALTH_TIMEOUT_MS {
        return Err(format!(
            "timeout_ms must be between 1 and {MAX_HEALTH_TIMEOUT_MS}"
        ));
    }
    let (state, _dir) = runtime::inspect_run_state_and_dir(run_id)?;
    let port = crate::browser::validate_loopback_root_url(&state.url)?;
    let endpoint = format!("http://127.0.0.1:{port}/__qa/health");
    let start = Instant::now();

    match loopback_oracle_request(
        port,
        "GET",
        "/__qa/health",
        None,
        Duration::from_millis(resolved_timeout),
    ) {
        Ok((code, _body)) => Ok(HealthReport {
            schema_version: OBSERVABILITY_SCHEMA_VERSION,
            run_id: state.run_id,
            endpoint,
            healthy: code == 200,
            http_status: Some(code),
            latency_ms: start.elapsed().as_millis() as u64,
            detail: format!("HTTP {code}"),
        }),
        Err(err) => Ok(HealthReport {
            schema_version: OBSERVABILITY_SCHEMA_VERSION,
            run_id: state.run_id,
            endpoint,
            healthy: false,
            http_status: None,
            latency_ms: start.elapsed().as_millis() as u64,
            detail: err,
        }),
    }
}

enum BoundedLogScan {
    Missing,
    Error(String),
    Loaded {
        content: String,
        truncated_bytes: bool,
        total_bytes: u64,
    },
}

/// Reads at most `max_bytes` from `path` before allocating, preventing unbounded OOM on large logs.
fn read_bounded_log_prefix(path: &Path, max_bytes: usize) -> BoundedLogScan {
    let file = match File::open(path) {
        Ok(f) => f,
        Err(err) if err.kind() == ErrorKind::NotFound => return BoundedLogScan::Missing,
        Err(err) => return BoundedLogScan::Error(err.to_string()),
    };

    let total_bytes = file.metadata().map(|m| m.len()).unwrap_or(0);
    let mut buf = Vec::with_capacity(max_bytes.min(total_bytes as usize).saturating_add(1));
    if let Err(err) = file.take((max_bytes + 1) as u64).read_to_end(&mut buf) {
        return BoundedLogScan::Error(err.to_string());
    }

    let mut truncated_bytes = total_bytes > max_bytes as u64;
    if buf.len() > max_bytes {
        buf.truncate(max_bytes);
        truncated_bytes = true;
    }

    BoundedLogScan::Loaded {
        content: String::from_utf8_lossy(&buf).into_owned(),
        truncated_bytes,
        total_bytes,
    }
}

fn has_rotated_log_siblings(run_dir: &Path) -> bool {
    [
        "stdout.log.1",
        "stderr.log.1",
        "stdout.log.old",
        "stderr.log.old",
        "stdout.1.log",
        "stderr.1.log",
    ]
    .iter()
    .any(|name| run_dir.join(name).exists())
}

fn has_nonzero_dropped_events(lower: &str) -> bool {
    let Some(val) = extract_tag_value(lower, "dropped_events=") else {
        return false;
    };
    val.trim_matches(|c: char| !c.is_ascii_digit())
        .parse::<u64>()
        .is_ok_and(|n| n > 0)
}

fn classify_log_line(
    clean: &str,
    level: &str,
    stream_name: &str,
    state: &RunState,
    seq: usize,
) -> Option<IncidentRecord> {
    let lower = clean.to_ascii_lowercase();
    let has_step = extract_tag_value(clean, "step_id=").is_some();
    let has_trace = extract_tag_value(clean, "trace_id=").is_some();
    let explicit_missing_corr = lower.contains("correlation=missing");
    let correlation = if !explicit_missing_corr && (has_step || has_trace) {
        "propagated".to_string()
    } else {
        "missing".to_string()
    };

    let make_record = |kind: IncidentKind,
                       severity: &str,
                       is_product_defect: bool,
                       verdict_impact: &str,
                       prefix: &str| IncidentRecord {
        id: format!("INC-{seq:03}"),
        run_id: state.run_id.clone(),
        component_id: state.component_id.clone(),
        kind,
        severity: severity.to_string(),
        is_product_defect,
        verdict_impact: verdict_impact.to_string(),
        correlation: correlation.clone(),
        summary: format!("{prefix}: {clean}"),
        evidence_refs: vec![stream_name.to_string()],
    };

    // 1. Expected validation rejection (never a product defect even when logged at ERROR level).
    if lower.contains("kind=expected_validation_rejection")
        || lower.contains("kind=expected_validation_error")
        || lower.contains("expected_validation=true")
        || lower.contains("validation_rejected=true")
        || lower.contains("expected_invalid_login")
        || lower.contains("rejected_business_operation")
        || (lower.contains("expected=true")
            && (lower.contains("validation")
                || lower.contains("invalid")
                || lower.contains("rejected")
                || lower.contains("unauthorized")))
    {
        return Some(make_record(
            IncidentKind::ExpectedValidationRejection,
            "info",
            false,
            "needs_assertion_check",
            "expected validation rejection",
        ));
    }

    // 2. Lost collector / dropped observability events (fail closed: inconclusive).
    if lower.contains("kind=lost_collector")
        || lower.contains("collector_lost")
        || lower.contains("collector_failed")
        || lower.contains("collector_disconnected")
        || has_nonzero_dropped_events(&lower)
    {
        return Some(make_record(
            IncidentKind::LostCollector,
            "warning",
            false,
            "inconclusive",
            "lost observability collector",
        ));
    }

    // 3. Malformed target MCP protocol response.
    if lower.contains("kind=protocol_error")
        || lower.contains("malformed_mcp_response")
        || lower.contains("mcp_protocol_error")
        || lower.contains("malformed target mcp")
        || lower.contains("invalid json-rpc")
    {
        return Some(make_record(
            IncidentKind::ProtocolError,
            "error",
            true,
            "failed",
            "malformed target MCP protocol response",
        ));
    }

    // 3b. Target child process crash.
    if lower.contains("kind=process_crash") {
        return Some(make_record(
            IncidentKind::ProcessCrash,
            "critical",
            true,
            "failed",
            "observed child process crash",
        ));
    }

    // 4. Suspected hang / slow operation while process lives.
    if lower.contains("kind=suspected_hang")
        || lower.contains("kind=slow_response")
        || lower.contains("hang_suspected")
        || lower.contains("slow_operation")
        || lower.contains("heartbeat_timeout")
        || lower.contains("health_probe_timeout")
        || lower.contains("operation_timeout")
    {
        return Some(make_record(
            IncidentKind::SuspectedHang,
            "error",
            true,
            "failed",
            "suspected hang or slow response",
        ));
    }

    // 5. Handled backend exception / explicit error defect evidence.
    if lower.contains("kind=handled_error")
        || lower.contains("handled backend exception")
        || lower.contains("unhandled")
        || lower.contains("exception")
        || lower.contains("panic")
        || lower.contains("e_synth_500")
        || lower.contains("fatal")
    {
        return Some(make_record(
            IncidentKind::HandledError,
            "error",
            true,
            "needs_assertion_check",
            "observed handled backend error",
        ));
    }

    // 6. Error log level alone must NOT mark product defect; fail closed on uncertain classification.
    if level == "error" {
        return Some(make_record(
            IncidentKind::UncertainClassification,
            "warning",
            false,
            "inconclusive",
            "uncertain error log (log level alone is insufficient for defect verdict)",
        ));
    }

    None
}

/// `incidents_read`: classifies crashes, hangs, protocol errors, expected validation rejections,
/// lost collectors, normal shutdowns, and missing/truncated evidence separately (Guide 12.6).
pub fn incidents_read(run_id: Option<&str>) -> Result<IncidentsReport, String> {
    let (state, dir) = runtime::inspect_run_state_and_dir(run_id)?;
    Ok(classify_run_incidents(&state, &dir))
}

pub fn classify_run_incidents(state: &RunState, run_dir: &Path) -> IncidentsReport {
    let mut incidents = Vec::new();
    let mut seq = 1usize;

    let stdout_scan = read_bounded_log_prefix(&run_dir.join("stdout.log"), MAX_INCIDENT_SCAN_BYTES);
    let stderr_scan = read_bounded_log_prefix(&run_dir.join("stderr.log"), MAX_INCIDENT_SCAN_BYTES);

    let mut truncated = false;
    let mut log_pressure = false;
    let mut rotation_detected = has_rotated_log_siblings(run_dir);
    let mut missing_or_err_logs = false;

    for (name, scan) in [("stdout.log", &stdout_scan), ("stderr.log", &stderr_scan)] {
        match scan {
            BoundedLogScan::Missing => {
                missing_or_err_logs = true;
            }
            BoundedLogScan::Error(err) => {
                missing_or_err_logs = true;
                incidents.push(IncidentRecord {
                    id: format!("INC-{seq:03}"),
                    run_id: state.run_id.clone(),
                    component_id: state.component_id.clone(),
                    kind: IncidentKind::LostCollector,
                    severity: "warning".to_string(),
                    is_product_defect: false,
                    verdict_impact: "inconclusive".to_string(),
                    correlation: "timestamp_approx".to_string(),
                    summary: format!("failed reading log '{name}': {err}"),
                    evidence_refs: vec![name.to_string()],
                });
                seq += 1;
            }
            BoundedLogScan::Loaded {
                truncated_bytes,
                total_bytes,
                ..
            } => {
                if *truncated_bytes {
                    truncated = true;
                    log_pressure = true;
                    incidents.push(IncidentRecord {
                        id: format!("INC-{seq:03}"),
                        run_id: state.run_id.clone(),
                        component_id: state.component_id.clone(),
                        kind: IncidentKind::MissingEvidence,
                        severity: "warning".to_string(),
                        is_product_defect: false,
                        verdict_impact: "inconclusive".to_string(),
                        correlation: "timestamp_approx".to_string(),
                        summary: format!(
                            "log '{name}' scan bounded at {MAX_INCIDENT_SCAN_BYTES} bytes (total_bytes={total_bytes}); unscanned tail may contain events"
                        ),
                        evidence_refs: vec![name.to_string()],
                    });
                    seq += 1;
                }
            }
        }
    }

    if missing_or_err_logs {
        incidents.push(IncidentRecord {
            id: format!("INC-{seq:03}"),
            run_id: state.run_id.clone(),
            component_id: state.component_id.clone(),
            kind: IncidentKind::MissingEvidence,
            severity: "warning".to_string(),
            is_product_defect: false,
            verdict_impact: "inconclusive".to_string(),
            correlation: "timestamp_approx".to_string(),
            summary: "one or more process log files are missing on disk".to_string(),
            evidence_refs: Vec::new(),
        });
        seq += 1;
    }

    if rotation_detected {
        log_pressure = true;
        incidents.push(IncidentRecord {
            id: format!("INC-{seq:03}"),
            run_id: state.run_id.clone(),
            component_id: state.component_id.clone(),
            kind: IncidentKind::MissingEvidence,
            severity: "warning".to_string(),
            is_product_defect: false,
            verdict_impact: "inconclusive".to_string(),
            correlation: "timestamp_approx".to_string(),
            summary: "log rotation sibling file detected; earlier log segments were not scanned"
                .to_string(),
            evidence_refs: Vec::new(),
        });
        seq += 1;
    }

    match state.status {
        LifecycleStatus::Stopped => {
            incidents.push(IncidentRecord {
                id: format!("INC-{seq:03}"),
                run_id: state.run_id.clone(),
                component_id: state.component_id.clone(),
                kind: IncidentKind::ExpectedShutdown,
                severity: "info".to_string(),
                is_product_defect: false,
                verdict_impact: "none".to_string(),
                correlation: "timestamp_approx".to_string(),
                summary: "owned process stopped normally via supervised shutdown".to_string(),
                evidence_refs: vec!["state.json".to_string()],
            });
            seq += 1;
        }
        LifecycleStatus::UnexpectedExit => {
            incidents.push(IncidentRecord {
                id: format!("INC-{seq:03}"),
                run_id: state.run_id.clone(),
                component_id: state.component_id.clone(),
                kind: IncidentKind::ProcessCrash,
                severity: "critical".to_string(),
                is_product_defect: true,
                verdict_impact: "failed".to_string(),
                correlation: "timestamp_approx".to_string(),
                summary: format!(
                    "owned backend process exited unexpectedly (exit_code={:?})",
                    state.exit_code
                ),
                evidence_refs: vec!["state.json".to_string(), "stderr.log".to_string()],
            });
            seq += 1;
        }
        LifecycleStatus::StartupTimeout => {
            incidents.push(IncidentRecord {
                id: format!("INC-{seq:03}"),
                run_id: state.run_id.clone(),
                component_id: state.component_id.clone(),
                kind: IncidentKind::StartupTimeout,
                severity: "error".to_string(),
                is_product_defect: true,
                verdict_impact: "error".to_string(),
                correlation: "timestamp_approx".to_string(),
                summary: "component failed readiness check before startup deadline".to_string(),
                evidence_refs: vec!["state.json".to_string()],
            });
            seq += 1;
        }
        LifecycleStatus::BuildFailed | LifecycleStatus::StartFailed => {
            incidents.push(IncidentRecord {
                id: format!("INC-{seq:03}"),
                run_id: state.run_id.clone(),
                component_id: state.component_id.clone(),
                kind: IncidentKind::BuildOrStartFailure,
                severity: "error".to_string(),
                is_product_defect: true,
                verdict_impact: "error".to_string(),
                correlation: "timestamp_approx".to_string(),
                summary: state
                    .error
                    .clone()
                    .unwrap_or_else(|| "component build or start failed".to_string()),
                evidence_refs: vec!["state.json".to_string(), "stderr.log".to_string()],
            });
            seq += 1;
        }
        LifecycleStatus::CleanupIncomplete => {
            incidents.push(IncidentRecord {
                id: format!("INC-{seq:03}"),
                run_id: state.run_id.clone(),
                component_id: state.component_id.clone(),
                kind: IncidentKind::MissingEvidence,
                severity: "warning".to_string(),
                is_product_defect: false,
                verdict_impact: "inconclusive".to_string(),
                correlation: "timestamp_approx".to_string(),
                summary: "process tree cleanup could not be fully confirmed".to_string(),
                evidence_refs: vec!["state.json".to_string()],
            });
            seq += 1;
        }
        LifecycleStatus::Building
        | LifecycleStatus::Built
        | LifecycleStatus::Starting
        | LifecycleStatus::Ready
        | LifecycleStatus::Cancelled => {}
    }

    if !state.cleanup_confirmed && matches!(state.status, LifecycleStatus::UnexpectedExit) {
        incidents.push(IncidentRecord {
            id: format!("INC-{seq:03}"),
            run_id: state.run_id.clone(),
            component_id: state.component_id.clone(),
            kind: IncidentKind::MissingEvidence,
            severity: "warning".to_string(),
            is_product_defect: false,
            verdict_impact: "inconclusive".to_string(),
            correlation: "timestamp_approx".to_string(),
            summary: "root exited unexpectedly so descendant process state was not provable"
                .to_string(),
            evidence_refs: vec!["state.json".to_string()],
        });
        seq += 1;
    }

    // Scan bounded stderr & stdout for structured incidents (not log level alone).
    for (stream_name, scan) in [("stderr.log", &stderr_scan), ("stdout.log", &stdout_scan)] {
        if let BoundedLogScan::Loaded { content, .. } = scan {
            for (line_idx, line) in content.lines().enumerate() {
                if line_idx >= MAX_INCIDENT_SCAN_LINES {
                    truncated = true;
                    log_pressure = true;
                    break;
                }
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let (clean, _) = redact_log_line(trimmed);
                let lower = clean.to_ascii_lowercase();
                if lower.contains("log_rotated") {
                    rotation_detected = true;
                    log_pressure = true;
                } else if lower.contains("log_pressure") {
                    log_pressure = true;
                }

                let default_stream = if stream_name == "stderr.log" {
                    "stderr"
                } else {
                    "stdout"
                };
                let level = infer_log_level(&clean, default_stream);
                if let Some(record) = classify_log_line(&clean, &level, stream_name, state, seq) {
                    incidents.push(record);
                    seq += 1;
                    if seq > MAX_INCIDENTS_RETURNED {
                        truncated = true;
                        break;
                    }
                }
            }
        }
    }

    let missing_correlation_count = incidents
        .iter()
        .filter(|inc| inc.correlation == "missing")
        .count();

    IncidentsReport {
        schema_version: OBSERVABILITY_SCHEMA_VERSION,
        run_id: state.run_id.clone(),
        lifecycle_status: state.status,
        truncated,
        log_pressure,
        rotation_detected,
        missing_correlation_count,
        incidents,
    }
}

/// `trace_read`: returns bounded timeline events with explicit correlation provenance (`propagated`, `timestamp_approx`, or `missing`).
pub fn trace_read(run_id: Option<&str>, step_filter: Option<&str>) -> Result<TraceReport, String> {
    let (state, dir) = runtime::inspect_run_state_and_dir(run_id)?;
    let mut events = Vec::new();
    let mut seq = 1usize;
    let mut truncated = false;

    if step_filter.is_none() {
        events.push(TraceSpanEvent {
            event_id: format!("evt-{seq:03}"),
            run_id: state.run_id.clone(),
            component_id: state.component_id.clone(),
            step_id: None,
            kind: "process_start".to_string(),
            correlation: "timestamp_approx".to_string(),
            message: format!(
                "component '{}' started (pid={:?}) at epoch_ms={}",
                state.component_id, state.pid, state.started_at_epoch_ms
            ),
        });
        seq += 1;
    }

    if let BoundedLogScan::Loaded {
        content: stderr,
        truncated_bytes,
        ..
    } = read_bounded_log_prefix(&dir.join("stderr.log"), MAX_INCIDENT_SCAN_BYTES)
    {
        truncated = truncated_bytes;
        for (idx, line) in stderr.lines().enumerate() {
            if idx >= 50 {
                truncated = true;
                break;
            }
            if line.trim().is_empty() {
                continue;
            }
            let (clean, _) = redact_log_line(line.trim());
            let propagated_step = extract_tag_value(&clean, "step_id=");
            let propagated_trace = extract_tag_value(&clean, "trace_id=");
            if let Some(filter) = step_filter
                && propagated_step.as_deref() != Some(filter)
            {
                continue;
            }
            let explicit_missing = clean.to_ascii_lowercase().contains("correlation=missing");
            let correlation = if explicit_missing {
                "missing"
            } else if propagated_step.is_some() || propagated_trace.is_some() {
                "propagated"
            } else {
                "timestamp_approx"
            };
            events.push(TraceSpanEvent {
                event_id: format!("evt-{seq:03}"),
                run_id: state.run_id.clone(),
                component_id: state.component_id.clone(),
                step_id: propagated_step,
                kind: "stderr_event".to_string(),
                correlation: correlation.to_string(),
                message: clean,
            });
            seq += 1;
        }
    }

    if step_filter.is_none() {
        events.push(TraceSpanEvent {
            event_id: format!("evt-{seq:03}"),
            run_id: state.run_id.clone(),
            component_id: state.component_id.clone(),
            step_id: None,
            kind: "lifecycle_state".to_string(),
            correlation: "timestamp_approx".to_string(),
            message: format!("current lifecycle status: {:?}", state.status),
        });
    }

    let missing_correlation_count = events.iter().filter(|e| e.correlation == "missing").count();

    Ok(TraceReport {
        schema_version: OBSERVABILITY_SCHEMA_VERSION,
        run_id: state.run_id,
        truncated,
        missing_correlation_count,
        events,
    })
}

fn extract_tag_value(line: &str, prefix: &str) -> Option<String> {
    for tok in line.split_whitespace() {
        if let Some(val) = tok.strip_prefix(prefix)
            && !val.is_empty()
        {
            return Some(val.to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    struct TempRunDir {
        path: PathBuf,
    }

    impl TempRunDir {
        fn new(tag: &str) -> Self {
            let pid = std::process::id();
            let seq = MONITOR_SEQ.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("qa_forge_obs_test_{tag}_{pid}_{seq}"));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("create temp run dir");
            Self { path }
        }
    }

    impl Drop for TempRunDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn synthetic_state(run_id: &str, status: LifecycleStatus) -> RunState {
        RunState {
            schema_version: 1,
            run_id: run_id.to_string(),
            profile_id: "web-dev".to_string(),
            component_id: "synthetic-backend".to_string(),
            status,
            url: "http://127.0.0.1:4173/".to_string(),
            pid: None,
            process_start_time_100ns: None,
            started_at_epoch_ms: 1_700_000_000_000,
            startup_duration_ms: Some(120),
            exit_code: None,
            cleanup_confirmed: true,
            error: None,
            stdout_log: "stdout.log".to_string(),
            stderr_log: "stderr.log".to_string(),
        }
    }

    #[test]
    fn classifies_f01_f02_cases_and_explicit_missing_correlation() {
        let dir = TempRunDir::new("f01_f02");
        fs::write(dir.path.join("stdout.log"), "[INFO] server ready\n").unwrap();
        fs::write(
            dir.path.join("stderr.log"),
            concat!(
                "[ERROR] invalid login rejected expected=true step_id=s4_bad_login\n",
                "[ERROR] generic error without defect proof password=SYNTHETIC_VALID_PASS_2026\n",
                "[WARN] target response exceeded deadline kind=suspected_hang step_id=s4_search\n",
                "[ERROR] malformed target MCP protocol response kind=protocol_error trace_id=tr-101\n",
                "[WARN] telemetry sink disconnected kind=lost_collector dropped_events=7\n",
                "[ERROR] [qa-fixture] step_id=s4_submit synthetic handled backend exception code=E_SYNTH_500\n",
            ),
        )
        .unwrap();

        let state = synthetic_state("run-f01-f02", LifecycleStatus::Ready);
        let report = classify_run_incidents(&state, &dir.path);

        assert!(!report.truncated);
        assert!(!report.log_pressure);
        assert!(!report.rotation_detected);
        assert_eq!(report.missing_correlation_count, 2);

        let expected_val = report
            .incidents
            .iter()
            .find(|i| i.kind == IncidentKind::ExpectedValidationRejection)
            .expect("expected_validation_rejection");
        assert!(!expected_val.is_product_defect);
        assert_eq!(expected_val.verdict_impact, "needs_assertion_check");
        assert_eq!(expected_val.correlation, "propagated");

        let uncertain = report
            .incidents
            .iter()
            .find(|i| i.kind == IncidentKind::UncertainClassification)
            .expect("uncertain_classification");
        assert!(!uncertain.is_product_defect);
        assert_eq!(uncertain.verdict_impact, "inconclusive");
        assert_eq!(uncertain.correlation, "missing");
        assert!(!uncertain.summary.contains("SYNTHETIC_VALID_PASS_2026"));
        assert!(uncertain.summary.contains("[REDACTED]"));

        let hang = report
            .incidents
            .iter()
            .find(|i| i.kind == IncidentKind::SuspectedHang)
            .expect("suspected_hang");
        assert!(hang.is_product_defect);
        assert_eq!(hang.verdict_impact, "failed");
        assert_eq!(hang.correlation, "propagated");

        let proto = report
            .incidents
            .iter()
            .find(|i| i.kind == IncidentKind::ProtocolError)
            .expect("protocol_error");
        assert!(proto.is_product_defect);
        assert_eq!(proto.verdict_impact, "failed");
        assert_eq!(proto.correlation, "propagated");

        let lost = report
            .incidents
            .iter()
            .find(|i| i.kind == IncidentKind::LostCollector)
            .expect("lost_collector");
        assert!(!lost.is_product_defect);
        assert_eq!(lost.verdict_impact, "inconclusive");
        assert_eq!(lost.correlation, "missing");

        let handled = report
            .incidents
            .iter()
            .find(|i| i.kind == IncidentKind::HandledError)
            .expect("handled_error");
        assert!(handled.is_product_defect);
        assert_eq!(handled.correlation, "propagated");
    }

    #[test]
    fn bounds_large_log_scan_before_allocation_and_reports_pressure_and_rotation() {
        let dir = TempRunDir::new("f03_large");
        fs::write(dir.path.join("stdout.log"), "[INFO] ready\n").unwrap();
        fs::write(dir.path.join("stderr.log.1"), "[INFO] rotated segment\n").unwrap();

        let stderr_path = dir.path.join("stderr.log");
        {
            let mut f = File::create(&stderr_path).unwrap();
            let chunk = "[INFO] synthetic bulk log line for bounded scan verification\n";
            // Write > 256 KiB (well above MAX_INCIDENT_SCAN_BYTES = 64 KiB).
            for _ in 0..4500 {
                f.write_all(chunk.as_bytes()).unwrap();
            }
            f.flush().unwrap();
        }

        let scan = read_bounded_log_prefix(&stderr_path, MAX_INCIDENT_SCAN_BYTES);
        match scan {
            BoundedLogScan::Loaded {
                content,
                truncated_bytes,
                total_bytes,
            } => {
                assert!(truncated_bytes);
                assert!(total_bytes > 256 * 1024);
                assert!(content.len() <= MAX_INCIDENT_SCAN_BYTES);
            }
            _ => panic!("expected bounded loaded scan"),
        }

        let state = synthetic_state("run-f03-large", LifecycleStatus::Ready);
        let report = classify_run_incidents(&state, &dir.path);

        assert!(report.truncated);
        assert!(report.log_pressure);
        assert!(report.rotation_detected);
        assert!(
            report
                .incidents
                .iter()
                .any(|i| i.kind == IncidentKind::MissingEvidence && !i.is_product_defect)
        );
    }
}
