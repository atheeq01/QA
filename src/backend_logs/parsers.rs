use super::{BackendFramework, BackendIncidentGroup, BackendLogEvent, LogSeverity};
use crate::observability::redact_log_line;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

const MAX_TRACEBACK_FRAMES: usize = 12;
const MAX_SAMPLE_TRACEBACK_CHARS: usize = 1500;

pub fn parse_log_chunk(
    raw_text: &str,
    hint: Option<BackendFramework>,
    request_filter: Option<&str>,
) -> (Vec<BackendLogEvent>, Vec<BackendIncidentGroup>) {
    let lines: Vec<&str> = raw_text.lines().collect();
    let mut events = Vec::new();
    let mut incidents: BTreeMap<String, BackendIncidentGroup> = BTreeMap::new();

    let mut i = 0usize;
    while i < lines.len() {
        let line = lines[i].trim_end_matches('\r');
        if line.trim().is_empty() {
            i += 1;
            continue;
        }

        // 1. Multi-line Python Traceback
        if line.contains("Traceback (most recent call last):") {
            let (ev, consumed) = parse_python_traceback(&lines[i..], hint);
            i += consumed;
            record_event(ev, request_filter, &mut events, &mut incidents);
            continue;
        }

        // 2. Multi-line Rust panic
        if line.contains("panicked at ") {
            let (ev, consumed) = parse_rust_panic(&lines[i..]);
            i += consumed;
            record_event(ev, request_filter, &mut events, &mut incidents);
            continue;
        }

        // 3. Multi-line .NET exception or Microsoft.Extensions.Logging fail:/crit: entry
        if is_dotnet_exception_start(line) {
            let (ev, consumed) = parse_dotnet_exception(&lines[i..], hint);
            i += consumed;
            record_event(ev, request_filter, &mut events, &mut incidents);
            continue;
        }

        // 4. Pytest / Cargo test failure lines
        if is_test_failure_line(line) {
            let ev = parse_test_failure_line(line, hint);
            i += 1;
            record_event(ev, request_filter, &mut events, &mut incidents);
            continue;
        }

        // 5. Single-line JSON (Rust tracing JSONL or generic structured JSONL)
        if line.trim_start().starts_with('{')
            && let Some(ev) = parse_json_log_line(line, hint)
        {
            i += 1;
            record_event(ev, request_filter, &mut events, &mut incidents);
            continue;
        }

        // 4. Framework-specific text lines
        let ev = parse_text_log_line(line, hint);
        i += 1;
        record_event(ev, request_filter, &mut events, &mut incidents);
    }

    let groups = incidents.into_values().collect();
    (events, groups)
}

fn record_event(
    ev: BackendLogEvent,
    request_filter: Option<&str>,
    events: &mut Vec<BackendLogEvent>,
    incidents: &mut BTreeMap<String, BackendIncidentGroup>,
) {
    if let Some(req) = request_filter
        && ev.request_id.as_deref() != Some(req)
    {
        return;
    }

    if matches!(
        ev.severity,
        LogSeverity::Error | LogSeverity::Critical | LogSeverity::Panic
    ) || ev.status_code.is_some_and(|c| c >= 500)
    {
        let fp = fingerprint_event(&ev);
        incidents
            .entry(fp.clone())
            .and_modify(|g| g.count += 1)
            .or_insert_with(|| BackendIncidentGroup {
                fingerprint: fp,
                framework: ev.framework,
                severity: ev.severity,
                count: 1,
                exception_type: ev.exception_type.clone(),
                http_route: ev.http_path.clone(),
                sample_message: ev.message.clone(),
                sample_frames: ev.stack_frames.clone(),
                sample_request_id: ev.request_id.clone(),
            });
    }

    events.push(ev);
}

fn parse_python_traceback(
    slice: &[&str],
    hint: Option<BackendFramework>,
) -> (BackendLogEvent, usize) {
    let mut frames = Vec::new();
    let mut raw_lines = Vec::new();
    let mut consumed = 1usize;
    let mut exc_type = Some("PythonException".to_string());
    let mut exc_msg = slice[0].to_string();

    raw_lines.push(redact_log_line(slice[0]).0);
    while consumed < slice.len() {
        let l = slice[consumed].trim_end_matches('\r');
        let trimmed = l.trim();
        if trimmed.is_empty() {
            break;
        }
        let (redacted, _) = redact_log_line(l);
        if raw_lines.iter().map(|s| s.len()).sum::<usize>() < MAX_SAMPLE_TRACEBACK_CHARS {
            raw_lines.push(redacted.clone());
        }
        if l.starts_with("  File ") || l.starts_with("    ") {
            if trimmed.starts_with("File ") && frames.len() < MAX_TRACEBACK_FRAMES {
                frames.push(trimmed.to_string());
            }
            consumed += 1;
            continue;
        }
        // Final exception line, e.g. `ValueError: invalid total` or `django.db.utils.IntegrityError: ...`
        if let Some((et, msg)) = trimmed.split_once(':') {
            exc_type = Some(et.trim().to_string());
            exc_msg = format!("{}: {}", et.trim(), redact_log_line(msg.trim()).0);
        } else {
            exc_type = Some(trimmed.to_string());
            exc_msg = redacted;
        }
        consumed += 1;
        break;
    }

    let framework = hint.unwrap_or_else(|| infer_python_framework(&raw_lines.join("\n")));
    let request_id = extract_request_id(&raw_lines.join(" "));
    (
        BackendLogEvent {
            timestamp: None,
            severity: LogSeverity::Error,
            framework,
            request_id,
            http_method: None,
            http_path: None,
            status_code: None,
            message: exc_msg,
            exception_type: exc_type,
            stack_frames: frames,
            redacted: true,
        },
        consumed,
    )
}

fn parse_rust_panic(slice: &[&str]) -> (BackendLogEvent, usize) {
    let first = slice[0].trim_end_matches('\r');
    let (redacted_first, was_redacted) = redact_log_line(first);
    let mut frames = Vec::new();
    let mut consumed = 1usize;

    while consumed < slice.len() {
        let l = slice[consumed].trim_end_matches('\r');
        let trimmed = l.trim();
        if trimmed.starts_with("stack backtrace:")
            || trimmed.starts_with("at ")
            || (trimmed.chars().next().is_some_and(|c| c.is_ascii_digit())
                && trimmed.contains(": "))
        {
            if (trimmed.starts_with("at ") || trimmed.contains(":: "))
                && frames.len() < MAX_TRACEBACK_FRAMES
            {
                frames.push(redact_log_line(trimmed).0);
            }
            consumed += 1;
            continue;
        }
        break;
    }

    let request_id = extract_request_id(&redacted_first);
    (
        BackendLogEvent {
            timestamp: extract_iso_timestamp(first),
            severity: LogSeverity::Panic,
            framework: BackendFramework::RustTracing,
            request_id,
            http_method: None,
            http_path: None,
            status_code: None,
            message: redacted_first,
            exception_type: Some("RustPanic".to_string()),
            stack_frames: frames,
            redacted: was_redacted,
        },
        consumed,
    )
}

fn parse_json_log_line(line: &str, hint: Option<BackendFramework>) -> Option<BackendLogEvent> {
    let val: Value = serde_json::from_str(line).ok()?;
    let level_str = val
        .get("level")
        .or_else(|| val.get("levelname"))
        .or_else(|| val.get("severity"))
        .and_then(Value::as_str)
        .unwrap_or("INFO");
    let severity = parse_severity(level_str);
    let timestamp = val
        .get("timestamp")
        .or_else(|| val.get("ts"))
        .or_else(|| val.get("asctime"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let raw_msg = val
        .pointer("/fields/message")
        .or_else(|| val.get("message"))
        .or_else(|| val.get("msg"))
        .and_then(Value::as_str)
        .unwrap_or(line);
    let (message, redacted) = redact_log_line(raw_msg);

    let request_id = val
        .pointer("/span/request_id")
        .or_else(|| val.get("request_id"))
        .or_else(|| val.get("x_request_id"))
        .or_else(|| val.pointer("/fields/request_id"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| extract_request_id(line));

    let http_method = val
        .get("method")
        .or_else(|| val.pointer("/fields/method"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let http_path = val
        .get("path")
        .or_else(|| val.get("uri"))
        .or_else(|| val.pointer("/fields/path"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let status_code = val
        .get("status")
        .or_else(|| val.get("status_code"))
        .or_else(|| val.pointer("/fields/status"))
        .and_then(Value::as_u64)
        .and_then(|n| u16::try_from(n).ok());
    let exception_type = val
        .get("exception")
        .or_else(|| val.get("error_type"))
        .and_then(Value::as_str)
        .map(str::to_string);

    let framework = hint.unwrap_or_else(|| {
        if val.get("fields").is_some() || val.get("target").is_some() {
            BackendFramework::RustTracing
        } else {
            BackendFramework::GenericJsonl
        }
    });

    Some(BackendLogEvent {
        timestamp,
        severity,
        framework,
        request_id,
        http_method,
        http_path,
        status_code,
        message,
        exception_type,
        stack_frames: Vec::new(),
        redacted,
    })
}

fn parse_text_log_line(line: &str, hint: Option<BackendFramework>) -> BackendLogEvent {
    let (redacted_msg, redacted) = redact_log_line(line);
    let (http_method, http_path, status_code) = extract_http_tuple(line);
    let framework = hint.unwrap_or_else(|| detect_text_framework(line));
    let mut severity = infer_text_severity(line);
    if let Some(code) = status_code {
        if code >= 500 {
            severity = LogSeverity::Error;
        } else if code >= 400 && matches!(severity, LogSeverity::Info | LogSeverity::Debug) {
            severity = LogSeverity::Warn;
        }
    }
    let exception_type = if status_code == Some(422) {
        Some("Validation422".to_string())
    } else if status_code.is_some_and(|c| c >= 500) {
        Some(format!("Http{}", status_code.unwrap_or(500)))
    } else {
        None
    };

    BackendLogEvent {
        timestamp: extract_iso_timestamp(line),
        severity,
        framework,
        request_id: extract_request_id(line),
        http_method,
        http_path,
        status_code,
        message: redacted_msg,
        exception_type,
        stack_frames: Vec::new(),
        redacted,
    }
}

fn infer_python_framework(sample: &str) -> BackendFramework {
    let lower = sample.to_ascii_lowercase();
    if lower.contains("django") {
        BackendFramework::PythonDjango
    } else if lower.contains("flask") || lower.contains("werkzeug") {
        BackendFramework::PythonFlask
    } else {
        BackendFramework::PythonFastApi
    }
}

fn is_test_failure_line(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.starts_with("FAILED ")
        || (trimmed.starts_with("ERROR ") && trimmed.contains("::"))
        || (trimmed.starts_with("test ") && trimmed.ends_with("... FAILED"))
        || trimmed.starts_with("test result: FAILED")
}

fn parse_test_failure_line(line: &str, hint: Option<BackendFramework>) -> BackendLogEvent {
    let trimmed = line.trim();
    let (redacted_msg, redacted) = redact_log_line(trimmed);
    let is_cargo = trimmed.starts_with("test ");
    let framework = hint.unwrap_or(if is_cargo {
        BackendFramework::CargoTest
    } else {
        BackendFramework::Pytest
    });
    let test_name = if is_cargo {
        trimmed
            .strip_prefix("test ")
            .and_then(|s| s.split(" ... ").next())
            .map(str::to_string)
    } else {
        trimmed.split_whitespace().nth(1).map(str::to_string)
    };
    BackendLogEvent {
        timestamp: None,
        severity: LogSeverity::Error,
        framework,
        request_id: extract_request_id(trimmed),
        http_method: None,
        http_path: test_name,
        status_code: None,
        message: redacted_msg,
        exception_type: Some(
            if is_cargo {
                "CargoTestFailure"
            } else {
                "PytestFailure"
            }
            .into(),
        ),
        stack_frames: Vec::new(),
        redacted,
    }
}

fn is_dotnet_exception_start(line: &str) -> bool {
    let trimmed = line.trim_start();
    trimmed.starts_with("Unhandled exception.")
        || trimmed.starts_with("fail:")
        || trimmed.starts_with("crit:")
        || trimmed.contains("System.") && trimmed.contains("Exception:")
        || trimmed.contains("Microsoft.Data.SqlClient.SqlException")
}

fn parse_dotnet_exception(
    slice: &[&str],
    hint: Option<BackendFramework>,
) -> (BackendLogEvent, usize) {
    let first = slice[0].trim_end_matches('\r');
    let trimmed_first = first.trim_start();
    let severity = if trimmed_first.starts_with("crit:")
        || trimmed_first.starts_with("Unhandled exception.")
    {
        LogSeverity::Critical
    } else {
        LogSeverity::Error
    };
    let mut frames = Vec::new();
    let mut parts = Vec::new();
    let (first_clean, mut was_redacted) = redact_log_line(trimmed_first);
    parts.push(first_clean);
    let mut exc_type = extract_dotnet_exception_type(trimmed_first);
    let mut consumed = 1usize;

    while consumed < slice.len() {
        let raw = slice[consumed].trim_end_matches('\r');
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            break;
        }
        let is_continuation = raw.starts_with("      ")
            || raw.starts_with("   at ")
            || raw.starts_with("   --- ")
            || trimmed.starts_with("at ")
            || trimmed.contains("Exception:");
        if !is_continuation {
            break;
        }
        if exc_type.is_none() {
            exc_type = extract_dotnet_exception_type(trimmed);
        }
        let (clean, redacted) = redact_log_line(trimmed);
        was_redacted |= redacted;
        if trimmed.starts_with("at ") && frames.len() < MAX_TRACEBACK_FRAMES {
            frames.push(clean.clone());
        }
        if parts.iter().map(|s: &String| s.len()).sum::<usize>() < MAX_SAMPLE_TRACEBACK_CHARS {
            parts.push(clean);
        }
        consumed += 1;
    }

    let joined = parts.join(" | ");
    let request_id = extract_request_id(&joined);
    (
        BackendLogEvent {
            timestamp: extract_iso_timestamp(first),
            severity,
            framework: hint.unwrap_or(BackendFramework::DotNet),
            request_id,
            http_method: None,
            http_path: None,
            status_code: None,
            message: joined,
            exception_type: exc_type.or_else(|| Some("DotNetError".to_string())),
            stack_frames: frames,
            redacted: was_redacted,
        },
        consumed,
    )
}

fn extract_dotnet_exception_type(line: &str) -> Option<String> {
    let candidate = line
        .split_whitespace()
        .find(|token| token.contains("Exception:") || token.contains("SqlException"))?;
    let name = candidate.trim_end_matches(':');
    (!name.is_empty()).then(|| name.to_string())
}

fn detect_text_framework(line: &str) -> BackendFramework {
    let lower = line.to_ascii_lowercase();
    let trimmed = lower.trim_start();
    if trimmed.starts_with("fail:")
        || trimmed.starts_with("crit:")
        || trimmed.starts_with("warn:")
        || trimmed.starts_with("info:")
        || trimmed.starts_with("dbug:")
        || trimmed.starts_with("trce:")
        || lower.contains("microsoft.")
        || lower.contains("spilmcpserver")
    {
        BackendFramework::DotNet
    } else if lower.contains("tauri::")
        || lower.contains("[tauri]")
        || lower.contains("webview2")
        || lower.contains("ipc_")
    {
        BackendFramework::Tauri
    } else if lower.contains("[vite]")
        || lower.contains("uncaught typeerror")
        || lower.contains("uncaught referenceerror")
        || lower.contains("uncaught syntaxerror")
        || lower.contains("failed to resolve import")
        || lower.contains("react-dom")
        || lower.contains("warning: each child")
    {
        BackendFramework::ReactVite
    } else if trimmed.starts_with("passed ")
        || trimmed.starts_with("failed ")
        || lower.contains("pytest")
    {
        BackendFramework::Pytest
    } else if (trimmed.starts_with("test ")
        && (trimmed.ends_with("... ok") || trimmed.ends_with("... failed")))
        || trimmed.starts_with("test result:")
    {
        BackendFramework::CargoTest
    } else if lower.contains("uvicorn") || lower.contains("fastapi") || lower.contains("starlette")
    {
        BackendFramework::PythonFastApi
    } else if lower.contains("django") {
        BackendFramework::PythonDjango
    } else if lower.contains("werkzeug") || lower.contains("flask") {
        BackendFramework::PythonFlask
    } else if line.contains("::") && (lower.contains(" error ") || lower.contains(" warn ")) {
        BackendFramework::RustTracing
    } else {
        BackendFramework::RustEnvLogger
    }
}

fn parse_severity(s: &str) -> LogSeverity {
    match s.trim().to_ascii_uppercase().as_str() {
        "TRACE" | "TRCE" => LogSeverity::Trace,
        "DEBUG" | "DBUG" => LogSeverity::Debug,
        "WARN" | "WARNING" => LogSeverity::Warn,
        "ERROR" | "ERR" | "FAIL" => LogSeverity::Error,
        "CRITICAL" | "CRIT" | "FATAL" => LogSeverity::Critical,
        "PANIC" => LogSeverity::Panic,
        _ => LogSeverity::Info,
    }
}

fn infer_text_severity(line: &str) -> LogSeverity {
    let upper = line.to_ascii_uppercase();
    let trimmed = upper.trim_start();
    let is_error_false = upper.contains("ISERROR = FALSE")
        || upper.contains("ISERROR=FALSE")
        || upper.contains("\"ISERROR\": FALSE")
        || upper.contains("\"ISERROR\":FALSE")
        || upper.contains("0 ERROR")
        || upper.contains("0 UNEXPECTED ERROR");
    let is_error_true = upper.contains("ISERROR = TRUE")
        || upper.contains("ISERROR=TRUE")
        || upper.contains("\"ISERROR\": TRUE")
        || upper.contains("\"ISERROR\":TRUE");
    let has_error_word = !is_error_false
        && (is_error_true
            || upper
                .split(|ch: char| !ch.is_ascii_alphanumeric())
                .any(|word| matches!(word, "ERROR" | "ERRORS" | "EXCEPTION" | "FAILED")));

    if trimmed.starts_with("CRIT:") || upper.contains("CRITICAL") || upper.contains("FATAL") {
        LogSeverity::Critical
    } else if upper.contains("PANIC") {
        LogSeverity::Panic
    } else if trimmed.starts_with("FAIL:")
        || has_error_word
        || upper.contains("UNCAUGHT TYPEERROR")
        || upper.contains("UNCAUGHT REFERENCEERROR")
        || upper.contains("FAILED TO RESOLVE IMPORT")
    {
        LogSeverity::Error
    } else if trimmed.starts_with("WARN:")
        || upper
            .split(|ch: char| !ch.is_ascii_alphanumeric())
            .any(|word| matches!(word, "WARN" | "WARNING"))
    {
        LogSeverity::Warn
    } else if trimmed.starts_with("DBUG:") || upper.contains("DEBUG") {
        LogSeverity::Debug
    } else if trimmed.starts_with("TRCE:") || upper.contains("TRACE") {
        LogSeverity::Trace
    } else {
        LogSeverity::Info
    }
}

fn extract_request_id(line: &str) -> Option<String> {
    for key in ["request_id=", "x-request-id=", "x_request_id=", "trace_id="] {
        if let Some(pos) = line.to_ascii_lowercase().find(key) {
            let rest = &line[pos + key.len()..];
            let token: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
                .collect();
            if !token.is_empty() {
                return Some(token);
            }
        }
    }
    None
}

fn extract_iso_timestamp(line: &str) -> Option<String> {
    let token = line.split_whitespace().next()?;
    if token.len() >= 19 && token.as_bytes().get(4) == Some(&b'-') && token.contains('T') {
        Some(token.trim_matches(|c| c == '[' || c == ']').to_string())
    } else {
        None
    }
}

fn extract_http_tuple(line: &str) -> (Option<String>, Option<String>, Option<u16>) {
    let Some(q1) = line.find('"') else {
        return (None, None, None);
    };
    let rest = &line[q1 + 1..];
    let Some(q2) = rest.find('"') else {
        return (None, None, None);
    };
    let req_part = &rest[..q2];
    let mut parts = req_part.split_whitespace();
    let method = parts.next().filter(|m| {
        matches!(
            *m,
            "GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "OPTIONS" | "HEAD"
        )
    });
    let Some(method_str) = method else {
        return (None, None, None);
    };
    let path_str = parts.next().map(str::to_string);
    let after_quote = rest[q2 + 1..].trim_start();
    let status = after_quote
        .split_whitespace()
        .next()
        .and_then(|s| s.parse::<u16>().ok())
        .filter(|&c| (100..=599).contains(&c));
    (Some(method_str.to_string()), path_str, status)
}

fn fingerprint_event(ev: &BackendLogEvent) -> String {
    let mut h = Sha256::new();
    h.update(format!("{:?}|", ev.framework));
    h.update(ev.exception_type.as_deref().unwrap_or("none"));
    h.update("|");
    h.update(ev.http_path.as_deref().unwrap_or("none"));
    h.update("|");
    for frame in ev.stack_frames.iter().take(3) {
        h.update(frame);
        h.update(";");
    }
    if ev.stack_frames.is_empty() {
        // Normalize digits so identical errors with different IDs collapse together.
        let norm: String = ev
            .message
            .chars()
            .map(|c| if c.is_ascii_digit() { '#' } else { c })
            .take(120)
            .collect();
        h.update(norm);
    }
    let digest = h.finalize();
    let mut hex = String::with_capacity(16);
    for b in &digest[..8] {
        use std::fmt::Write;
        let _ = write!(hex, "{b:02x}");
    }
    hex
}

pub fn collect_unique_request_ids(events: &[BackendLogEvent]) -> Vec<String> {
    let set: BTreeSet<String> = events.iter().filter_map(|e| e.request_id.clone()).collect();
    set.into_iter().collect()
}
