use crate::ai::scrub_secret;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

static LOGS_ENABLED: AtomicBool = AtomicBool::new(false);
static LOG_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
const MAX_LOG_FILE_BYTES: u64 = 4 * 1024 * 1024;

pub fn enable() {
    LOGS_ENABLED.store(true, Ordering::Release);
}

pub fn is_enabled() -> bool {
    if LOGS_ENABLED.load(Ordering::Acquire) {
        return true;
    }
    std::env::var("QA_STUDIO_LOGS")
        .ok()
        .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
}

pub fn log(component: &str, message: impl AsRef<str>) {
    if !is_enabled() {
        return;
    }
    let clean_msg = sanitize_line(message.as_ref());
    let clean_comp = sanitize_line(component);
    let stamp = utc_timestamp_hms();
    let line = format!("[{stamp}] [{clean_comp}] {clean_msg}");

    let lock = LOG_LOCK.get_or_init(|| Mutex::new(()));
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    let mut stderr = std::io::stderr().lock();
    let _ = writeln!(stderr, "{line}");
    let _ = stderr.flush();

    if let Some(path) = log_file_path() {
        append_bounded_log(&path, &line);
    }
}

pub fn summarize_text(raw: &str, max_chars: usize) -> String {
    let single_line = sanitize_line(raw);
    let trimmed = single_line.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_string()
    } else {
        let head: String = trimmed.chars().take(max_chars).collect();
        format!("{head}...")
    }
}

fn sanitize_line(raw: &str) -> String {
    scrub_log_text(raw)
        .chars()
        .map(|c| {
            if c == '\r' || c == '\n' || c == '\t' {
                ' '
            } else if c.is_control() {
                '?'
            } else {
                c
            }
        })
        .collect()
}

pub(crate) fn scrub_log_text(raw: &str) -> String {
    let (mut out, _) = crate::observability::redact_log_line(raw);
    for env_key in [
        "GEMINI_API_KEY",
        "OPENAI_API_KEY",
        "ANTHROPIC_API_KEY",
        "NVIDIA_API_KEY",
        "OPENCODE_API_KEY",
        "QA_LOCAL_API_KEY",
    ] {
        if let Ok(secret) = std::env::var(env_key)
            && !secret.trim().is_empty()
        {
            out = scrub_secret(&out, Some(secret.trim()));
        }
    }
    for prefix in ["AIza", "sk-", "nvapi-", "AQ.", "oc_sk_"] {
        let mut cursor = 0usize;
        while let Some(rel) = out[cursor..].find(prefix) {
            let start = cursor + rel;
            let end = out[start..]
                .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ',' | ';' | ')'))
                .map_or(out.len(), |offset| start + offset);
            if end.saturating_sub(start) >= 12 {
                out.replace_range(start..end, "[REDACTED_KEY]");
                cursor = start + "[REDACTED_KEY]".len();
            } else {
                cursor = start + prefix.len();
            }
        }
    }
    out
}

fn utc_timestamp_hms() -> String {
    let dur = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let total_secs = dur.as_secs();
    let secs_of_day = total_secs % 86_400;
    let hours = secs_of_day / 3600;
    let mins = (secs_of_day % 3600) / 60;
    let secs = secs_of_day % 60;
    let millis = dur.subsec_millis();
    format!("{hours:02}:{mins:02}:{secs:02}.{millis:03}Z")
}

fn log_file_path() -> Option<PathBuf> {
    std::env::var_os("QA_STUDIO_LOG_FILE")
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
}

fn append_bounded_log(path: &PathBuf, line: &str) {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(meta) = fs::metadata(path)
        && meta.len() >= MAX_LOG_FILE_BYTES
    {
        let _ = fs::write(path, "");
    }
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "{line}");
        let _ = file.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summarize_text_scrubs_secrets_and_collapses_newlines() {
        let out = summarize_text("line1\nAIzaSyFakeKeyValue123456789012345\tline2", 120);
        assert!(!out.contains("AIzaSyFakeKeyValue"));
        assert!(!out.contains('\n'));
        assert!(out.contains("line1"));
    }
}
