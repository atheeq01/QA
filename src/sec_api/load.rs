use super::{HttpMethod, LoopbackHttpRequest, parse_loopback_base_url, send_loopback_request};
use serde::{Deserialize, Serialize};
use std::thread;
use std::time::{Duration, Instant};

pub const MIN_SMOKE_VUS: usize = 1;
pub const MAX_SMOKE_VUS: usize = 8;
pub const MIN_SMOKE_DURATION_SECS: u64 = 1;
pub const MAX_SMOKE_DURATION_SECS: u64 = 10;
const MAX_REQUESTS_PER_VU: usize = 10_000;
const LOAD_REQUEST_TIMEOUT_MS: u64 = 3_000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SmokeLoadReport {
    pub url: String,
    pub vus: usize,
    pub duration_secs: u64,
    pub total_requests: u64,
    pub succeeded: u64,
    pub failed: u64,
    pub rps: f64,
    pub min_ms: u64,
    pub p50_ms: u64,
    pub p95_ms: u64,
    pub p99_ms: u64,
    pub max_ms: u64,
    pub p95_budget_ms: u64,
    pub budget_passed: bool,
}

#[derive(Default)]
struct WorkerMetrics {
    latencies_ms: Vec<u64>,
    succeeded: u64,
    failed: u64,
}

/// Runs a strictly bounded loopback GET smoke-load check (`vus` clamped to `1..=8`,
/// `duration_secs` clamped to `1..=10`) and evaluates the `p95_budget_ms` latency SLA.
pub fn run_smoke_load(
    url: &str,
    vus: usize,
    duration_secs: u64,
    p95_budget_ms: u64,
) -> Result<SmokeLoadReport, String> {
    let target = parse_loopback_base_url(url)?;
    let effective_vus = vus.clamp(MIN_SMOKE_VUS, MAX_SMOKE_VUS);
    let effective_secs = duration_secs.clamp(MIN_SMOKE_DURATION_SECS, MAX_SMOKE_DURATION_SECS);

    let start = Instant::now();
    let deadline = start + Duration::from_secs(effective_secs);

    let mut handles = Vec::with_capacity(effective_vus);
    for _ in 0..effective_vus {
        let worker_target = target.clone();
        handles.push(thread::spawn(move || {
            let mut metrics = WorkerMetrics::default();
            let req = LoopbackHttpRequest {
                method: HttpMethod::Get,
                target: worker_target,
                headers: Vec::new(),
                body: Vec::new(),
                timeout_ms: LOAD_REQUEST_TIMEOUT_MS,
            };

            while Instant::now() < deadline && metrics.latencies_ms.len() < MAX_REQUESTS_PER_VU {
                let call_start = Instant::now();
                match send_loopback_request(&req) {
                    Ok(resp) => {
                        let lat = resp
                            .duration_ms
                            .max(call_start.elapsed().as_millis() as u64);
                        metrics.latencies_ms.push(lat);
                        if (200..400).contains(&resp.status) {
                            metrics.succeeded += 1;
                        } else {
                            metrics.failed += 1;
                        }
                    }
                    Err(_) => {
                        let lat = call_start.elapsed().as_millis() as u64;
                        metrics.latencies_ms.push(lat);
                        metrics.failed += 1;
                    }
                }
            }
            metrics
        }));
    }

    let mut all_latencies: Vec<u64> = Vec::new();
    let mut succeeded: u64 = 0;
    let mut failed: u64 = 0;

    for handle in handles {
        if let Ok(m) = handle.join() {
            succeeded += m.succeeded;
            failed += m.failed;
            all_latencies.extend(m.latencies_ms);
        } else {
            failed += 1;
        }
    }

    let elapsed_secs = start.elapsed().as_secs_f64().max(0.001);
    let total_requests = succeeded + failed;
    let rps = ((total_requests as f64 / elapsed_secs) * 100.0).round() / 100.0;

    all_latencies.sort_unstable();
    let (min_ms, p50_ms, p95_ms, p99_ms, max_ms) = if all_latencies.is_empty() {
        (0, 0, 0, 0, 0)
    } else {
        (
            all_latencies[0],
            percentile_sorted(&all_latencies, 50),
            percentile_sorted(&all_latencies, 95),
            percentile_sorted(&all_latencies, 99),
            *all_latencies.last().unwrap_or(&0),
        )
    };

    let budget_passed = succeeded > 0 && failed == 0 && p95_ms <= p95_budget_ms;

    Ok(SmokeLoadReport {
        url: target.full_url(),
        vus: effective_vus,
        duration_secs: effective_secs,
        total_requests,
        succeeded,
        failed,
        rps,
        min_ms,
        p50_ms,
        p95_ms,
        p99_ms,
        max_ms,
        p95_budget_ms,
        budget_passed,
    })
}

fn percentile_sorted(sorted: &[u64], pct: usize) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let idx = (sorted.len() * pct).div_ceil(100).saturating_sub(1);
    sorted[idx.min(sorted.len() - 1)]
}
