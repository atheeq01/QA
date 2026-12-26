use crate::{backend_logs::parsers::parse_log_chunk, browser::cdp::CdpEvent, gitops::func_diff};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeScope {
    pub repository: String,
    pub commit: String,
    pub build: String,
    pub environment: String,
    pub run_id: String,
}

#[derive(Clone, Debug)]
pub struct HttpObservation {
    scope: RuntimeScope,
    request_id: String,
    method: String,
    path: String,
    source_path: String,
}

#[derive(Clone, Debug)]
pub struct RuntimeTrace {
    pub(super) scope: RuntimeScope,
    pub(super) request_id: String,
    pub(super) method: String,
    pub(super) path: String,
    pub(super) source_path: String,
}

impl RuntimeScope {
    pub fn for_repository(
        repo: &std::path::Path,
        commit: &str,
        build: &str,
        environment: &str,
        run_id: &str,
    ) -> Result<Self, String> {
        let root = std::fs::canonicalize(repo).map_err(|error| error.to_string())?;
        let commit = func_diff::resolve_commit_oid_local(&root, commit)?;
        if !hex_digest(build, 64) || !safe_label(environment) {
            return Err(
                "Runtime evidence needs a build digest and bounded environment label.".into(),
            );
        }
        crate::runtime::validate_run_id(run_id)?;
        Ok(Self {
            repository: crate::source_graph::knowledge::digest(root.to_string_lossy().as_bytes()),
            commit: commit.as_str().into(),
            build: build.into(),
            environment: environment.into(),
            run_id: run_id.into(),
        })
    }
}

impl HttpObservation {
    /// Use a first-party CDP session and the approved origin of the run.
    pub fn from_cdp(
        scope: RuntimeScope,
        event: &CdpEvent,
        approved_loopback_port: u16,
        source_path: &str,
    ) -> Result<Self, String> {
        validate_scope(&scope)?;
        let source_path = func_diff::normalize_repo_rel_path(source_path)?;
        if event.method != "Network.requestWillBeSent" || approved_loopback_port == 0 {
            return Err("The CDP event is not a scoped network request.".into());
        }
        let request = event
            .params
            .get("request")
            .ok_or("CDP request details are missing.")?;
        let origin = format!("http://127.0.0.1:{approved_loopback_port}");
        let path = request["url"]
            .as_str()
            .and_then(|url| url.strip_prefix(&origin))
            .and_then(sanitized_path)
            .ok_or("CDP request is outside the approved origin or has an unsupported path.")?;
        let method = request["method"]
            .as_str()
            .filter(|method| is_method(method))
            .ok_or("CDP request has no supported HTTP method.")?;
        let headers = request["headers"]
            .as_object()
            .ok_or("CDP request headers are missing.")?;
        let mut ids = headers
            .iter()
            .filter(|(key, _)| key.eq_ignore_ascii_case("x-request-id"));
        let request_id = ids
            .next()
            .and_then(|(_, val)| val.as_str())
            .filter(|id| safe_label(id))
            .ok_or("CDP request lacks a safe correlation ID.")?;
        if ids.next().is_some() {
            return Err("CDP request has ambiguous correlation IDs.".into());
        }
        Ok(Self {
            scope,
            request_id: request_id.into(),
            method: method.into(),
            path: path.into(),
            source_path,
        })
    }
}

/// Join detached observations using exact project, commit, build, environment and run identity.
/// Only the method, path and correlation ID leave this function.
pub fn correlate(
    expected: &RuntimeScope,
    request: &HttpObservation,
    log_scope: &RuntimeScope,
    log_text: &str,
) -> Result<RuntimeTrace, String> {
    validate_scope(expected)?;
    if &request.scope != expected || log_scope != expected {
        return Err("Runtime observations have different repository, commit, build, environment or run identities.".into());
    }
    if log_text.is_empty() || log_text.len() > 256 * 1024 {
        return Err("Runtime log evidence is missing or exceeds its bound.".into());
    }
    let (events, _) = parse_log_chunk(log_text, None, Some(&request.request_id));
    let mut matches = events.iter().filter(|event| {
        event.http_method.as_deref() == Some(&request.method)
            && event.http_path.as_deref().and_then(sanitized_path) == Some(&request.path)
            && event.request_id.as_deref() == Some(&request.request_id)
    });
    if matches.next().is_none() || matches.next().is_some() {
        return Err("Backend log correlation is missing or ambiguous.".into());
    }
    Ok(RuntimeTrace {
        scope: expected.clone(),
        request_id: request.request_id.clone(),
        method: request.method.clone(),
        path: request.path.clone(),
        source_path: request.source_path.clone(),
    })
}

fn validate_scope(scope: &RuntimeScope) -> Result<(), String> {
    if !hex_digest(&scope.repository, 64)
        || !hex_digest(&scope.commit, 40)
        || !hex_digest(&scope.build, 64)
        || !safe_label(&scope.environment)
    {
        return Err("Runtime evidence has incomplete identity.".into());
    }
    crate::runtime::validate_run_id(&scope.run_id)
}

fn hex_digest(value: &str, width: usize) -> bool {
    value.len() == width && value.bytes().all(|b| b.is_ascii_hexdigit())
}

fn safe_label(value: &str) -> bool {
    (1..=80).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

fn is_method(value: &str) -> bool {
    matches!(
        value,
        "GET" | "HEAD" | "POST" | "PUT" | "PATCH" | "DELETE" | "OPTIONS"
    )
}

fn sanitized_path(value: &str) -> Option<&str> {
    let path = value.split(['?', '#']).next()?;
    (path.starts_with('/')
        && !path.starts_with("//")
        && path.len() <= 160
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/_-.~:".contains(&b)))
    .then_some(path)
}
