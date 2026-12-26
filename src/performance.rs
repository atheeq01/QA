use crate::browser::act::SecretStore;
use crate::runtime::{self, DevCommand, LifecycleStatus, RunState};
use crate::scenario::{self, ScenarioRunReport};
use crate::types::{AggregateStatus, OutcomeStatus};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
#[cfg(windows)]
use std::collections::{HashSet, VecDeque};
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

pub const PERFORMANCE_SCHEMA_VERSION: u32 = 1;
pub const DEFAULT_SAMPLE_COUNT: usize = 3;
pub const MAX_SAMPLE_COUNT: usize = 10;
const DEV_TIMEOUT_MS: u64 = 20_000;
const SAMPLE_INTERVAL_MS: u64 = 100;
const MAX_OS_SAMPLES: usize = 600;
const SLOW_REGRESSION_THRESHOLD_MS: f64 = 150.0;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PerformanceUnits {
    pub latency: String,
    pub cpu: String,
    pub cpu_time: String,
    pub memory_bytes: String,
    pub memory_mib: String,
    pub sample_interval: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MeasuredPidInfo {
    pub pid: u32,
    pub role: String,
    pub process_start_time_100ns: Option<u64>,
    pub provenance: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PerformanceSample {
    pub variant: String,
    pub sample_index: usize,
    pub run_id: String,
    pub scenario_run_id: String,
    pub scenario_passed: bool,
    pub cleanup_confirmed: bool,
    pub startup_duration_ms: Option<u64>,
    pub sign_in_action_ms: Option<u64>,
    pub search_action_ms: Option<u64>,
    pub total_scenario_ms: u64,
    pub measured_pids: Vec<MeasuredPidInfo>,
    pub cpu_percent: Option<f64>,
    pub cpu_time_ms: Option<f64>,
    pub peak_working_set_bytes: Option<u64>,
    pub peak_working_set_mib: Option<f64>,
    pub final_working_set_bytes: Option<u64>,
    pub final_working_set_mib: Option<f64>,
    pub os_sample_count: usize,
    pub missing_data: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MetricStats {
    pub count: usize,
    pub min: f64,
    pub median: f64,
    pub p95: f64,
    pub max: f64,
    pub unit: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VariantSummary {
    pub variant: String,
    pub broken_mode: Option<String>,
    pub samples: Vec<PerformanceSample>,
    pub all_scenarios_passed: bool,
    pub all_cleanups_confirmed: bool,
    pub startup_ms: Option<MetricStats>,
    pub sign_in_action_ms: Option<MetricStats>,
    pub search_action_ms: Option<MetricStats>,
    pub total_scenario_ms: Option<MetricStats>,
    pub cpu_percent: Option<MetricStats>,
    pub peak_working_set_bytes: Option<MetricStats>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComparisonSummary {
    pub startup_delta_ms: Option<f64>,
    pub sign_in_action_delta_ms: Option<f64>,
    pub search_action_delta_ms: Option<f64>,
    pub total_scenario_delta_ms: Option<f64>,
    pub cpu_percent_delta: Option<f64>,
    pub peak_working_set_delta_bytes: Option<f64>,
    pub slow_search_regression_observed: bool,
    pub summary_note: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceEvidenceLink {
    pub target: String,
    pub link_status: String,
    pub file_path: Option<String>,
    pub line_number: Option<usize>,
    pub symbol_or_handler: Option<String>,
    pub file_sha256: Option<String>,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PerformanceReport {
    pub schema_version: u32,
    pub workload_id: String,
    pub workload_mode: String,
    pub packaged_metrics_available: bool,
    pub packaged_mode_note: String,
    pub tracing_available: bool,
    pub tracing_status: String,
    pub zero_ai_calls: bool,
    pub sample_count_per_variant: usize,
    pub sample_interval_ms: u64,
    pub logical_processors: Option<u32>,
    pub cpu_normalization: String,
    pub units: PerformanceUnits,
    pub baseline: VariantSummary,
    pub slow_fixture: VariantSummary,
    pub comparison: ComparisonSummary,
    pub source_evidence: Vec<SourceEvidenceLink>,
    pub missing_data: Vec<String>,
    pub cleanup_confirmed: bool,
}

pub fn measure() -> Result<PerformanceReport, String> {
    measure_with_samples(DEFAULT_SAMPLE_COUNT)
}

pub fn measure_with_samples(sample_count: usize) -> Result<PerformanceReport, String> {
    if sample_count == 0 || sample_count > MAX_SAMPLE_COUNT {
        return Err(format!(
            "sample_count {sample_count} out of bounds (1..={MAX_SAMPLE_COUNT})"
        ));
    }

    let secrets = SecretStore::with_synthetic_defaults();
    let mut baseline_samples = Vec::with_capacity(sample_count);
    let mut slow_samples = Vec::with_capacity(sample_count);

    for idx in 0..sample_count {
        baseline_samples.push(run_single_sample("baseline", None, idx + 1, &secrets)?);
        slow_samples.push(run_single_sample(
            "slow_search",
            Some("slow_search"),
            idx + 1,
            &secrets,
        )?);
    }

    let baseline = summarize_variant("baseline", None, baseline_samples);
    let slow_fixture = summarize_variant("slow_search", Some("slow_search"), slow_samples);
    let comparison = compare_variants(&baseline, &slow_fixture);
    let source_evidence = collect_source_evidence();
    let logical_processors = win_perf::logical_processor_count();

    let mut missing_data = vec![
        "packaged_metrics: unavailable; only dev-mode Vite workload was executed".to_string(),
        "tracing: unavailable; ETW and CDP Tracing collectors are not enabled in S7b baseline"
            .to_string(),
        "browser_process_metrics: unavailable; OwnedBrowser PID is internal to scenario::execute_approved_scenario"
            .to_string(),
    ];
    for sample in baseline.samples.iter().chain(slow_fixture.samples.iter()) {
        for item in &sample.missing_data {
            let tagged = format!("{}_sample_{}: {item}", sample.variant, sample.sample_index);
            if !missing_data.contains(&tagged) {
                missing_data.push(tagged);
            }
        }
    }

    let cleanup_confirmed = baseline.all_cleanups_confirmed && slow_fixture.all_cleanups_confirmed;

    Ok(PerformanceReport {
        schema_version: PERFORMANCE_SCHEMA_VERSION,
        workload_id: "qa-forge-web-fixture:WEB-FORM-001".to_string(),
        workload_mode: "dev".to_string(),
        packaged_metrics_available: false,
        packaged_mode_note:
            "dev mode Vite fixture only; packaged/production metrics unavailable and not certified"
                .to_string(),
        tracing_available: false,
        tracing_status: "unavailable_in_s7b_baseline".to_string(),
        zero_ai_calls: true,
        sample_count_per_variant: sample_count,
        sample_interval_ms: SAMPLE_INTERVAL_MS,
        logical_processors,
        cpu_normalization: "core_normalized_percent_of_all_logical_processors".to_string(),
        units: PerformanceUnits {
            latency: "ms".to_string(),
            cpu: "percent_core_normalized".to_string(),
            cpu_time: "ms".to_string(),
            memory_bytes: "bytes".to_string(),
            memory_mib: "mib".to_string(),
            sample_interval: "ms".to_string(),
        },
        baseline,
        slow_fixture,
        comparison,
        source_evidence,
        missing_data,
        cleanup_confirmed,
    })
}

struct DevServerGuard {
    run_id: Option<String>,
}

impl DevServerGuard {
    fn stop_and_confirm(&mut self) -> Result<bool, String> {
        let Some(run_id) = self.run_id.take() else {
            return Ok(true);
        };
        match runtime::execute_dev_command(DevCommand::Stop {
            run_id: Some(run_id),
        }) {
            Ok(json) => {
                let state: RunState = serde_json::from_str(&json)
                    .map_err(|err| format!("failed parsing dev stop state: {err}"))?;
                Ok(state.cleanup_confirmed && state.status == LifecycleStatus::Stopped)
            }
            Err((_, err)) => Err(format!("failed stopping dev server: {err}")),
        }
    }
}

impl Drop for DevServerGuard {
    fn drop(&mut self) {
        if let Some(run_id) = self.run_id.take() {
            let _ = runtime::execute_dev_command(DevCommand::Stop {
                run_id: Some(run_id),
            });
        }
    }
}

fn run_single_sample(
    variant: &str,
    broken_mode: Option<&str>,
    sample_index: usize,
    secrets: &SecretStore,
) -> Result<PerformanceSample, String> {
    let start_json = runtime::execute_dev_command(DevCommand::Start {
        profile: "web-dev".to_string(),
        timeout_ms: DEV_TIMEOUT_MS,
    })
    .map_err(|(_, err)| format!("dev start failed for {variant} sample {sample_index}: {err}"))?;

    let start_state: RunState = serde_json::from_str(&start_json)
        .map_err(|err| format!("failed parsing dev start state: {err}"))?;
    let run_id = start_state.run_id.clone();
    let mut guard = DevServerGuard {
        run_id: Some(run_id.clone()),
    };

    let mut missing_data = Vec::new();
    if start_state.startup_duration_ms.is_none() {
        missing_data.push("startup_duration_ms unavailable from RunState".to_string());
    }

    let sampler = match (start_state.pid, start_state.process_start_time_100ns) {
        (Some(pid), Some(start_time)) => {
            Some(OwnedTreeSampler::start(pid, start_time, "web_dev_server"))
        }
        _ => {
            missing_data.push(
                "dev_server_process_metrics: RunState missing pid or process_start_time_100ns"
                    .to_string(),
            );
            None
        }
    };

    let scenario_def = scenario::builtin_login_search_scenario(broken_mode);
    let scenario_result = scenario::execute_approved_scenario(&scenario_def, secrets);
    let os_summary = sampler.map(OwnedTreeSampler::stop);
    let dev_cleanup_ok = guard.stop_and_confirm()?;

    let scenario_report = scenario_result?;
    let scenario_passed = scenario_report.aggregate_status == AggregateStatus::Passed;
    let cleanup_confirmed = scenario_report.cleanup_confirmed && dev_cleanup_ok;

    let sign_in_action_ms =
        sum_step_ms(&scenario_report, &["s7_click_sign_in", "s8_wait_dashboard"]);
    let search_action_ms = sum_step_ms(
        &scenario_report,
        &["s11_press_enter_search", "s12_wait_customer_row"],
    );

    if sign_in_action_ms.is_none() {
        missing_data.push("sign_in_action_ms: required step did not run".to_string());
    }
    if search_action_ms.is_none() {
        missing_data.push("search_action_ms: required step did not run".to_string());
    }

    let (
        measured_pids,
        cpu_percent,
        cpu_time_ms,
        peak_working_set_bytes,
        peak_working_set_mib,
        final_working_set_bytes,
        final_working_set_mib,
        os_sample_count,
        os_missing,
    ) = match os_summary {
        Some(summary) => (
            summary.measured_pids,
            summary.cpu_percent,
            summary.cpu_time_ms,
            summary.peak_working_set_bytes,
            summary.peak_working_set_bytes.map(bytes_to_mib),
            summary.final_working_set_bytes,
            summary.final_working_set_bytes.map(bytes_to_mib),
            summary.sample_count,
            summary.missing_data,
        ),
        None => (
            Vec::new(),
            None,
            None,
            None,
            None,
            None,
            None,
            0,
            Vec::new(),
        ),
    };
    missing_data.extend(os_missing);

    Ok(PerformanceSample {
        variant: variant.to_string(),
        sample_index,
        run_id,
        scenario_run_id: scenario_report.run_id,
        scenario_passed,
        cleanup_confirmed,
        startup_duration_ms: start_state.startup_duration_ms,
        sign_in_action_ms,
        search_action_ms,
        total_scenario_ms: scenario_report.duration_ms,
        measured_pids,
        cpu_percent,
        cpu_time_ms,
        peak_working_set_bytes,
        peak_working_set_mib,
        final_working_set_bytes,
        final_working_set_mib,
        os_sample_count,
        missing_data,
    })
}

fn sum_step_ms(report: &ScenarioRunReport, step_ids: &[&str]) -> Option<u64> {
    let mut total = 0_u64;
    for id in step_ids {
        let step = report.steps.iter().find(|s| s.step_id == *id)?;
        if matches!(step.status, OutcomeStatus::NotRun) {
            return None;
        }
        total = total.saturating_add(step.elapsed_ms);
    }
    Some(total)
}

fn bytes_to_mib(bytes: u64) -> f64 {
    round2((bytes as f64) / (1024.0 * 1024.0))
}

fn round2(val: f64) -> f64 {
    (val * 100.0).round() / 100.0
}

fn summarize_variant(
    variant: &str,
    broken_mode: Option<&str>,
    samples: Vec<PerformanceSample>,
) -> VariantSummary {
    let all_scenarios_passed = samples.iter().all(|s| s.scenario_passed);
    let all_cleanups_confirmed = samples.iter().all(|s| s.cleanup_confirmed);

    let startup_ms = compute_metric_stats(
        &samples
            .iter()
            .filter_map(|s| s.startup_duration_ms.map(|v| v as f64))
            .collect::<Vec<_>>(),
        "ms",
    );
    let sign_in_action_ms = compute_metric_stats(
        &samples
            .iter()
            .filter_map(|s| s.sign_in_action_ms.map(|v| v as f64))
            .collect::<Vec<_>>(),
        "ms",
    );
    let search_action_ms = compute_metric_stats(
        &samples
            .iter()
            .filter_map(|s| s.search_action_ms.map(|v| v as f64))
            .collect::<Vec<_>>(),
        "ms",
    );
    let total_scenario_ms = compute_metric_stats(
        &samples
            .iter()
            .map(|s| s.total_scenario_ms as f64)
            .collect::<Vec<_>>(),
        "ms",
    );
    let cpu_percent = compute_metric_stats(
        &samples
            .iter()
            .filter_map(|s| s.cpu_percent)
            .collect::<Vec<_>>(),
        "percent_core_normalized",
    );
    let peak_working_set_bytes = compute_metric_stats(
        &samples
            .iter()
            .filter_map(|s| s.peak_working_set_bytes.map(|v| v as f64))
            .collect::<Vec<_>>(),
        "bytes",
    );

    VariantSummary {
        variant: variant.to_string(),
        broken_mode: broken_mode.map(str::to_string),
        samples,
        all_scenarios_passed,
        all_cleanups_confirmed,
        startup_ms,
        sign_in_action_ms,
        search_action_ms,
        total_scenario_ms,
        cpu_percent,
        peak_working_set_bytes,
    }
}

fn compute_metric_stats(values: &[f64], unit: &str) -> Option<MetricStats> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let n = sorted.len();
    let min = round2(sorted[0]);
    let max = round2(sorted[n - 1]);
    let median = if n % 2 == 1 {
        round2(sorted[n / 2])
    } else {
        round2((sorted[n / 2 - 1] + sorted[n / 2]) / 2.0)
    };
    let p95_idx = ((0.95 * (n as f64 - 1.0)).ceil() as usize).min(n - 1);
    let p95 = round2(sorted[p95_idx]);

    Some(MetricStats {
        count: n,
        min,
        median,
        p95,
        max,
        unit: unit.to_string(),
    })
}

fn delta_median(base: &Option<MetricStats>, slow: &Option<MetricStats>) -> Option<f64> {
    match (base, slow) {
        (Some(b), Some(s)) => Some(round2(s.median - b.median)),
        _ => None,
    }
}

fn compare_variants(baseline: &VariantSummary, slow: &VariantSummary) -> ComparisonSummary {
    let startup_delta_ms = delta_median(&baseline.startup_ms, &slow.startup_ms);
    let sign_in_action_delta_ms =
        delta_median(&baseline.sign_in_action_ms, &slow.sign_in_action_ms);
    let search_action_delta_ms = delta_median(&baseline.search_action_ms, &slow.search_action_ms);
    let total_scenario_delta_ms =
        delta_median(&baseline.total_scenario_ms, &slow.total_scenario_ms);
    let cpu_percent_delta = delta_median(&baseline.cpu_percent, &slow.cpu_percent);
    let peak_working_set_delta_bytes = delta_median(
        &baseline.peak_working_set_bytes,
        &slow.peak_working_set_bytes,
    );

    let slow_search_regression_observed =
        search_action_delta_ms.is_some_and(|delta| delta >= SLOW_REGRESSION_THRESHOLD_MS);

    let summary_note = match search_action_delta_ms {
        Some(delta) if slow_search_regression_observed => format!(
            "Observed +{delta:.2} ms median search action latency in slow_search vs baseline (threshold {SLOW_REGRESSION_THRESHOLD_MS:.0} ms)"
        ),
        Some(delta) => format!(
            "Search action median delta was {delta:.2} ms, below {SLOW_REGRESSION_THRESHOLD_MS:.0} ms regression threshold"
        ),
        None => "Search action comparison unavailable due to missing samples".to_string(),
    };

    ComparisonSummary {
        startup_delta_ms,
        sign_in_action_delta_ms,
        search_action_delta_ms,
        total_scenario_delta_ms,
        cpu_percent_delta,
        peak_working_set_delta_bytes,
        slow_search_regression_observed,
        summary_note,
    }
}

fn collect_source_evidence() -> Vec<SourceEvidenceLink> {
    vec![
    inspect_source_marker(
        "slow_search_backend_delay",
        "fixtures/web/vite.config.mjs",
        "broken_mode === 'slow_search'",
        "createQaFixturePlugin (/__qa/search)",
        "Proven seeded delay in approved synthetic web fixture middleware",
    ),
    inspect_source_marker(
        "slow_search_frontend_caller",
        "fixtures/web/src/App.tsx",
        "fetch(`/__qa/search",
        "App::executeSearch",
        "Proven frontend caller triggering /__qa/search on search submit/Enter",
    ),
    SourceEvidenceLink {
        target: "startup_and_non_seeded_latencies".to_string(),
        link_status: "unknown".to_string(),
        file_path: None,
        line_number: None,
        symbol_or_handler: None,
        file_sha256: None,
        note: "Non-seeded startup or external bottlenecks are labeled unknown without call-stack/trace proof"
            .to_string(),
    },
    ]
}

fn inspect_source_marker(
    target: &str,
    rel_path: &str,
    needle: &str,
    symbol: &str,
    proven_note: &str,
) -> SourceEvidenceLink {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(rel_path);
    let content = fs::File::open(path).and_then(|file| {
        use std::io::Read;
        let mut content = String::new();
        file.take(1_048_577).read_to_string(&mut content)?;
        if content.len() > 1_048_576 {
            return Err(std::io::Error::other("source evidence exceeds byte limit"));
        }
        Ok(content)
    });
    match content {
        Ok(content) => {
            let mut hasher = Sha256::new();
            hasher.update(content.as_bytes());
            let sha = format!("{:X}", hasher.finalize());
            let line_number = content
                .lines()
                .enumerate()
                .find_map(|(idx, line)| line.contains(needle).then_some(idx + 1));
            if let Some(line) = line_number {
                SourceEvidenceLink {
                    target: target.to_string(),
                    link_status: "syntactic_fixture_marker".to_string(),
                    file_path: Some(rel_path.to_string()),
                    line_number: Some(line),
                    symbol_or_handler: Some(symbol.to_string()),
                    file_sha256: Some(sha),
                    note: proven_note.to_string(),
                }
            } else {
                SourceEvidenceLink {
                    target: target.to_string(),
                    link_status: "unknown".to_string(),
                    file_path: Some(rel_path.to_string()),
                    line_number: None,
                    symbol_or_handler: Some(symbol.to_string()),
                    file_sha256: Some(sha),
                    note: format!("Marker '{needle}' not found in {rel_path}; link marked unknown"),
                }
            }
        }
        Err(err) => SourceEvidenceLink {
            target: target.to_string(),
            link_status: "unknown".to_string(),
            file_path: Some(rel_path.to_string()),
            line_number: None,
            symbol_or_handler: Some(symbol.to_string()),
            file_sha256: None,
            note: format!("Unable to read {rel_path}: {err}; link marked unknown"),
        },
    }
}

struct OsSampleSummary {
    measured_pids: Vec<MeasuredPidInfo>,
    cpu_percent: Option<f64>,
    cpu_time_ms: Option<f64>,
    peak_working_set_bytes: Option<u64>,
    final_working_set_bytes: Option<u64>,
    sample_count: usize,
    missing_data: Vec<String>,
}

struct OwnedTreeSampler {
    stop_flag: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<OsSampleSummary>>,
}

impl OwnedTreeSampler {
    fn start(root_pid: u32, root_start_100ns: u64, root_role: &'static str) -> Self {
        let stop_flag = Arc::new(AtomicBool::new(false));
        let worker_flag = Arc::clone(&stop_flag);

        let handle = thread::spawn(move || {
            let start_instant = Instant::now();
            let logical_cpus = win_perf::logical_processor_count();
            let mut seen_pids: HashMap<u32, MeasuredPidInfo> = HashMap::new();
            let mut initial_cpu_100ns: HashMap<(u32, u64), u64> = HashMap::new();
            let mut latest_cpu_100ns: HashMap<(u32, u64), u64> = HashMap::new();
            let mut peak_ws: Option<u64> = None;
            let mut final_ws: Option<u64> = None;
            let mut sample_count = 0usize;
            let mut missing_data = Vec::new();

            while sample_count < MAX_OS_SAMPLES {
                if let Some(snap) = win_perf::sample_owned_tree_once(root_pid, root_start_100ns) {
                    sample_count += 1;
                    let mut total_ws = 0_u64;
                    for proc_sample in snap {
                        let role = if proc_sample.pid == root_pid {
                            root_role.to_string()
                        } else {
                            format!("{root_role}_child")
                        };
                        seen_pids.entry(proc_sample.pid).or_insert(MeasuredPidInfo {
                            pid: proc_sample.pid,
                            role,
                            process_start_time_100ns: Some(proc_sample.start_time_100ns),
                            provenance: "win32_toolhelp_getprocesstimes_k32getprocessmemoryinfo"
                                .to_string(),
                        });
                        let key = (proc_sample.pid, proc_sample.start_time_100ns);
                        initial_cpu_100ns
                            .entry(key)
                            .or_insert(proc_sample.cpu_time_100ns);
                        latest_cpu_100ns.insert(key, proc_sample.cpu_time_100ns);
                        total_ws = total_ws.saturating_add(proc_sample.working_set_bytes);
                    }
                    final_ws = Some(total_ws);
                    peak_ws = Some(peak_ws.map_or(total_ws, |p| p.max(total_ws)));
                }

                if worker_flag.load(Ordering::Acquire) {
                    break;
                }
                thread::sleep(Duration::from_millis(SAMPLE_INTERVAL_MS));
            }

            let elapsed_100ns = (start_instant.elapsed().as_nanos() / 100) as u64;
            let total_cpu_delta_100ns: u64 = latest_cpu_100ns
                .iter()
                .map(|(k, end)| end.saturating_sub(*initial_cpu_100ns.get(k).unwrap_or(end)))
                .sum();

            let (cpu_percent, cpu_time_ms) = if sample_count == 0 {
                missing_data
                    .push("win32_process_metrics: no owned PID samples collected".to_string());
                (None, None)
            } else {
                let cpu_ms = round2((total_cpu_delta_100ns as f64) / 10_000.0);
                let pct = match logical_cpus {
                    Some(cpus) if cpus > 0 && elapsed_100ns > 0 => {
                        let raw = (total_cpu_delta_100ns as f64)
                            / ((elapsed_100ns as f64) * (cpus as f64))
                            * 100.0;
                        Some(round2(raw.clamp(0.0, 100.0)))
                    }
                    _ => {
                        missing_data.push(
                            "cpu_percent: unavailable due to zero elapsed time or unknown CPU count"
                                .to_string(),
                        );
                        None
                    }
                };
                (pct, Some(cpu_ms))
            };

            let mut measured_pids: Vec<MeasuredPidInfo> = seen_pids.into_values().collect();
            measured_pids.sort_by_key(|p| p.pid);

            OsSampleSummary {
                measured_pids,
                cpu_percent,
                cpu_time_ms,
                peak_working_set_bytes: peak_ws,
                final_working_set_bytes: final_ws,
                sample_count,
                missing_data,
            }
        });

        Self {
            stop_flag,
            handle: Some(handle),
        }
    }

    fn stop(mut self) -> OsSampleSummary {
        self.stop_flag.store(true, Ordering::Release);
        match self.handle.take() {
            Some(h) => match h.join() {
                Ok(summary) => summary,
                Err(_) => OsSampleSummary {
                    measured_pids: Vec::new(),
                    cpu_percent: None,
                    cpu_time_ms: None,
                    peak_working_set_bytes: None,
                    final_working_set_bytes: None,
                    sample_count: 0,
                    missing_data: vec!["win32_sampler_thread_panicked".to_string()],
                },
            },
            None => OsSampleSummary {
                measured_pids: Vec::new(),
                cpu_percent: None,
                cpu_time_ms: None,
                peak_working_set_bytes: None,
                final_working_set_bytes: None,
                sample_count: 0,
                missing_data: vec!["win32_sampler_missing".to_string()],
            },
        }
    }
}

#[cfg(windows)]
mod win_perf {
    use super::*;
    use std::ffi::c_void;

    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const TH32CS_SNAPPROCESS: u32 = 0x0000_0002;
    const STILL_ACTIVE: u32 = 259;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct FileTime {
        low: u32,
        high: u32,
    }

    #[repr(C)]
    struct ProcessMemoryCounters {
        cb: u32,
        page_fault_count: u32,
        peak_working_set_size: usize,
        working_set_size: usize,
        quota_peak_paged_pool_usage: usize,
        quota_paged_pool_usage: usize,
        quota_peak_non_paged_pool_usage: usize,
        quota_non_paged_pool_usage: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
    }

    #[repr(C)]
    struct SystemInfo {
        oem_id: u32,
        dw_page_size: u32,
        lp_minimum_application_address: *mut c_void,
        lp_maximum_application_address: *mut c_void,
        dw_active_processor_mask: usize,
        dw_number_of_processors: u32,
        dw_processor_type: u32,
        dw_allocation_granularity: u32,
        w_processor_level: u16,
        w_processor_revision: u16,
    }

    #[repr(C)]
    struct ProcessEntry32W {
        dw_size: u32,
        cnt_usage: u32,
        th32_process_id: u32,
        th32_default_heap_id: usize,
        th32_module_id: u32,
        cnt_threads: u32,
        th32_parent_process_id: u32,
        pc_pri_class_base: i32,
        dw_flags: u32,
        sz_exe_file: [u16; 260],
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn OpenProcess(desired_access: u32, inherit_handle: i32, process_id: u32) -> *mut c_void;
        fn CloseHandle(handle: *mut c_void) -> i32;
        fn GetProcessTimes(
            handle: *mut c_void,
            creation: *mut FileTime,
            exit: *mut FileTime,
            kernel: *mut FileTime,
            user: *mut FileTime,
        ) -> i32;
        fn GetExitCodeProcess(handle: *mut c_void, exit_code: *mut u32) -> i32;
        fn K32GetProcessMemoryInfo(
            process: *mut c_void,
            ppsmem_counters: *mut ProcessMemoryCounters,
            cb: u32,
        ) -> i32;
        fn GetSystemInfo(system_info: *mut SystemInfo);
        fn CreateToolhelp32Snapshot(flags: u32, th32_process_id: u32) -> *mut c_void;
        fn Process32FirstW(snapshot: *mut c_void, entry: *mut ProcessEntry32W) -> i32;
        fn Process32NextW(snapshot: *mut c_void, entry: *mut ProcessEntry32W) -> i32;
    }

    pub struct ProcSample {
        pub pid: u32,
        pub start_time_100ns: u64,
        pub cpu_time_100ns: u64,
        pub working_set_bytes: u64,
    }

    struct HandleGuard(*mut c_void);
    impl Drop for HandleGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }

    fn filetime_to_u64(ft: FileTime) -> u64 {
        ((ft.high as u64) << 32) | (ft.low as u64)
    }

    pub fn logical_processor_count() -> Option<u32> {
        let mut info = SystemInfo {
            oem_id: 0,
            dw_page_size: 0,
            lp_minimum_application_address: std::ptr::null_mut(),
            lp_maximum_application_address: std::ptr::null_mut(),
            dw_active_processor_mask: 0,
            dw_number_of_processors: 0,
            dw_processor_type: 0,
            dw_allocation_granularity: 0,
            w_processor_level: 0,
            w_processor_revision: 0,
        };
        unsafe {
            GetSystemInfo(&mut info);
        }
        (info.dw_number_of_processors > 0).then_some(info.dw_number_of_processors)
    }

    pub fn sample_single_pid(pid: u32, expected_start_100ns: Option<u64>) -> Option<ProcSample> {
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            return None;
        }
        let _guard = HandleGuard(handle);

        let mut creation = FileTime { low: 0, high: 0 };
        let mut exit = FileTime { low: 0, high: 0 };
        let mut kernel = FileTime { low: 0, high: 0 };
        let mut user = FileTime { low: 0, high: 0 };
        if unsafe { GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user) } == 0
        {
            return None;
        }
        let start_time_100ns = filetime_to_u64(creation);
        if let Some(expected) = expected_start_100ns
            && start_time_100ns != expected
        {
            return None;
        }

        let mut exit_code = 0_u32;
        if unsafe { GetExitCodeProcess(handle, &mut exit_code) } == 0 || exit_code != STILL_ACTIVE {
            return None;
        }

        let mut mem = ProcessMemoryCounters {
            cb: std::mem::size_of::<ProcessMemoryCounters>() as u32,
            page_fault_count: 0,
            peak_working_set_size: 0,
            working_set_size: 0,
            quota_peak_paged_pool_usage: 0,
            quota_paged_pool_usage: 0,
            quota_peak_non_paged_pool_usage: 0,
            quota_non_paged_pool_usage: 0,
            pagefile_usage: 0,
            peak_pagefile_usage: 0,
        };
        if unsafe { K32GetProcessMemoryInfo(handle, &mut mem, mem.cb) } == 0 {
            return None;
        }

        Some(ProcSample {
            pid,
            start_time_100ns,
            cpu_time_100ns: filetime_to_u64(kernel).saturating_add(filetime_to_u64(user)),
            working_set_bytes: mem.working_set_size as u64,
        })
    }

    pub fn sample_owned_tree_once(root_pid: u32, root_start_100ns: u64) -> Option<Vec<ProcSample>> {
        let root_sample = sample_single_pid(root_pid, Some(root_start_100ns))?;
        let mut results = vec![root_sample];

        let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        let invalid = (-1_isize) as *mut c_void;
        if snap.is_null() || snap == invalid {
            return Some(results);
        }
        let _guard = HandleGuard(snap);

        let mut edges = Vec::new();
        let mut entry = ProcessEntry32W {
            dw_size: std::mem::size_of::<ProcessEntry32W>() as u32,
            cnt_usage: 0,
            th32_process_id: 0,
            th32_default_heap_id: 0,
            th32_module_id: 0,
            cnt_threads: 0,
            th32_parent_process_id: 0,
            pc_pri_class_base: 0,
            dw_flags: 0,
            sz_exe_file: [0; 260],
        };
        if unsafe { Process32FirstW(snap, &mut entry) } == 0 {
            return Some(results);
        }
        loop {
            edges.push((entry.th32_process_id, entry.th32_parent_process_id));
            if unsafe { Process32NextW(snap, &mut entry) } == 0 {
                break;
            }
        }

        let mut visited = HashSet::new();
        let mut queue = VecDeque::new();
        visited.insert(root_pid);
        queue.push_back((root_pid, root_start_100ns));

        while let Some((parent_pid, parent_start)) = queue.pop_front() {
            for &(child_pid, ppid) in &edges {
                if ppid == parent_pid
                    && child_pid != 0
                    && !visited.contains(&child_pid)
                    && let Some(child_sample) = sample_single_pid(child_pid, None)
                    && child_sample.start_time_100ns >= parent_start
                {
                    visited.insert(child_pid);
                    queue.push_back((child_pid, child_sample.start_time_100ns));
                    results.push(child_sample);
                }
            }
        }

        Some(results)
    }
}

#[cfg(not(windows))]
mod win_perf {
    pub struct ProcSample {
        pub pid: u32,
        pub start_time_100ns: u64,
        pub cpu_time_100ns: u64,
        pub working_set_bytes: u64,
    }

    pub fn logical_processor_count() -> Option<u32> {
        None
    }

    pub fn sample_owned_tree_once(
        _root_pid: u32,
        _root_start_100ns: u64,
    ) -> Option<Vec<ProcSample>> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stats_and_percentile_calculation() {
        let stats = compute_metric_stats(&[100.0, 300.0, 200.0], "ms").expect("non-empty stats");
        assert_eq!(stats.count, 3);
        assert_eq!(stats.min, 100.0);
        assert_eq!(stats.median, 200.0);
        assert_eq!(stats.p95, 300.0);
        assert_eq!(stats.max, 300.0);

        let even = compute_metric_stats(&[10.0, 40.0, 20.0, 30.0], "ms").expect("even stats");
        assert_eq!(even.median, 25.0);
        assert!(compute_metric_stats(&[], "ms").is_none());
    }

    #[test]
    fn comparison_detects_slow_search_delta() {
        let base = VariantSummary {
            variant: "baseline".to_string(),
            broken_mode: None,
            samples: Vec::new(),
            all_scenarios_passed: true,
            all_cleanups_confirmed: true,
            startup_ms: compute_metric_stats(&[1200.0, 1250.0], "ms"),
            sign_in_action_ms: compute_metric_stats(&[150.0, 170.0], "ms"),
            search_action_ms: compute_metric_stats(&[80.0, 90.0], "ms"),
            total_scenario_ms: compute_metric_stats(&[2500.0, 2600.0], "ms"),
            cpu_percent: compute_metric_stats(&[1.5, 2.0], "percent_core_normalized"),
            peak_working_set_bytes: compute_metric_stats(&[50_000_000.0, 52_000_000.0], "bytes"),
        };
        let slow = VariantSummary {
            variant: "slow_search".to_string(),
            broken_mode: Some("slow_search".to_string()),
            samples: Vec::new(),
            all_scenarios_passed: true,
            all_cleanups_confirmed: true,
            startup_ms: compute_metric_stats(&[1210.0, 1240.0], "ms"),
            sign_in_action_ms: compute_metric_stats(&[155.0, 165.0], "ms"),
            search_action_ms: compute_metric_stats(&[430.0, 440.0], "ms"),
            total_scenario_ms: compute_metric_stats(&[2850.0, 2950.0], "ms"),
            cpu_percent: compute_metric_stats(&[1.6, 2.1], "percent_core_normalized"),
            peak_working_set_bytes: compute_metric_stats(&[51_000_000.0, 53_000_000.0], "bytes"),
        };

        let cmp = compare_variants(&base, &slow);
        assert_eq!(cmp.search_action_delta_ms, Some(350.0));
        assert!(cmp.slow_search_regression_observed);

        let same = compare_variants(&base, &base);
        assert_eq!(same.search_action_delta_ms, Some(0.0));
        assert!(!same.slow_search_regression_observed);
    }

    #[test]
    fn source_evidence_links_actual_seeded_fixture_and_marks_other_unknown() {
        let links = collect_source_evidence();
        assert_eq!(links.len(), 3);

        let backend = &links[0];
        assert_eq!(backend.link_status, "syntactic_fixture_marker");
        assert_eq!(
            backend.file_path.as_deref(),
            Some("fixtures/web/vite.config.mjs")
        );
        assert!(backend.line_number.is_some());
        assert_eq!(backend.file_sha256.as_ref().map(String::len), Some(64));

        let frontend = &links[1];
        assert_eq!(frontend.link_status, "syntactic_fixture_marker");
        assert_eq!(
            frontend.file_path.as_deref(),
            Some("fixtures/web/src/App.tsx")
        );
        assert!(frontend.line_number.is_some());

        let unknown = &links[2];
        assert_eq!(unknown.link_status, "unknown");
        assert!(unknown.file_path.is_none());
    }

    #[cfg(windows)]
    #[test]
    fn win_perf_samples_current_process_with_real_win32_apis() {
        let pid = std::process::id();
        let cpus = win_perf::logical_processor_count().expect("logical CPU count");
        assert!(cpus >= 1);

        let initial = win_perf::sample_single_pid(pid, None).expect("sample current process");
        assert_eq!(initial.pid, pid);
        assert!(initial.start_time_100ns > 0);
        assert!(initial.working_set_bytes > 0);

        let tree =
            win_perf::sample_owned_tree_once(pid, initial.start_time_100ns).expect("owned tree");
        assert!(tree.iter().any(|p| p.pid == pid));

        let mismatched = win_perf::sample_owned_tree_once(pid, initial.start_time_100ns + 1);
        assert!(
            mismatched.is_none(),
            "mismatched start identity must fail closed"
        );
    }

    #[test]
    fn measure_with_samples_rejects_out_of_bounds() {
        assert!(measure_with_samples(0).is_err());
        assert!(measure_with_samples(MAX_SAMPLE_COUNT + 1).is_err());
    }
}
