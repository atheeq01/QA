use super::{
    HttpMethod, LoopbackHttpRequest, LoopbackTarget, parse_loopback_base_url, redact_secret_token,
    resolve_loopback_target, send_loopback_request,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

const PROBE_TIMEOUT_MS: u64 = 3_000;
const MAX_EXTRA_PROBE_PATHS: usize = 8;
const XSS_CANARY: &str = "<qaforge-xss-canary>";
const EVIL_CORS_ORIGIN: &str = "https://evil.example";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecurityFinding {
    pub id: String,
    pub category: String,
    pub severity: String,
    pub title: String,
    pub endpoint: String,
    pub evidence: String,
    pub remediation: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecurityProbeReport {
    pub target_url: String,
    pub probes_executed: usize,
    pub findings: Vec<SecurityFinding>,
    pub verdict: String,
}

/// Inspects response headers from a normal GET request.
pub fn audit_http_security_headers(url: &str) -> Result<SecurityProbeReport, String> {
    let target = parse_loopback_base_url(url)?;
    if target.path_and_query != "/" {
        return Err("The security header baseline expects a loopback base URL.".into());
    }
    let endpoint = target.full_url();
    let response = send_loopback_request(&LoopbackHttpRequest {
        method: HttpMethod::Get,
        target,
        headers: Vec::new(),
        body: Vec::new(),
        timeout_ms: PROBE_TIMEOUT_MS,
    })?;
    if !(200..300).contains(&response.status) {
        return Err(format!(
            "Header baseline expected a 2xx response, got {}",
            response.status
        ));
    }
    let mut findings = Vec::new();
    check_security_headers(&endpoint, &response, &mut findings);
    Ok(SecurityProbeReport {
        target_url: endpoint,
        probes_executed: 1,
        verdict: compute_verdict(&findings),
        findings,
    })
}

/// Runs safe, non-destructive localhost OWASP & Nuclei-style HTTP security probes.
pub fn run_security_probes(
    base_url: &str,
    extra_paths: &[String],
) -> Result<SecurityProbeReport, String> {
    let base = parse_loopback_base_url(base_url)?;
    let mut check_targets: Vec<LoopbackTarget> = vec![base.clone()];
    let mut seen_paths: BTreeSet<String> = BTreeSet::new();
    seen_paths.insert(base.path_and_query.clone());

    for raw_extra in extra_paths.iter().take(MAX_EXTRA_PROBE_PATHS) {
        if raw_extra.trim().is_empty() {
            continue;
        }
        let resolved = resolve_loopback_target(&base, raw_extra)?;
        if seen_paths.insert(resolved.path_and_query.clone()) {
            check_targets.push(resolved);
        }
    }

    let mut probes_executed = 0usize;
    let mut findings = Vec::new();

    // 1 & 2. Security headers + permissive CORS reflection across base + extra paths
    for target in &check_targets {
        probes_executed += 1;
        let resp = send_loopback_request(&LoopbackHttpRequest {
            method: HttpMethod::Get,
            target: target.clone(),
            headers: vec![("Origin".to_string(), EVIL_CORS_ORIGIN.to_string())],
            body: Vec::new(),
            timeout_ms: PROBE_TIMEOUT_MS,
        })?;

        let endpoint = target.full_url();
        check_security_headers(&endpoint, &resp, &mut findings);
        check_cors_reflection(&endpoint, &resp, &mut findings);

        // 3. Reflected XSS canary on each checked path
        let xss_target = append_query_param(target, &format!("q={XSS_CANARY}"));
        probes_executed += 1;
        if let Ok(xss_resp) = send_loopback_request(&LoopbackHttpRequest {
            method: HttpMethod::Get,
            target: xss_target.clone(),
            headers: Vec::new(),
            body: Vec::new(),
            timeout_ms: PROBE_TIMEOUT_MS,
        }) {
            let ctype = xss_resp
                .header("content-type")
                .unwrap_or("")
                .to_ascii_lowercase();
            let body = xss_resp.body_text();
            let looks_html = ctype.contains("text/html") || body.trim_start().starts_with('<');
            if looks_html && body.contains(XSS_CANARY) {
                findings.push(SecurityFinding {
                    id: "SEC-XSS-REFLECTED".to_string(),
                    category: "xss".to_string(),
                    severity: "high".to_string(),
                    title: "Unescaped query parameter reflected in HTML response".to_string(),
                    endpoint: xss_target.full_url(),
                    evidence: format!(
                        "HTTP {} reflected raw '{}' in HTML body",
                        xss_resp.status, XSS_CANARY
                    ),
                    remediation: "Contextually HTML-encode untrusted query parameters before rendering into markup and enforce a strict Content-Security-Policy.".to_string(),
                });
            }
        }

        // 4. SQL error / unhandled 500 stack trace canary
        let sqli_target = append_query_param(target, "id=1'%20OR%20'1'='1");
        probes_executed += 1;
        if let Ok(sqli_resp) = send_loopback_request(&LoopbackHttpRequest {
            method: HttpMethod::Get,
            target: sqli_target.clone(),
            headers: Vec::new(),
            body: Vec::new(),
            timeout_ms: PROBE_TIMEOUT_MS,
        }) {
            check_sql_or_stack_error(&sqli_target.full_url(), &sqli_resp, &mut findings);
        }
    }

    // 5. Path traversal rejection checks against root origin
    for trav_path in ["/../.env", "/..%2f..%2fCargo.toml"] {
        let trav_target = LoopbackTarget {
            host: base.host.clone(),
            port: base.port,
            path_and_query: trav_path.to_string(),
        };
        probes_executed += 1;
        if let Ok(resp) = send_loopback_request(&LoopbackHttpRequest {
            method: HttpMethod::Get,
            target: trav_target.clone(),
            headers: Vec::new(),
            body: Vec::new(),
            timeout_ms: PROBE_TIMEOUT_MS,
        }) && resp.status == 200
        {
            let body = resp.body_text();
            if !looks_like_html_fallback(&body) && looks_like_traversed_file(trav_path, &body) {
                findings.push(SecurityFinding {
                    id: "SEC-PATH-TRAVERSAL".to_string(),
                    category: "path_traversal".to_string(),
                    severity: "critical".to_string(),
                    title: "Path traversal probe returned sensitive file content".to_string(),
                    endpoint: trav_target.full_url(),
                    evidence: format!(
                        "HTTP 200 returned matching file signature on '{}' (content redacted)",
                        trav_path
                    ),
                    remediation: "Canonicalize static file paths and reject '..' segments before serving files from disk.".to_string(),
                });
            }
        }
    }

    // 6. Exposed sensitive dotfile paths
    for (dot_path, label) in [("/.env", "dotenv"), ("/.git/HEAD", "git_head")] {
        let dot_target = LoopbackTarget {
            host: base.host.clone(),
            port: base.port,
            path_and_query: dot_path.to_string(),
        };
        probes_executed += 1;
        if let Ok(resp) = send_loopback_request(&LoopbackHttpRequest {
            method: HttpMethod::Get,
            target: dot_target.clone(),
            headers: Vec::new(),
            body: Vec::new(),
            timeout_ms: PROBE_TIMEOUT_MS,
        }) && resp.status == 200
        {
            let body = resp.body_text();
            if !looks_like_html_fallback(&body)
                && let Some(sig) = match_dotfile_signature(label, &body)
            {
                findings.push(SecurityFinding {
                    id: "SEC-DOTFILE-EXPOSED".to_string(),
                    category: "dotfiles".to_string(),
                    severity: "critical".to_string(),
                    title: format!("Sensitive dotfile '{dot_path}' is publicly reachable"),
                    endpoint: dot_target.full_url(),
                    evidence: sig,
                    remediation: "Block dotfile prefixes ('/.env', '/.git/*') in web server routing and never serve repository root directly.".to_string(),
                });
            }
        }
    }

    let verdict = compute_verdict(&findings);
    Ok(SecurityProbeReport {
        target_url: base.full_url(),
        probes_executed,
        findings,
        verdict,
    })
}

fn check_security_headers(
    endpoint: &str,
    resp: &super::LoopbackHttpResponse,
    findings: &mut Vec<SecurityFinding>,
) {
    let csp = resp.header("content-security-policy");
    if csp.is_none_or(|v| v.trim().is_empty()) {
        findings.push(SecurityFinding {
            id: "SEC-HDR-CSP".to_string(),
            category: "headers".to_string(),
            severity: "medium".to_string(),
            title: "Missing Content-Security-Policy header".to_string(),
            endpoint: endpoint.to_string(),
            evidence: "Content-Security-Policy header absent on response".to_string(),
            remediation:
                "Configure a restrictive Content-Security-Policy (e.g. default-src 'self')."
                    .to_string(),
        });
    }

    let xcto = resp.header("x-content-type-options");
    if !xcto.is_some_and(|v| v.trim().eq_ignore_ascii_case("nosniff")) {
        findings.push(SecurityFinding {
            id: "SEC-HDR-NOSNIFF".to_string(),
            category: "headers".to_string(),
            severity: "low".to_string(),
            title: "Missing X-Content-Type-Options: nosniff header".to_string(),
            endpoint: endpoint.to_string(),
            evidence: "X-Content-Type-Options did not equal nosniff".into(),
            remediation: "Return 'X-Content-Type-Options: nosniff' on all HTTP responses."
                .to_string(),
        });
    }

    let has_xfo = resp
        .header("x-frame-options")
        .is_some_and(|v| !v.trim().is_empty());
    let has_frame_ancestors =
        csp.is_some_and(|v| v.to_ascii_lowercase().contains("frame-ancestors"));
    if !has_xfo && !has_frame_ancestors {
        findings.push(SecurityFinding {
            id: "SEC-HDR-FRAME".to_string(),
            category: "headers".to_string(),
            severity: "low".to_string(),
            title: "Missing clickjacking frame protection header".to_string(),
            endpoint: endpoint.to_string(),
            evidence: "Neither X-Frame-Options nor CSP frame-ancestors was present".to_string(),
            remediation:
                "Set 'X-Frame-Options: DENY' (or SAMEORIGIN) or include 'frame-ancestors' in CSP."
                    .to_string(),
        });
    }
}

fn check_cors_reflection(
    endpoint: &str,
    resp: &super::LoopbackHttpResponse,
    findings: &mut Vec<SecurityFinding>,
) {
    let Some(acao) = resp.header("access-control-allow-origin") else {
        return;
    };
    let acao_trimmed = acao.trim();
    let creds_true = resp
        .header("access-control-allow-credentials")
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("true"));

    if acao_trimmed.eq_ignore_ascii_case(EVIL_CORS_ORIGIN) {
        findings.push(SecurityFinding {
            id: "SEC-CORS-REFLECT".to_string(),
            category: "cors".to_string(),
            severity: "high".to_string(),
            title: "Arbitrary Origin reflected in Access-Control-Allow-Origin".to_string(),
            endpoint: endpoint.to_string(),
            evidence: format!(
                "Access-Control-Allow-Origin reflected untrusted '{EVIL_CORS_ORIGIN}' (credentials={creds_true})"
            ),
            remediation: "Validate Origin against an explicit allowlist instead of reflecting the request Origin header.".to_string(),
        });
    } else if acao_trimmed == "*" && creds_true {
        findings.push(SecurityFinding {
            id: "SEC-CORS-WILDCARD-CREDS".to_string(),
            category: "cors".to_string(),
            severity: "high".to_string(),
            title: "Wildcard CORS combined with Access-Control-Allow-Credentials".to_string(),
            endpoint: endpoint.to_string(),
            evidence:
                "Access-Control-Allow-Origin: * with Access-Control-Allow-Credentials: true"
                    .to_string(),
            remediation:
                "Never combine wildcard Access-Control-Allow-Origin with credentials; restrict to explicit origins."
                    .to_string(),
        });
    } else if acao_trimmed == "*" {
        findings.push(SecurityFinding {
            id: "SEC-CORS-WILDCARD".to_string(),
            category: "cors".to_string(),
            severity: "low".to_string(),
            title: "Permissive wildcard Access-Control-Allow-Origin".to_string(),
            endpoint: endpoint.to_string(),
            evidence: "Access-Control-Allow-Origin: *".to_string(),
            remediation:
                "Restrict Access-Control-Allow-Origin to trusted local/application origins unless endpoint is intentionally public."
                    .to_string(),
        });
    }
}

fn check_sql_or_stack_error(
    endpoint: &str,
    resp: &super::LoopbackHttpResponse,
    findings: &mut Vec<SecurityFinding>,
) {
    let body = resp.body_text();
    let sql_markers = [
        "SQLITE_ERROR",
        "syntax error at or near",
        "You have an error in your SQL syntax",
        "PostgreSQL query failed",
        "Unclosed quotation mark after the character string",
        "ORA-00933",
    ];
    if let Some(marker) = sql_markers.iter().find(|&&m| body.contains(m)) {
        findings.push(SecurityFinding {
            id: "SEC-SQL-ERROR-LEAK".to_string(),
            category: "sqli".to_string(),
            severity: "high".to_string(),
            title: "Database syntax error leaked in HTTP response".to_string(),
            endpoint: endpoint.to_string(),
            evidence: format!("HTTP {} contained SQL error signature '{marker}'", resp.status),
            remediation: "Use parameterized queries/prepared statements exclusively and suppress raw database error details from HTTP responses.".to_string(),
        });
        return;
    }

    let stack_markers = [
        "Traceback (most recent call last)",
        "panicked at ",
        "Exception in thread ",
        "ReferenceError:",
    ];
    if resp.status >= 500
        && let Some(marker) = stack_markers.iter().find(|&&m| body.contains(m))
    {
        findings.push(SecurityFinding {
            id: "SEC-STACK-TRACE-500".to_string(),
            category: "sqli".to_string(),
            severity: "medium".to_string(),
            title: "Unhandled HTTP 500 stack trace exposed".to_string(),
            endpoint: endpoint.to_string(),
            evidence: format!("HTTP {} exposed stack trace marker '{marker}'", resp.status),
            remediation: "Return structured generic error payloads on 500 responses and log stack traces server-side only.".to_string(),
        });
    }
}

fn append_query_param(target: &LoopbackTarget, kv: &str) -> LoopbackTarget {
    let sep = if target.path_and_query.contains('?') {
        '&'
    } else {
        '?'
    };
    LoopbackTarget {
        host: target.host.clone(),
        port: target.port,
        path_and_query: format!("{}{sep}{kv}", target.path_and_query),
    }
}

fn looks_like_html_fallback(body: &str) -> bool {
    let lower = body.trim_start().to_ascii_lowercase();
    lower.starts_with("<!doctype html") || lower.starts_with("<html")
}

fn looks_like_traversed_file(trav_path: &str, body: &str) -> bool {
    if trav_path.contains("Cargo.toml") {
        body.contains("[package]") && body.contains("name =")
    } else {
        body.lines().any(is_dotenv_assignment_line)
    }
}

fn match_dotfile_signature(label: &str, body: &str) -> Option<String> {
    match label {
        "git_head" => {
            let first = body.lines().next().unwrap_or("").trim();
            if first.starts_with("ref: refs/") {
                Some(format!("HTTP 200 exposed Git HEAD reference '{first}'"))
            } else if first.len() == 40 && first.bytes().all(|b| b.is_ascii_hexdigit()) {
                Some("HTTP 200 exposed detached 40-char Git HEAD commit OID".to_string())
            } else {
                None
            }
        }
        "dotenv" => {
            for line in body.lines() {
                if is_dotenv_assignment_line(line) {
                    let (k, v) = line.split_once('=').unwrap_or(("KEY", ""));
                    return Some(format!(
                        "HTTP 200 exposed .env assignment {}={}",
                        k.trim(),
                        redact_secret_token(v.trim())
                    ));
                }
            }
            None
        }
        _ => None,
    }
}

fn is_dotenv_assignment_line(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return false;
    }
    let stripped = trimmed.strip_prefix("export ").unwrap_or(trimmed).trim();
    let Some((k, _)) = stripped.split_once('=') else {
        return false;
    };
    let key = k.trim();
    !key.is_empty()
        && key
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
        && key.bytes().any(|b| b.is_ascii_uppercase())
}

fn compute_verdict(findings: &[SecurityFinding]) -> String {
    if findings
        .iter()
        .any(|f| matches!(f.severity.as_str(), "critical" | "high"))
    {
        "FAIL".to_string()
    } else if !findings.is_empty() {
        "WARN".to_string()
    } else {
        "PASS".to_string()
    }
}
