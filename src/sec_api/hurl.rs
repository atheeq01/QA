use super::{
    HttpMethod, LoopbackHttpRequest, LoopbackHttpResponse, parse_loopback_base_url,
    resolve_loopback_target, send_loopback_request,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

pub const MAX_HURL_SCRIPT_BYTES: usize = 256 * 1024;
pub const MAX_HURL_STEPS: usize = 64;
const HURL_REQUEST_TIMEOUT_MS: u64 = 5_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HurlAssertionResult {
    pub expression: String,
    pub passed: bool,
    pub actual: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HurlStepResult {
    pub step_index: usize,
    pub method: String,
    pub url: String,
    pub status: u16,
    pub expected_status: Option<u16>,
    pub duration_ms: u64,
    pub captures: BTreeMap<String, String>,
    pub assertions: Vec<HurlAssertionResult>,
    pub passed: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HurlRunReport {
    pub base_url: String,
    pub total_steps: usize,
    pub passed_steps: usize,
    pub passed: bool,
    pub steps: Vec<HurlStepResult>,
}

#[derive(Debug, Clone)]
struct ParsedHurlStep {
    method: HttpMethod,
    raw_target: String,
    headers: Vec<(String, String)>,
    body_lines: Vec<String>,
    expected_status: Option<u16>,
    captures: Vec<(String, CaptureSpec)>,
    asserts: Vec<String>,
}

#[derive(Debug, Clone)]
enum CaptureSpec {
    JsonPath(String),
    Header(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SectionMode {
    Headers,
    Body,
    AfterHttp,
    Captures,
    Asserts,
}

/// Executes a multi-step plain-text Hurl-style HTTP integration suite strictly against loopback targets.
pub fn run_hurl_suite(base_url: &str, hurl_text: &str) -> Result<HurlRunReport, String> {
    let base = parse_loopback_base_url(base_url)?;
    if hurl_text.len() > MAX_HURL_SCRIPT_BYTES {
        return Err(format!(
            "Hurl script size ({} bytes) exceeds {MAX_HURL_SCRIPT_BYTES} byte limit",
            hurl_text.len()
        ));
    }

    let parsed_steps = parse_hurl_script(hurl_text)?;
    if parsed_steps.is_empty() {
        return Err("Hurl script contains no HTTP request steps".to_string());
    }
    if parsed_steps.len() > MAX_HURL_STEPS {
        return Err(format!(
            "Hurl script has {} steps, exceeding limit of {MAX_HURL_STEPS}",
            parsed_steps.len()
        ));
    }

    let mut vars: BTreeMap<String, String> = BTreeMap::new();
    let mut results: Vec<HurlStepResult> = Vec::with_capacity(parsed_steps.len());

    for (idx, step) in parsed_steps.iter().enumerate() {
        let interpolated_target = interpolate_vars(&step.raw_target, &vars)?;
        let resolved_target = resolve_loopback_target(&base, &interpolated_target)?;

        let mut headers = Vec::with_capacity(step.headers.len());
        for (k, v) in &step.headers {
            headers.push((k.clone(), interpolate_vars(v, &vars)?));
        }

        let raw_body = step.body_lines.join("\n");
        let body_text = if raw_body.trim().is_empty() {
            String::new()
        } else {
            interpolate_vars(raw_body.trim(), &vars)?
        };

        let req = LoopbackHttpRequest {
            method: step.method,
            target: resolved_target.clone(),
            headers,
            body: body_text.into_bytes(),
            timeout_ms: HURL_REQUEST_TIMEOUT_MS,
        };

        let resp = match send_loopback_request(&req) {
            Ok(r) => r,
            Err(err) => {
                // Propagate policy violations immediately; record transport failures as step failures.
                if err == super::LOOPBACK_ONLY_ERR {
                    return Err(err);
                }
                results.push(HurlStepResult {
                    step_index: idx + 1,
                    method: step.method.as_str().to_string(),
                    url: resolved_target.full_url(),
                    status: 0,
                    expected_status: step.expected_status,
                    duration_ms: 0,
                    captures: BTreeMap::new(),
                    assertions: Vec::new(),
                    passed: false,
                    error: Some(err),
                });
                continue;
            }
        };

        let resp_body_str = resp.body_text();
        let parsed_json: Option<Value> = serde_json::from_str(&resp_body_str).ok();

        let mut step_captures = BTreeMap::new();
        let mut step_error: Option<String> = None;

        for (var_name, spec) in &step.captures {
            match extract_capture(spec, &resp, parsed_json.as_ref()) {
                Some(val) => {
                    vars.insert(var_name.clone(), val.clone());
                    step_captures.insert(var_name.clone(), val);
                }
                None => {
                    step_error = Some(format!("failed capturing variable '{var_name}'"));
                }
            }
        }

        let mut assertions = Vec::new();
        if let Some(exp_status) = step.expected_status {
            assertions.push(HurlAssertionResult {
                expression: format!("HTTP {exp_status}"),
                passed: resp.status == exp_status,
                actual: resp.status.to_string(),
            });
        }

        for raw_assert in &step.asserts {
            let interpolated_assert = interpolate_vars(raw_assert, &vars)?;
            let assertion_res = evaluate_assertion(
                &interpolated_assert,
                &resp,
                &resp_body_str,
                parsed_json.as_ref(),
            )?;
            assertions.push(assertion_res);
        }

        let all_asserts_ok = assertions.iter().all(|a| a.passed);
        let step_passed = step_error.is_none() && all_asserts_ok;

        results.push(HurlStepResult {
            step_index: idx + 1,
            method: step.method.as_str().to_string(),
            url: resolved_target.full_url(),
            status: resp.status,
            expected_status: step.expected_status,
            duration_ms: resp.duration_ms,
            captures: step_captures,
            assertions,
            passed: step_passed,
            error: step_error,
        });
    }

    let passed_steps = results.iter().filter(|s| s.passed).count();
    let total_steps = results.len();
    Ok(HurlRunReport {
        base_url: base.full_url(),
        total_steps,
        passed_steps,
        passed: passed_steps == total_steps,
        steps: results,
    })
}

fn parse_hurl_script(script: &str) -> Result<Vec<ParsedHurlStep>, String> {
    let mut steps: Vec<ParsedHurlStep> = Vec::new();
    let mut current: Option<(ParsedHurlStep, SectionMode)> = None;

    for (line_idx, raw_line) in script.lines().enumerate() {
        let line_no = line_idx + 1;
        let trimmed = raw_line.trim();

        if trimmed.starts_with('#') {
            continue;
        }

        if let Some((method, target)) = parse_method_line(trimmed) {
            if let Some((finished, _)) = current.take() {
                steps.push(finished);
            }
            current = Some((
                ParsedHurlStep {
                    method,
                    raw_target: target.to_string(),
                    headers: Vec::new(),
                    body_lines: Vec::new(),
                    expected_status: None,
                    captures: Vec::new(),
                    asserts: Vec::new(),
                },
                SectionMode::Headers,
            ));
            continue;
        }

        let Some((step, mode)) = current.as_mut() else {
            if trimmed.is_empty() {
                continue;
            }
            return Err(format!(
                "Hurl parse error on line {line_no}: expected '<METHOD> <url>', found '{trimmed}'"
            ));
        };

        if let Some(code) = parse_http_status_line(trimmed) {
            step.expected_status = Some(code);
            *mode = SectionMode::AfterHttp;
            continue;
        }
        if trimmed.eq_ignore_ascii_case("[Captures]") {
            *mode = SectionMode::Captures;
            continue;
        }
        if trimmed.eq_ignore_ascii_case("[Asserts]") {
            *mode = SectionMode::Asserts;
            continue;
        }

        match *mode {
            SectionMode::Headers => {
                if trimmed.is_empty() {
                    *mode = SectionMode::Body;
                } else if trimmed.starts_with('{') || trimmed.starts_with('[') {
                    step.body_lines.push(raw_line.to_string());
                    *mode = SectionMode::Body;
                } else if let Some((k, v)) = parse_header_line(trimmed) {
                    step.headers.push((k, v));
                } else {
                    step.body_lines.push(raw_line.to_string());
                    *mode = SectionMode::Body;
                }
            }
            SectionMode::Body => {
                step.body_lines.push(raw_line.to_string());
            }
            SectionMode::AfterHttp => {
                if !trimmed.is_empty() {
                    return Err(format!(
                        "Hurl parse error on line {line_no}: unexpected line '{trimmed}' after HTTP status (expected [Captures], [Asserts], or next request)"
                    ));
                }
            }
            SectionMode::Captures => {
                if trimmed.is_empty() {
                    continue;
                }
                let (name, spec) = parse_capture_line(trimmed, line_no)?;
                step.captures.push((name, spec));
            }
            SectionMode::Asserts => {
                if trimmed.is_empty() {
                    continue;
                }
                step.asserts.push(trimmed.to_string());
            }
        }
    }

    if let Some((finished, _)) = current {
        steps.push(finished);
    }

    Ok(steps)
}

fn parse_method_line(trimmed: &str) -> Option<(HttpMethod, &str)> {
    let (first, rest) = trimmed.split_once(char::is_whitespace)?;
    let method = match first {
        "GET" => HttpMethod::Get,
        "POST" => HttpMethod::Post,
        "PUT" => HttpMethod::Put,
        "DELETE" => HttpMethod::Delete,
        _ => return None,
    };
    let target = rest.trim();
    if target.is_empty() {
        return None;
    }
    Some((method, target))
}

fn parse_http_status_line(trimmed: &str) -> Option<u16> {
    let rest = trimmed
        .strip_prefix("HTTP/1.1 ")
        .or_else(|| trimmed.strip_prefix("HTTP/1.0 "))
        .or_else(|| trimmed.strip_prefix("HTTP/* "))
        .or_else(|| trimmed.strip_prefix("HTTP "))?;
    let code_str = rest.trim();
    if code_str.len() == 3 && code_str.bytes().all(|b| b.is_ascii_digit()) {
        code_str.parse::<u16>().ok()
    } else {
        None
    }
}

fn parse_header_line(trimmed: &str) -> Option<(String, String)> {
    let (k, v) = trimmed.split_once(':')?;
    let key = k.trim();
    if key.is_empty()
        || !key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return None;
    }
    Some((key.to_string(), v.trim().to_string()))
}

fn parse_capture_line(trimmed: &str, line_no: usize) -> Result<(String, CaptureSpec), String> {
    let Some((raw_var, raw_expr)) = trimmed.split_once(':') else {
        return Err(format!(
            "Hurl capture error on line {line_no}: expected '<var>: jsonpath <expr>' or '<var>: header <Name>'"
        ));
    };
    let var_name = raw_var.trim();
    if var_name.is_empty()
        || !var_name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return Err(format!(
            "Hurl capture error on line {line_no}: invalid variable name '{var_name}'"
        ));
    }

    let expr = raw_expr.trim();
    if let Some(jp) = expr.strip_prefix("jsonpath ") {
        let path = unquote(jp.trim()).to_string();
        if !path.starts_with('$') {
            return Err(format!(
                "Hurl capture error on line {line_no}: jsonpath '{path}' must start with '$'"
            ));
        }
        Ok((var_name.to_string(), CaptureSpec::JsonPath(path)))
    } else if let Some(hdr) = expr.strip_prefix("header ") {
        let header_name = unquote(hdr.trim()).to_string();
        if header_name.is_empty() {
            return Err(format!(
                "Hurl capture error on line {line_no}: empty header name"
            ));
        }
        Ok((var_name.to_string(), CaptureSpec::Header(header_name)))
    } else {
        Err(format!(
            "Hurl capture error on line {line_no}: unsupported capture source '{expr}'"
        ))
    }
}

fn interpolate_vars(input: &str, vars: &BTreeMap<String, String>) -> Result<String, String> {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(open_idx) = rest.find("{{") {
        out.push_str(&rest[..open_idx]);
        let after_open = &rest[open_idx + 2..];
        let Some(close_idx) = after_open.find("}}") else {
            return Err(format!("unclosed template placeholder in '{input}'"));
        };
        let key = after_open[..close_idx].trim();
        let val = vars
            .get(key)
            .ok_or_else(|| format!("undefined Hurl capture variable '{{{{{key}}}}}'"))?;
        out.push_str(val);
        rest = &after_open[close_idx + 2..];
    }
    out.push_str(rest);
    Ok(out)
}

fn extract_capture(
    spec: &CaptureSpec,
    resp: &LoopbackHttpResponse,
    json: Option<&Value>,
) -> Option<String> {
    match spec {
        CaptureSpec::Header(name) => resp.header(name).map(str::to_string),
        CaptureSpec::JsonPath(path) => {
            let root = json?;
            let found = eval_jsonpath(root, path)?;
            Some(value_to_scalar_string(found))
        }
    }
}

fn value_to_scalar_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "null".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}

fn eval_jsonpath<'a>(root: &'a Value, path: &str) -> Option<&'a Value> {
    let trimmed = unquote(path.trim());
    if trimmed == "$" {
        return Some(root);
    }
    let tail = trimmed
        .strip_prefix("$.")
        .or_else(|| trimmed.strip_prefix('$'))?;
    let mut current = root;
    for raw_seg in tail.split('.') {
        if raw_seg.is_empty() {
            continue;
        }
        if let Some((field, bracket_rest)) = raw_seg.split_once('[') {
            if !field.is_empty() {
                current = current.get(field)?;
            }
            let idx_str = bracket_rest.strip_suffix(']')?;
            let idx = idx_str.parse::<usize>().ok()?;
            current = current.get(idx)?;
        } else if let Ok(idx) = raw_seg.parse::<usize>()
            && current.is_array()
        {
            current = current.get(idx)?;
        } else {
            current = current.get(raw_seg)?;
        }
    }
    Some(current)
}

fn evaluate_assertion(
    expr: &str,
    resp: &LoopbackHttpResponse,
    body_text: &str,
    json: Option<&Value>,
) -> Result<HurlAssertionResult, String> {
    let trimmed = expr.trim();

    if let Some(rhs) = trimmed.strip_prefix("status ==") {
        let expected: u16 = rhs
            .trim()
            .parse()
            .map_err(|_| format!("invalid status assertion '{trimmed}'"))?;
        return Ok(HurlAssertionResult {
            expression: trimmed.to_string(),
            passed: resp.status == expected,
            actual: resp.status.to_string(),
        });
    }
    if let Some(rhs) = trimmed.strip_prefix("status !=") {
        let expected: u16 = rhs
            .trim()
            .parse()
            .map_err(|_| format!("invalid status assertion '{trimmed}'"))?;
        return Ok(HurlAssertionResult {
            expression: trimmed.to_string(),
            passed: resp.status != expected,
            actual: resp.status.to_string(),
        });
    }

    if let Some(rhs) = trimmed.strip_prefix("body contains ") {
        let needle = unquote(rhs.trim());
        let passed = body_text.contains(needle);
        return Ok(HurlAssertionResult {
            expression: trimmed.to_string(),
            passed,
            actual: format!("body_len={}", body_text.len()),
        });
    }
    if let Some(rhs) = trimmed
        .strip_prefix("body not_contains ")
        .or_else(|| trimmed.strip_prefix("body not contains "))
    {
        let needle = unquote(rhs.trim());
        let passed = !body_text.contains(needle);
        return Ok(HurlAssertionResult {
            expression: trimmed.to_string(),
            passed,
            actual: format!("body_len={}", body_text.len()),
        });
    }

    if let Some(rest) = trimmed.strip_prefix("duration_ms <=") {
        let limit: u64 = rest
            .trim()
            .parse()
            .map_err(|_| format!("invalid duration_ms assertion '{trimmed}'"))?;
        return Ok(HurlAssertionResult {
            expression: trimmed.to_string(),
            passed: resp.duration_ms <= limit,
            actual: format!("{}ms", resp.duration_ms),
        });
    }
    if let Some(rest) = trimmed.strip_prefix("duration_ms <") {
        let limit: u64 = rest
            .trim()
            .parse()
            .map_err(|_| format!("invalid duration_ms assertion '{trimmed}'"))?;
        return Ok(HurlAssertionResult {
            expression: trimmed.to_string(),
            passed: resp.duration_ms < limit,
            actual: format!("{}ms", resp.duration_ms),
        });
    }

    if let Some(rest) = trimmed.strip_prefix("header ") {
        let (hdr_name, predicate) = split_quoted_or_token(rest)?;
        let actual_val = resp.header(hdr_name).unwrap_or("");
        if let Some(rhs) = predicate.strip_prefix("contains ") {
            let needle = unquote(rhs.trim());
            return Ok(HurlAssertionResult {
                expression: trimmed.to_string(),
                passed: actual_val.contains(needle),
                actual: actual_val.to_string(),
            });
        }
        if let Some(rhs) = predicate.strip_prefix("==") {
            let expected = unquote(rhs.trim());
            return Ok(HurlAssertionResult {
                expression: trimmed.to_string(),
                passed: actual_val == expected,
                actual: actual_val.to_string(),
            });
        }
        return Err(format!("unsupported header assertion '{trimmed}'"));
    }

    if let Some(rest) = trimmed.strip_prefix("jsonpath ") {
        let (jp, predicate) = split_quoted_or_token(rest)?;
        let resolved = json.and_then(|root| eval_jsonpath(root, jp));
        let actual_str = resolved
            .map(value_to_scalar_string)
            .unwrap_or_else(|| "<missing>".to_string());

        if let Some(rhs) = predicate.strip_prefix("==") {
            let expected_raw = rhs.trim();
            let passed = match resolved {
                Some(v) => json_value_matches_literal(v, expected_raw),
                None => expected_raw == "null",
            };
            return Ok(HurlAssertionResult {
                expression: trimmed.to_string(),
                passed,
                actual: actual_str,
            });
        }
        if let Some(rhs) = predicate.strip_prefix("!=") {
            let expected_raw = rhs.trim();
            let passed = match resolved {
                Some(v) => !json_value_matches_literal(v, expected_raw),
                None => expected_raw != "null",
            };
            return Ok(HurlAssertionResult {
                expression: trimmed.to_string(),
                passed,
                actual: actual_str,
            });
        }
        if let Some(rhs) = predicate.strip_prefix("contains ") {
            let needle = unquote(rhs.trim());
            let passed = resolved.is_some() && actual_str.contains(needle);
            return Ok(HurlAssertionResult {
                expression: trimmed.to_string(),
                passed,
                actual: actual_str,
            });
        }
        return Err(format!("unsupported jsonpath assertion '{trimmed}'"));
    }

    Err(format!("unsupported Hurl assertion '{trimmed}'"))
}

fn json_value_matches_literal(val: &Value, raw_expected: &str) -> bool {
    if (raw_expected.starts_with('"') && raw_expected.ends_with('"'))
        || (raw_expected.starts_with('\'') && raw_expected.ends_with('\''))
    {
        return val.as_str() == Some(unquote(raw_expected));
    }
    match raw_expected {
        "true" => val.as_bool() == Some(true),
        "false" => val.as_bool() == Some(false),
        "null" => val.is_null(),
        _ => {
            if let Ok(expected_json) = serde_json::from_str::<Value>(raw_expected) {
                val == &expected_json
            } else {
                value_to_scalar_string(val) == raw_expected
            }
        }
    }
}

fn split_quoted_or_token(input: &str) -> Result<(&str, &str), String> {
    let trimmed = input.trim();
    if let Some(after_quote) = trimmed.strip_prefix('"') {
        let close = after_quote
            .find('"')
            .ok_or_else(|| format!("unclosed quote in '{input}'"))?;
        let token = &after_quote[..close];
        let rest = after_quote[close + 1..].trim();
        Ok((token, rest))
    } else if let Some((tok, rest)) = trimmed.split_once(char::is_whitespace) {
        Ok((tok, rest.trim()))
    } else {
        Err(format!("incomplete assertion expression '{input}'"))
    }
}

fn unquote(raw: &str) -> &str {
    if raw.len() >= 2
        && ((raw.starts_with('"') && raw.ends_with('"'))
            || (raw.starts_with('\'') && raw.ends_with('\'')))
    {
        &raw[1..raw.len() - 1]
    } else {
        raw
    }
}
