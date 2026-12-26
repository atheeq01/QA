pub mod audit;
pub mod cursor;
pub mod parsers;

#[cfg(test)]
mod tests;

use cursor::{LogCursor, MAX_DELTA_BYTES, read_delta};
use parsers::{collect_unique_request_ids, parse_log_chunk};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

pub const BACKEND_LOGS_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackendFramework {
    RustTracing,
    RustEnvLogger,
    PythonFastApi,
    PythonDjango,
    PythonFlask,
    DotNet,
    Tauri,
    ReactVite,
    Pytest,
    CargoTest,
    GenericJsonl,
}

impl BackendFramework {
    pub fn parse_hint(raw: &str) -> Result<Option<Self>, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "auto" => Ok(None),
            "rust-tracing" | "rust_tracing" | "tracing" => Ok(Some(Self::RustTracing)),
            "rust-env" | "env_logger" => Ok(Some(Self::RustEnvLogger)),
            "fastapi" | "uvicorn" => Ok(Some(Self::PythonFastApi)),
            "django" => Ok(Some(Self::PythonDjango)),
            "flask" | "werkzeug" => Ok(Some(Self::PythonFlask)),
            "dotnet" | "csharp" | "aspnet" | "aspnetcore" => Ok(Some(Self::DotNet)),
            "tauri" | "webview2" => Ok(Some(Self::Tauri)),
            "react" | "vite" | "react-vite" | "console" => Ok(Some(Self::ReactVite)),
            "pytest" => Ok(Some(Self::Pytest)),
            "cargo-test" | "cargo_test" | "rust-test" => Ok(Some(Self::CargoTest)),
            "jsonl" => Ok(Some(Self::GenericJsonl)),
            other => Err(format!("unknown backend log framework '{other}'")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogSeverity {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
    Critical,
    Panic,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackendLogEvent {
    pub timestamp: Option<String>,
    pub severity: LogSeverity,
    pub framework: BackendFramework,
    pub request_id: Option<String>,
    pub http_method: Option<String>,
    pub http_path: Option<String>,
    pub status_code: Option<u16>,
    pub message: String,
    pub exception_type: Option<String>,
    pub stack_frames: Vec<String>,
    pub redacted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackendIncidentGroup {
    pub fingerprint: String,
    pub framework: BackendFramework,
    pub severity: LogSeverity,
    pub count: usize,
    pub exception_type: Option<String>,
    pub http_route: Option<String>,
    pub sample_message: String,
    pub sample_frames: Vec<String>,
    pub sample_request_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackendLogSummary {
    pub schema_version: u32,
    pub path: String,
    pub bytes_read: usize,
    pub rotated: bool,
    pub truncated: bool,
    pub total_events: usize,
    pub events_by_severity: BTreeMap<String, usize>,
    pub http_4xx_count: usize,
    pub http_5xx_count: usize,
    pub panic_count: usize,
    pub traceback_count: usize,
    pub incident_groups: Vec<BackendIncidentGroup>,
    pub correlated_request_ids: Vec<String>,
}

pub fn scan_backend_logs(
    path: &Path,
    hint: Option<BackendFramework>,
    request_filter: Option<&str>,
) -> Result<BackendLogSummary, String> {
    let mut c = LogCursor::new(path);
    scan_backend_logs_incremental(&mut c, hint, request_filter)
}

pub fn scan_backend_logs_incremental(
    cursor: &mut LogCursor,
    hint: Option<BackendFramework>,
    request_filter: Option<&str>,
) -> Result<BackendLogSummary, String> {
    let delta = read_delta(cursor, MAX_DELTA_BYTES)?;
    Ok(summarize_chunk(
        &cursor.path.display().to_string(),
        &delta.text,
        delta.bytes_read,
        delta.rotated,
        delta.truncated,
        hint,
        request_filter,
    ))
}

pub fn scan_log_text(
    source_name: &str,
    text: &str,
    hint: Option<BackendFramework>,
    request_filter: Option<&str>,
) -> BackendLogSummary {
    summarize_chunk(
        source_name,
        text,
        text.len(),
        false,
        false,
        hint,
        request_filter,
    )
}

fn summarize_chunk(
    source_name: &str,
    text: &str,
    bytes_read: usize,
    rotated: bool,
    truncated: bool,
    hint: Option<BackendFramework>,
    request_filter: Option<&str>,
) -> BackendLogSummary {
    let (events, incident_groups) = parse_log_chunk(text, hint, request_filter);

    let mut events_by_severity: BTreeMap<String, usize> = BTreeMap::new();
    let mut http_4xx_count = 0usize;
    let mut http_5xx_count = 0usize;
    let mut panic_count = 0usize;
    let mut traceback_count = 0usize;

    for ev in &events {
        let key = format!("{:?}", ev.severity).to_ascii_lowercase();
        *events_by_severity.entry(key).or_insert(0) += 1;
        if let Some(code) = ev.status_code {
            if (400..500).contains(&code) {
                http_4xx_count += 1;
            } else if code >= 500 {
                http_5xx_count += 1;
            }
        }
        if ev.severity == LogSeverity::Panic {
            panic_count += 1;
        }
        if !ev.stack_frames.is_empty() {
            traceback_count += 1;
        }
    }

    let correlated_request_ids = collect_unique_request_ids(&events);

    BackendLogSummary {
        schema_version: BACKEND_LOGS_SCHEMA_VERSION,
        path: source_name.to_owned(),
        bytes_read,
        rotated,
        truncated,
        total_events: events.len(),
        events_by_severity,
        http_4xx_count,
        http_5xx_count,
        panic_count,
        traceback_count,
        incident_groups,
        correlated_request_ids,
    }
}
