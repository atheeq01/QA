use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

pub const MIN_SECRET_SCAN_COMMITS: usize = 1;
pub const MAX_SECRET_SCAN_COMMITS: usize = 50;
const MAX_GIT_LOG_BYTES: usize = 4 * 1024 * 1024;
const MAX_LOCKFILE_BYTES: usize = 16 * 1024 * 1024;
const MAX_FINDINGS: usize = 200;
const GIT_TIMEOUT_SECS: u64 = 15;

const FORBIDDEN_AUTOMATION_PACKAGES: &[&str] = &[
    "playwright",
    "playwright-core",
    "selenium-webdriver",
    "puppeteer",
    "puppeteer-core",
    "flaui",
    "axe-core",
    "webdriverio",
    "appium",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitSecretFinding {
    pub commit: String,
    pub file_path: String,
    pub rule_id: String,
    pub severity: String,
    pub description: String,
    pub redacted_match: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitSecretScanReport {
    pub repo_dir: String,
    pub commits_scanned: usize,
    pub max_commits: usize,
    pub truncated: bool,
    pub findings: Vec<GitSecretFinding>,
    pub passed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockfileAuditFinding {
    pub lockfile: String,
    pub package: String,
    pub kind: String,
    pub severity: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockfileAuditReport {
    pub repo_dir: String,
    pub lockfiles_found: Vec<String>,
    pub cargo_packages: usize,
    pub npm_packages: usize,
    pub findings: Vec<LockfileAuditFinding>,
    pub passed: bool,
}

/// Redacts a secret value so plaintext credentials never appear in reports (`abcd...[REDACTED]`).
pub fn redact_secret_token(raw: &str) -> String {
    let trimmed = raw.trim().trim_matches(['"', '\'', ';', ',']);
    if trimmed.is_empty() {
        return "[REDACTED]".to_string();
    }
    if trimmed.starts_with("-----BEGIN ") {
        return "-----BEGIN...[REDACTED]".to_string();
    }
    let visible: String = trimmed.chars().take(4).collect();
    if trimmed.chars().count() <= 6 {
        "[REDACTED]".to_string()
    } else {
        format!("{visible}...[REDACTED]")
    }
}

/// Read-only scan of `git log -p -n <max_commits.clamp(1, 50)>` for leaked credentials/keys.
/// Every matched secret is redacted before storing in `GitSecretFinding`.
pub fn scan_git_history_secrets(
    repo_dir: &Path,
    max_commits: usize,
) -> Result<GitSecretScanReport, String> {
    if !repo_dir.is_dir() {
        return Err(format!(
            "repository path '{}' is not an accessible directory",
            repo_dir.display()
        ));
    }
    let clamped_commits = max_commits.clamp(MIN_SECRET_SCAN_COMMITS, MAX_SECRET_SCAN_COMMITS);
    let n_arg = clamped_commits.to_string();
    let args = [
        "-c",
        "core.hooksPath=NUL",
        "-c",
        "color.ui=false",
        "log",
        "-p",
        "--format=commit %H",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--no-show-signature",
        "--no-notes",
        "-n",
        n_arg.as_str(),
    ];

    let (log_bytes, truncated_log) = run_git_readonly_bounded(repo_dir, &args, MAX_GIT_LOG_BYTES)?;
    let log_text = String::from_utf8_lossy(&log_bytes);

    let mut commits_scanned = 0usize;
    let mut current_commit = String::from("unknown");
    let mut current_file = String::from("unknown");
    let mut findings: Vec<GitSecretFinding> = Vec::new();
    let mut hit_finding_cap = false;

    for line in log_text.lines() {
        if let Some(rest) = line.strip_prefix("commit ") {
            let oid = rest.split_whitespace().next().unwrap_or("");
            if oid.len() >= 7 && oid.bytes().all(|b| b.is_ascii_hexdigit()) {
                current_commit = oid.to_string();
                commits_scanned += 1;
                continue;
            }
        }
        if let Some(rest) = line.strip_prefix("+++ b/") {
            current_file = rest.trim().to_string();
            continue;
        }
        if !line.starts_with('+') || line.starts_with("+++") {
            continue;
        }

        let added_line = &line[1..];
        for (rule_id, severity, desc, raw_secret) in detect_secrets_in_line(added_line) {
            if findings.len() >= MAX_FINDINGS {
                hit_finding_cap = true;
                break;
            }
            let safe_redacted = crate::ai::scrub_secret(
                &redact_secret_token(&raw_secret),
                Some(raw_secret.as_str()),
            );
            findings.push(GitSecretFinding {
                commit: current_commit.clone(),
                file_path: current_file.clone(),
                rule_id: rule_id.to_string(),
                severity: severity.to_string(),
                description: desc.to_string(),
                redacted_match: safe_redacted,
            });
        }
        if hit_finding_cap {
            break;
        }
    }

    let truncated = truncated_log || hit_finding_cap;
    Ok(GitSecretScanReport {
        repo_dir: repo_dir.display().to_string(),
        commits_scanned,
        max_commits: clamped_commits,
        truncated,
        passed: !truncated && commits_scanned > 0 && findings.is_empty(),
        findings,
    })
}

/// Read-only supply-chain and policy audit of `Cargo.lock` and `package-lock.json`.
pub fn audit_repo_lockfiles(repo_dir: &Path) -> Result<LockfileAuditReport, String> {
    if !repo_dir.is_dir() {
        return Err(format!(
            "repository path '{}' is not an accessible directory",
            repo_dir.display()
        ));
    }

    let mut lockfiles_found = Vec::new();
    let mut cargo_packages = 0usize;
    let mut npm_packages = 0usize;
    let mut findings = Vec::new();

    let cargo_lock = repo_dir.join("Cargo.lock");
    if cargo_lock.is_file() {
        lockfiles_found.push("Cargo.lock".to_string());
        let raw = read_bounded_utf8(&cargo_lock, MAX_LOCKFILE_BYTES)?;
        cargo_packages = inspect_cargo_lock(&raw, &mut findings);
    }

    let npm_lock = repo_dir.join("package-lock.json");
    if npm_lock.is_file() {
        lockfiles_found.push("package-lock.json".to_string());
        let raw = read_bounded_utf8(&npm_lock, MAX_LOCKFILE_BYTES)?;
        npm_packages = inspect_package_lock(&raw, &mut findings)?;
    }

    let passed = !findings
        .iter()
        .any(|f| matches!(f.severity.as_str(), "critical" | "high"));

    Ok(LockfileAuditReport {
        repo_dir: repo_dir.display().to_string(),
        lockfiles_found,
        cargo_packages,
        npm_packages,
        findings,
        passed,
    })
}

fn detect_secrets_in_line(line: &str) -> Vec<(&'static str, &'static str, &'static str, String)> {
    let mut matches = Vec::new();
    if line.len() > 4096 {
        return matches;
    }

    if let Some(idx) = line.find("-----BEGIN ")
        && line[idx..].contains("PRIVATE KEY-----")
    {
        matches.push((
            "SEC-PEM-PRIVATE-KEY",
            "critical",
            "PEM private key header committed in git history",
            "-----BEGIN PRIVATE KEY-----".to_string(),
        ));
        return matches;
    }

    for token in split_candidate_tokens(line) {
        if token.starts_with("AKIA")
            && token.len() == 20
            && token
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        {
            matches.push((
                "SEC-AWS-ACCESS-KEY",
                "critical",
                "AWS access key ID pattern (AKIA...)",
                token.to_string(),
            ));
        } else if ((token.starts_with("ghp_") && token.len() >= 24)
            || (token.starts_with("github_pat_") && token.len() >= 30))
            && is_token_charset(token)
        {
            matches.push((
                "SEC-GITHUB-PAT",
                "critical",
                "GitHub personal access token pattern",
                token.to_string(),
            ));
        } else if token.starts_with("AIza") && token.len() == 39 && is_token_charset(token) {
            matches.push((
                "SEC-GOOGLE-API-KEY",
                "high",
                "Google API key pattern (AIza...)",
                token.to_string(),
            ));
        } else if token.starts_with("sk-ant-") && token.len() >= 24 && is_token_charset(token) {
            matches.push((
                "SEC-ANTHROPIC-KEY",
                "critical",
                "Anthropic API key pattern (sk-ant-...)",
                token.to_string(),
            ));
        } else if token.starts_with("sk-proj-") && token.len() >= 24 && is_token_charset(token) {
            matches.push((
                "SEC-OPENAI-KEY",
                "critical",
                "OpenAI project API key pattern (sk-proj-...)",
                token.to_string(),
            ));
        }
    }

    if matches.is_empty()
        && let Some(secret_val) = detect_high_entropy_assignment(line)
    {
        matches.push((
            "SEC-HIGH-ENTROPY-CREDENTIAL",
            "high",
            "High-entropy credential or bearer secret assignment",
            secret_val,
        ));
    }

    matches
}

fn split_candidate_tokens(line: &str) -> impl Iterator<Item = &str> {
    line.split(|c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '"' | '\'' | '=' | ':' | ',' | ';' | '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>'
            )
    })
    .filter(|s| s.len() >= 16)
}

fn is_token_charset(s: &str) -> bool {
    s.bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn detect_high_entropy_assignment(line: &str) -> Option<String> {
    let lower = line.to_ascii_lowercase();
    if let Some(idx) = lower.find("bearer ") {
        let candidate = line[idx + 7..]
            .split_whitespace()
            .next()
            .unwrap_or("")
            .trim_matches(['"', '\'', ',', ';']);
        if is_likely_high_entropy_secret(candidate) {
            return Some(candidate.to_string());
        }
    }

    let secret_keys = [
        "password",
        "passwd",
        "api_key",
        "apikey",
        "client_secret",
        "secret_key",
        "access_token",
        "auth_token",
    ];
    if !secret_keys.iter().any(|k| lower.contains(k)) {
        return None;
    }

    let (_, rhs) = line.split_once(['=', ':'])?;
    let val = rhs.trim().trim_matches(['"', '\'', ',', ';']).trim();
    if is_likely_high_entropy_secret(val) {
        Some(val.to_string())
    } else {
        None
    }
}

fn is_likely_high_entropy_secret(val: &str) -> bool {
    if val.len() < 20 || val.len() > 256 || val.contains(char::is_whitespace) {
        return false;
    }
    let lower = val.to_ascii_lowercase();
    for benign in [
        "example",
        "changeme",
        "redacted",
        "placeholder",
        "your_",
        "localhost",
        "127.0.0.1",
        "http://",
        "https://",
        "env::var",
        "process.env",
    ] {
        if lower.contains(benign) {
            return false;
        }
    }
    let has_upper = val.bytes().any(|b| b.is_ascii_uppercase());
    let has_lower = val.bytes().any(|b| b.is_ascii_lowercase());
    let has_digit = val.bytes().any(|b| b.is_ascii_digit());
    if !(has_lower && (has_upper || has_digit)) {
        return false;
    }
    shannon_entropy(val.as_bytes()) >= 3.6
}

fn shannon_entropy(bytes: &[u8]) -> f64 {
    if bytes.is_empty() {
        return 0.0;
    }
    let mut counts = [0u32; 256];
    for &b in bytes {
        counts[b as usize] += 1;
    }
    let len = bytes.len() as f64;
    let mut entropy = 0.0;
    for &c in &counts {
        if c > 0 {
            let p = f64::from(c) / len;
            entropy -= p * p.log2();
        }
    }
    entropy
}

fn inspect_cargo_lock(raw: &str, findings: &mut Vec<LockfileAuditFinding>) -> usize {
    let mut pkg_count = 0usize;
    let mut cur_name = String::new();
    let mut cur_source: Option<String> = None;
    let mut cur_checksum = false;
    let mut in_pkg = false;

    let flush_pkg = |name: &str,
                     source: &Option<String>,
                     has_checksum: bool,
                     out: &mut Vec<LockfileAuditFinding>| {
        if name.is_empty() {
            return;
        }
        check_forbidden_pkg("Cargo.lock", name, out);
        if let Some(src) = source {
            if src.starts_with("git+") {
                let pinned_rev = src.contains('#');
                out.push(LockfileAuditFinding {
                    lockfile: "Cargo.lock".to_string(),
                    package: name.to_string(),
                    kind: "unpinned_git_source".to_string(),
                    severity: if pinned_rev { "medium" } else { "high" }.to_string(),
                    detail: format!("Cargo dependency '{name}' uses a Git source"),
                });
            } else if src.starts_with("registry+") && !has_checksum {
                out.push(LockfileAuditFinding {
                    lockfile: "Cargo.lock".to_string(),
                    package: name.to_string(),
                    kind: "missing_checksum".to_string(),
                    severity: "medium".to_string(),
                    detail: format!(
                        "Registry dependency '{name}' in Cargo.lock has no SHA-256 checksum entry"
                    ),
                });
            }
        }
    };

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed == "[[package]]" {
            if in_pkg {
                flush_pkg(&cur_name, &cur_source, cur_checksum, findings);
            }
            in_pkg = true;
            pkg_count += 1;
            cur_name.clear();
            cur_source = None;
            cur_checksum = false;
            continue;
        }
        if !in_pkg {
            continue;
        }
        if trimmed.starts_with('[') {
            flush_pkg(&cur_name, &cur_source, cur_checksum, findings);
            in_pkg = false;
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("name = ") {
            cur_name = rest.trim().trim_matches('"').to_string();
        } else if let Some(rest) = trimmed.strip_prefix("source = ") {
            cur_source = Some(rest.trim().trim_matches('"').to_string());
        } else if trimmed.starts_with("checksum = ") {
            cur_checksum = true;
        }
    }
    if in_pkg {
        flush_pkg(&cur_name, &cur_source, cur_checksum, findings);
    }

    pkg_count
}

fn inspect_package_lock(
    raw: &str,
    findings: &mut Vec<LockfileAuditFinding>,
) -> Result<usize, String> {
    let parsed: Value =
        serde_json::from_str(raw).map_err(|err| format!("malformed package-lock.json: {err}"))?;

    let mut count = 0usize;
    if let Some(packages_obj) = parsed.get("packages").and_then(Value::as_object) {
        for (pkg_key, meta) in packages_obj {
            if pkg_key.is_empty() {
                continue; // root workspace package
            }
            count += 1;
            let pkg_name = pkg_key
                .rsplit("node_modules/")
                .next()
                .unwrap_or(pkg_key.as_str());
            check_forbidden_pkg("package-lock.json", pkg_name, findings);

            let resolved = meta.get("resolved").and_then(Value::as_str).unwrap_or("");
            let integrity = meta.get("integrity").and_then(Value::as_str).unwrap_or("");
            let is_link = meta.get("link").and_then(Value::as_bool).unwrap_or(false);

            if resolved.starts_with("git+") || resolved.starts_with("github:") {
                findings.push(LockfileAuditFinding {
                    lockfile: "package-lock.json".to_string(),
                    package: pkg_name.to_string(),
                    kind: "unpinned_git_source".to_string(),
                    severity: "high".to_string(),
                    detail: format!("npm package '{pkg_name}' resolves from a Git source"),
                });
            } else if resolved.starts_with("http://") {
                findings.push(LockfileAuditFinding {
                    lockfile: "package-lock.json".to_string(),
                    package: pkg_name.to_string(),
                    kind: "insecure_tarball_url".to_string(),
                    severity: "high".to_string(),
                    detail: format!("npm package '{pkg_name}' uses an unencrypted HTTP tarball"),
                });
            } else if !is_link && !resolved.is_empty() && integrity.trim().is_empty() {
                findings.push(LockfileAuditFinding {
                    lockfile: "package-lock.json".to_string(),
                    package: pkg_name.to_string(),
                    kind: "missing_integrity".to_string(),
                    severity: "medium".to_string(),
                    detail: format!("npm package '{pkg_name}' is missing SRI integrity hash"),
                });
            }
        }
    }
    Ok(count)
}

fn check_forbidden_pkg(lockfile: &str, name: &str, findings: &mut Vec<LockfileAuditFinding>) {
    let lower = name.to_ascii_lowercase();
    if FORBIDDEN_AUTOMATION_PACKAGES
        .iter()
        .any(|&bad| lower == bad)
    {
        findings.push(LockfileAuditFinding {
            lockfile: lockfile.to_string(),
            package: name.to_string(),
            kind: "forbidden_dependency".to_string(),
            severity: "critical".to_string(),
            detail: format!(
                "Dependency '{name}' violates QA Forge zero-external-automation-framework policy"
            ),
        });
    }
}

fn read_bounded_utf8(path: &Path, max_bytes: usize) -> Result<String, String> {
    let file =
        File::open(path).map_err(|err| format!("failed opening '{}': {err}", path.display()))?;
    let mut buf = Vec::new();
    file.take((max_bytes + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|err| format!("failed reading '{}': {err}", path.display()))?;
    if buf.len() > max_bytes {
        return Err(format!(
            "file '{}' exceeds {max_bytes} byte limit",
            path.display()
        ));
    }
    String::from_utf8(buf).map_err(|_| format!("file '{}' is not valid UTF-8", path.display()))
}

fn run_git_readonly_bounded(
    repo_dir: &Path,
    args: &[&str],
    max_bytes: usize,
) -> Result<(Vec<u8>, bool), String> {
    let mut cmd = Command::new("git");
    crate::runtime::apply_sanitized_env(&mut cmd);
    cmd.current_dir(repo_dir)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|err| format!("failed spawning git in '{}': {err}", repo_dir.display()))?;

    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| "failed capturing git stdout".to_string())?;
    let mut stderr = child
        .stderr
        .take()
        .ok_or_else(|| "failed capturing git stderr".to_string())?;

    let out_handle = thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout
            .by_ref()
            .take((max_bytes + 1) as u64)
            .read_to_end(&mut buf);
        buf
    });
    let err_handle = thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stderr.by_ref().take(16 * 1024).read_to_end(&mut buf);
        buf
    });

    let deadline = Instant::now() + Duration::from_secs(GIT_TIMEOUT_SECS);
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("git history scan timed out".to_string());
                }
                thread::sleep(Duration::from_millis(20));
            }
            Err(err) => return Err(format!("waiting for git process failed: {err}")),
        }
    };

    let mut out_bytes = out_handle.join().unwrap_or_default();
    let err_bytes = err_handle.join().unwrap_or_default();

    let truncated = out_bytes.len() > max_bytes;
    if truncated {
        out_bytes.truncate(max_bytes);
    }

    if !status.success() && !truncated {
        let stderr_str = String::from_utf8_lossy(&err_bytes);
        // Empty brand-new repo with zero commits returns empty report cleanly.
        if out_bytes.is_empty() && stderr_str.contains("does not have any commits yet") {
            return Ok((Vec::new(), false));
        }
        return Err(format!("git history scan failed ({status})"));
    }

    Ok((out_bytes, truncated))
}

#[cfg(test)]
mod tests {
    use super::{inspect_cargo_lock, inspect_package_lock};

    #[test]
    fn lockfile_findings_omit_source_urls() {
        let mut findings = Vec::new();
        inspect_cargo_lock(
            r#"[[package]]
name = "synthetic-cargo"
source = "git+https://user:cargo-secret@example.test/repo"
"#,
            &mut findings,
        );
        inspect_package_lock(
            r#"{"packages":{
                "node_modules/git-dep":{"resolved":"git+https://user:npm-secret@example.test/repo"},
                "node_modules/http-dep":{"resolved":"http://example.test/tar?token=tarball-secret"}
            }}"#,
            &mut findings,
        )
        .unwrap();

        assert_eq!(findings.len(), 3);
        let serialized = serde_json::to_string(&findings).unwrap();
        for private_value in [
            "cargo-secret",
            "npm-secret",
            "tarball-secret",
            "example.test",
        ] {
            assert!(!serialized.contains(private_value));
        }
    }
}
