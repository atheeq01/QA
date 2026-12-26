//! Resilient Gemini Embedding 001 client and background indexing control.

use super::chunker::estimate_tokens;
use crate::agent::provider::{REPORT_EMBEDDING_DIMENSIONS, REPORT_EMBEDDING_MODEL};
use crate::ai::scrub_secret;
use crate::ai::transport::{HttpEndpoint, HttpTransportError, post_json_with_retry_after};
use crate::run_progress::RunProgress;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

pub const GEMINI_MAX_INPUT_TOKENS: usize = 2_048;
pub const DEFAULT_BATCH_SIZE: usize = 16;
pub const DEFAULT_MAX_CONCURRENCY: usize = 2;
pub const DEFAULT_MAX_RETRIES: usize = 4;
pub const DEFAULT_REQUEST_BUDGET: usize = 250;

#[derive(Debug, Clone)]
pub struct EmbeddingClientConfig {
    pub model: String,
    pub dimensions: usize,
    pub batch_size: usize,
    pub max_concurrency: usize,
    pub max_retries: usize,
    pub max_requests_per_run: usize,
    pub base_backoff_ms: u64,
    pub max_backoff_ms: u64,
}

impl Default for EmbeddingClientConfig {
    fn default() -> Self {
        Self {
            model: REPORT_EMBEDDING_MODEL.to_string(),
            dimensions: REPORT_EMBEDDING_DIMENSIONS,
            batch_size: DEFAULT_BATCH_SIZE,
            max_concurrency: DEFAULT_MAX_CONCURRENCY,
            max_retries: DEFAULT_MAX_RETRIES,
            max_requests_per_run: DEFAULT_REQUEST_BUDGET,
            base_backoff_ms: 500,
            max_backoff_ms: 16_000,
        }
    }
}

impl EmbeddingClientConfig {
    pub fn from_env() -> Self {
        let mut cfg = Self::default();
        if let Ok(val) = std::env::var("QA_EMBEDDING_MAX_CONCURRENCY")
            && let Ok(n) = val.trim().parse::<usize>()
        {
            cfg.max_concurrency = n.clamp(1, 4);
        }
        if let Ok(val) = std::env::var("QA_EMBEDDING_REQUEST_BUDGET")
            && let Ok(n) = val.trim().parse::<usize>()
        {
            cfg.max_requests_per_run = n.clamp(1, 5_000);
        }
        if let Ok(val) = std::env::var("QA_EMBEDDING_BATCH_SIZE")
            && let Ok(n) = val.trim().parse::<usize>()
        {
            cfg.batch_size = n.clamp(1, 64);
        }
        cfg
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct EmbeddingConnectionStatus {
    pub key_configured: bool,
    pub ok: bool,
    pub model: String,
    pub dimensions: usize,
    pub message: String,
}

#[derive(Debug)]
pub struct EmbedBatchOutcome {
    pub vectors: Vec<Vec<f32>>,
    pub api_requests: usize,
}

#[derive(Default)]
pub struct WorkspaceIndexingControl {
    mutation: Mutex<()>,
    paused: AtomicBool,
    cancelled: AtomicBool,
}

impl WorkspaceIndexingControl {
    pub(super) fn begin_mutation(&self) -> Result<std::sync::MutexGuard<'_, ()>, String> {
        self.mutation.try_lock().map_err(|_| {
            "The report index is busy. Try again when the current change finishes.".into()
        })
    }

    pub fn pause(&self) {
        self.paused.store(true, Ordering::SeqCst);
    }

    pub fn resume(&self) {
        self.paused.store(false, Ordering::SeqCst);
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    pub fn reset(&self) {
        self.paused.store(false, Ordering::SeqCst);
        self.cancelled.store(false, Ordering::SeqCst);
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst)
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

static WORKSPACE_CONTROLS: OnceLock<Mutex<HashMap<String, Arc<WorkspaceIndexingControl>>>> =
    OnceLock::new();

pub fn control_for_workspace(workspace_id: &str) -> Arc<WorkspaceIndexingControl> {
    let map = WORKSPACE_CONTROLS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = map.lock().unwrap_or_else(|e| e.into_inner());
    guard
        .entry(workspace_id.to_string())
        .or_insert_with(|| Arc::new(WorkspaceIndexingControl::default()))
        .clone()
}

const EMBEDDING_KEY_ENV: &str = "QA_GEMINI_EMBEDDING_API_KEY";
fn gemini_api_key() -> Result<String, &'static str> {
    let read_key = |name| {
        std::env::var(name)
            .ok()
            .filter(|value| !value.trim().is_empty())
            .or_else(|| crate::ai::repo_dotenv_value(name))
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    };
    read_key(EMBEDDING_KEY_ENV)
        .or_else(|| read_key("GEMINI_API_KEY"))
        .ok_or("Save a Gemini API key in Report Search & Embeddings.")
}

pub fn save_api_key(api_key: &str) -> Result<(), String> {
    crate::ai::save_repo_dotenv_secret(EMBEDDING_KEY_ENV, api_key)
}

pub fn has_gemini_api_key() -> bool {
    gemini_api_key().is_ok()
}

fn resolve_gemini_key_and_endpoint(
    model: &str,
    batch: bool,
) -> Result<(String, HttpEndpoint), String> {
    let key = gemini_api_key()?;
    let suffix = if batch {
        format!("/models/{model}:batchEmbedContents")
    } else {
        format!("/models/{model}:embedContent")
    };
    let endpoint = if let Some(base) = std::env::var("QA_GEMINI_API_BASE")
        .ok()
        .filter(|s| !s.trim().is_empty())
        && let Ok(parsed) = parse_loopback_base(&base, &suffix)
    {
        parsed
    } else {
        HttpEndpoint::Https {
            host: "generativelanguage.googleapis.com".into(),
            port: 443,
            path: format!("/v1beta{suffix}"),
        }
    };
    Ok((key, endpoint))
}

fn parse_loopback_base(base: &str, suffix: &str) -> Result<HttpEndpoint, String> {
    let trimmed = base.trim().trim_end_matches('/');
    let rest = trimmed
        .strip_prefix("http://")
        .ok_or("Only http:// loopback override is supported")?;
    let (host_port, base_path) = match rest.split_once('/') {
        Some((hp, p)) => (hp, format!("/{}", p.trim_end_matches('/'))),
        None => (rest, String::new()),
    };
    let addr: std::net::SocketAddr = host_port
        .parse()
        .map_err(|_| "Invalid loopback socket address")?;
    if !addr.ip().is_loopback() {
        return Err("QA_GEMINI_API_BASE override must be loopback".into());
    }
    Ok(HttpEndpoint::LoopbackHttp {
        addr,
        host_header: host_port.to_string(),
        path: format!("{base_path}{suffix}"),
    })
}

/// Deterministic pseudo-random jitter in `[0, max_jitter_ms]` without extra dependencies.
fn jitter_ms(attempt: usize, seed_len: usize, max_jitter_ms: u64) -> u64 {
    if max_jitter_ms == 0 {
        return 0;
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0_u64, |d| d.subsec_nanos() as u64);
    let mixed = nanos ^ ((attempt as u64).wrapping_mul(2_654_435_761)) ^ (seed_len as u64);
    mixed % (max_jitter_ms + 1)
}

#[doc(hidden)]
pub fn embed_batch_for_loopback_test(
    base_url: &str,
    api_key: &str,
    texts: &[String],
    query: bool,
    max_retries: usize,
) -> Result<(Vec<Vec<f32>>, usize), String> {
    let suffix = format!("/models/{REPORT_EMBEDDING_MODEL}:batchEmbedContents");
    let endpoint = parse_loopback_base(base_url, &suffix)?;
    let cfg = EmbeddingClientConfig {
        base_backoff_ms: 10,
        max_backoff_ms: 50,
        max_retries,
        ..Default::default()
    };
    let outcome = embed_batch_resilient(texts, query, &cfg, Some(&endpoint), Some(api_key), None)?;
    Ok((outcome.vectors, outcome.api_requests))
}

pub(crate) fn embed_batch_resilient(
    texts: &[String],
    query: bool,
    cfg: &EmbeddingClientConfig,
    endpoint_override: Option<&HttpEndpoint>,
    api_key_override: Option<&str>,
    progress: Option<&RunProgress>,
) -> Result<EmbedBatchOutcome, String> {
    if texts.is_empty() {
        return Ok(EmbedBatchOutcome {
            vectors: Vec::new(),
            api_requests: 0,
        });
    }
    for (idx, text) in texts.iter().enumerate() {
        let tokens = estimate_tokens(text);
        if tokens > GEMINI_MAX_INPUT_TOKENS {
            return Err(format!(
                "Chunk {idx} exceeds {GEMINI_MAX_INPUT_TOKENS}-token Gemini input limit ({tokens} estimated tokens)."
            ));
        }
    }

    let (key, default_endpoint) = match api_key_override {
        Some(k) if !k.trim().is_empty() => (
            k.to_string(),
            endpoint_override.cloned().unwrap_or(HttpEndpoint::Https {
                host: "generativelanguage.googleapis.com".into(),
                port: 443,
                path: format!("/v1beta/models/{}:batchEmbedContents", cfg.model),
            }),
        ),
        _ => resolve_gemini_key_and_endpoint(&cfg.model, true)?,
    };
    let endpoint = endpoint_override.unwrap_or(&default_endpoint);

    let task = if query {
        "RETRIEVAL_QUERY"
    } else {
        "RETRIEVAL_DOCUMENT"
    };
    let requests: Vec<_> = texts
        .iter()
        .map(|text| {
            json!({
                "model": format!("models/{}", cfg.model),
                "content": {"parts": [{"text": scrub_secret(text, Some(&key))}]},
                "taskType": task,
                "outputDimensionality": cfg.dimensions,
            })
        })
        .collect();
    let body = serde_json::to_vec(&json!({"requests": requests})).map_err(|e| e.to_string())?;

    let mut api_requests = 0usize;
    let mut attempt = 0usize;
    loop {
        if let Some(p) = progress {
            p.check()?;
        }
        api_requests += 1;
        let resp = post_json_with_retry_after(
            endpoint,
            &[("x-goog-api-key", key.as_str())],
            &body,
            Duration::from_secs(20),
            progress,
        );
        match resp {
            Ok((200, _, resp_body)) => {
                let data: Value = serde_json::from_str(&resp_body)
                    .map_err(|_| "Invalid Gemini embedding response.")?;
                let vectors = data["embeddings"]
                    .as_array()
                    .filter(|items| items.len() == texts.len())
                    .ok_or("Missing Gemini embeddings.")?;
                let parsed: Vec<Vec<f32>> = vectors
                    .iter()
                    .map(|vector| {
                        let values: Vec<f32> = serde_json::from_value(vector["values"].clone())
                            .map_err(|_| "Invalid Gemini embedding values.")?;
                        if values.len() != cfg.dimensions
                            || !values.iter().all(|value| value.is_finite())
                        {
                            return Err(
                                "Invalid Gemini embedding dimensions or values.".to_string()
                            );
                        }
                        Ok(values)
                    })
                    .collect::<Result<Vec<Vec<f32>>, String>>()?;
                return Ok(EmbedBatchOutcome {
                    vectors: parsed,
                    api_requests,
                });
            }
            Ok((status @ (429 | 500 | 502 | 503 | 504), retry_after_s, _))
                if attempt < cfg.max_retries =>
            {
                let exp_ms = cfg
                    .base_backoff_ms
                    .saturating_mul(1_u64 << attempt.min(6))
                    .min(cfg.max_backoff_ms);
                let retry_ms = retry_after_s
                    .map(|s| s.saturating_mul(1000).min(30_000))
                    .unwrap_or(0);
                let wait_ms = exp_ms
                    .max(retry_ms)
                    .saturating_add(jitter_ms(attempt, body.len(), 200))
                    .min(30_000);
                attempt += 1;
                std::thread::sleep(Duration::from_millis(wait_ms));
                if status == 429 && attempt >= cfg.max_retries {
                    return Err(
                        "Gemini embedding rate limit (HTTP 429) persisted after retries; preserving existing vectors and falling back to keyword search.".into(),
                    );
                }
            }
            Ok((429, _, _)) => {
                return Err(
                    "Gemini embedding quota/rate limit (HTTP 429); preserving existing vectors and falling back to keyword search.".into(),
                );
            }
            Ok((401 | 403, _, _)) => {
                return Err(
                    "Gemini API key was rejected (HTTP 401/403). Check the key in Report Search & Embeddings.".into(),
                );
            }
            Ok((status, _, _)) => {
                return Err(format!("Gemini embedding request returned HTTP {status}."));
            }
            Err(HttpTransportError::Cancelled(msg)) => return Err(msg),
            Err(HttpTransportError::Timeout(_)) if attempt < cfg.max_retries => {
                let wait_ms = cfg
                    .base_backoff_ms
                    .saturating_mul(1_u64 << attempt.min(6))
                    .min(cfg.max_backoff_ms);
                attempt += 1;
                std::thread::sleep(Duration::from_millis(wait_ms));
            }
            Err(_) => {
                return Err(
                    "Gemini embedding request could not be completed (network unavailable).".into(),
                );
            }
        }
    }
}

pub fn test_connection() -> EmbeddingConnectionStatus {
    if let Err(message) = gemini_api_key() {
        return EmbeddingConnectionStatus {
            key_configured: false,
            ok: false,
            model: REPORT_EMBEDDING_MODEL.to_string(),
            dimensions: REPORT_EMBEDDING_DIMENSIONS,
            message: message.into(),
        };
    }
    let cfg = EmbeddingClientConfig {
        max_retries: 1,
        ..Default::default()
    };
    match embed_batch_resilient(
        &["QA Forge embedding connectivity check".to_string()],
        true,
        &cfg,
        None,
        None,
        None,
    ) {
        Ok(outcome) if outcome.vectors.len() == 1 => EmbeddingConnectionStatus {
            key_configured: true,
            ok: true,
            model: cfg.model,
            dimensions: cfg.dimensions,
            message: "Connected to Gemini Embedding 001 (768d).".to_string(),
        },
        Ok(_) => EmbeddingConnectionStatus {
            key_configured: true,
            ok: false,
            model: cfg.model,
            dimensions: cfg.dimensions,
            message: "Unexpected response from Gemini Embedding 001.".to_string(),
        },
        Err(err) => EmbeddingConnectionStatus {
            key_configured: true,
            ok: false,
            model: cfg.model,
            dimensions: cfg.dimensions,
            message: err,
        },
    }
}
