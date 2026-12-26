use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Component, Path, PathBuf};

/// Supported schema version for the consolidated pilot report and approved local artifacts.
pub const SCHEMA_VERSION: u32 = 1;

/// Maximum bytes read from any single JSON evidence artifact.
const MAX_JSON_ARTIFACT_BYTES: usize = 512 * 1024;

/// Maximum bytes allowed for an approved local SQLite index file before inspection.
const MAX_SQLITE_ARTIFACT_BYTES: u64 = 16 * 1024 * 1024;

/// Maximum directory entries inspected per evidence subdirectory.
const MAX_DIR_ENTRIES: usize = 256;

/// Approved fixture/component identifiers within S0-S8 pilot scope.
const APPROVED_COMPONENT_IDS: &[&str] = &[
    "qa-forge-web-fixture",
    "qa-forge-tauri-fixture",
    "qa-forge-winforms-fixture",
    "qa-forge-wpf-fixture",
];

/// Approved S7b performance workload identifiers.
const APPROVED_WORKLOAD_IDS: &[&str] = &["qa-forge-web-fixture:WEB-FORM-001"];

/// Consolidated read-only pilot report (S8-T02).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PilotReport {
    pub schema_version: u32,
    pub report_mode: ReportMode,
    pub release_verdict: ReleaseVerdict,
    pub verdict_reason_codes: Vec<String>,
    pub provenance: ProvenanceInfo,
    pub independent_assertions: AssertionsSummary,
    pub diagnostics: DiagnosticsSummary,
    pub performance: PerformanceSummary,
    pub inventory: InventorySummary,
    pub platform_capabilities: Vec<PlatformCapabilityEntry>,
    pub s7_limits: Vec<KnownLimit>,
    pub findings: Vec<NormalizedFinding>,
    pub unknown_and_incomplete: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportMode {
    OptInReadOnlyLocal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReleaseVerdict {
    Passed,
    Failed,
    Blocked,
    Incomplete,
    Inconclusive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceStatus {
    VerifiedHistorical,
    VerifiedCurrent,
    Failed,
    Missing,
    Malformed,
    WrongScope,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ProvenanceInfo {
    pub read_only: bool,
    pub network_egress: bool,
    pub approved_root_kind: &'static str,
    pub historical_evidence_only: bool,
    pub checked_artifacts: Vec<ArtifactCheckSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ArtifactCheckSummary {
    pub artifact_key: &'static str,
    pub status: EvidenceStatus,
    pub is_current_run: bool,
    pub schema_version: Option<u32>,
    pub record_count: usize,
    pub reason_code: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AssertionsSummary {
    pub status: EvidenceStatus,
    pub is_current_run: bool,
    pub business_oracle_status: EvidenceStatus,
    pub total_checks: usize,
    pub passed_checks: usize,
    pub failed_checks: usize,
    pub reason_code: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiagnosticsSummary {
    pub status: EvidenceStatus,
    pub is_current_run: bool,
    pub observability_records_valid: usize,
    pub observability_records_stopped: usize,
    pub observability_records_failed_or_active: usize,
    pub observability_records_malformed: usize,
    pub observability_records_wrong_scope: usize,
    pub dev_state_records_valid: usize,
    pub dev_state_cleanup_confirmed: usize,
    pub dev_state_cleanup_missing_or_false: usize,
    pub dev_state_records_malformed: usize,
    pub dev_state_records_wrong_scope: usize,
    pub scan_truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PerformanceSummary {
    pub status: EvidenceStatus,
    pub is_current_run: bool,
    pub workload_id: Option<String>,
    pub workload_mode: Option<String>,
    pub sample_count_per_variant: Option<usize>,
    pub baseline_all_passed: Option<bool>,
    pub slow_fixture_all_passed: Option<bool>,
    pub cleanup_confirmed: Option<bool>,
    pub slow_search_regression_observed: Option<bool>,
    pub baseline_search_median_ms: Option<f64>,
    pub slow_search_median_ms: Option<f64>,
    pub packaged_metrics_available: bool,
    pub tracing_available: bool,
    pub reason_code: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct InventorySummary {
    pub status: EvidenceStatus,
    pub is_current_run: bool,
    pub total_files: usize,
    pub total_symbols: usize,
    pub total_controls: usize,
    pub total_edges: usize,
    pub parse_error_files: usize,
    pub unsupported_files: usize,
    pub reason_code: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PlatformCapabilityEntry {
    pub platform_id: &'static str,
    pub driver_surface: &'static str,
    pub support_status: &'static str,
    pub style_and_visual: &'static str,
    pub known_limits: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct KnownLimit {
    pub area: &'static str,
    pub limit_code: &'static str,
    pub summary: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct NormalizedFinding {
    pub code: &'static str,
    pub category: &'static str,
    pub severity: &'static str,
    pub confidence: &'static str,
    pub status: &'static str,
    pub artifact_key: &'static str,
}

#[derive(Debug, Deserialize)]
struct RawPerformanceReport {
    schema_version: u32,
    workload_id: String,
    workload_mode: String,
    packaged_metrics_available: bool,
    tracing_available: bool,
    sample_count_per_variant: usize,
    baseline: RawVariantSummary,
    slow_fixture: RawVariantSummary,
    comparison: RawComparisonSummary,
    cleanup_confirmed: bool,
}

#[derive(Debug, Deserialize)]
struct RawVariantSummary {
    all_scenarios_passed: bool,
    search_action_ms: RawMetricStats,
}

#[derive(Debug, Deserialize)]
struct RawMetricStats {
    median: f64,
}

#[derive(Debug, Deserialize)]
struct RawComparisonSummary {
    slow_search_regression_observed: bool,
}

#[derive(Debug, Deserialize)]
struct RawObservabilityRecord {
    schema_version: u32,
    run_id: String,
    component_id: String,
    status: String,
    final_stdout_bytes: Option<u64>,
    final_stderr_bytes: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct RawDevStateRecord {
    schema_version: u32,
    run_id: String,
    component_id: String,
    status: String,
    exit_code: Option<i32>,
    cleanup_confirmed: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct RawBusinessOracleReport {
    schema_version: u32,
    target: String,
    passed: bool,
    requirements: Vec<RawOracleCheck>,
}

#[derive(Debug, Deserialize)]
struct RawOracleCheck {
    passed: bool,
}

/// Renders the consolidated read-only pilot report from the approved local `.qa-data` root.
///
/// This function is strictly read-only, makes no network requests, and never launches
/// browsers, fixtures, or worker processes.
pub fn render() -> Result<PilotReport, String> {
    let repo_root = fs::canonicalize(env!("CARGO_MANIFEST_DIR"))
        .map_err(|_| "approved repository root is unavailable".to_string())?;
    let qa_data_root = repo_root.join(".qa-data");
    render_from_root(&qa_data_root)
}

/// Renders the consolidated read-only pilot report from an explicit `.qa-data` directory.
///
/// Missing evidence is represented explicitly as `Missing` / `Incomplete` and never
/// promoted to `Passed`. Symlinks, junctions, path traversal, oversized files, malformed
/// payloads, and wrong-scope identifiers are rejected or flagged.
pub fn render_from_root(qa_data_root: &Path) -> Result<PilotReport, String> {
    let mut findings = Vec::new();
    let mut unknown_and_incomplete = BTreeSet::new();
    let mut checked_artifacts = Vec::new();

    if has_parent_traversal(qa_data_root) {
        return Err("approved qa-data root contains forbidden path traversal".to_string());
    }

    let canonical_root = match ensure_safe_root_dir(qa_data_root) {
        Ok(Some(root)) => root,
        Ok(None) => {
            return Ok(build_missing_root_report());
        }
        Err(reason_code) => {
            return Err(format!("approved qa-data root rejected: {reason_code}"));
        }
    };

    let performance = inspect_performance(&canonical_root, &mut findings);
    checked_artifacts.push(ArtifactCheckSummary {
        artifact_key: "s7_performance_json",
        status: performance.status,
        is_current_run: performance.is_current_run,
        schema_version: if matches!(
            performance.status,
            EvidenceStatus::VerifiedHistorical | EvidenceStatus::Failed
        ) {
            Some(SCHEMA_VERSION)
        } else {
            None
        },
        record_count: usize::from(
            performance.status != EvidenceStatus::Missing
                && performance.status != EvidenceStatus::Malformed,
        ),
        reason_code: performance.reason_code,
    });

    let inventory = inspect_source_index(&canonical_root, &mut findings);
    checked_artifacts.push(ArtifactCheckSummary {
        artifact_key: "s7_source_index_sqlite",
        status: inventory.status,
        is_current_run: inventory.is_current_run,
        schema_version: if inventory.status == EvidenceStatus::VerifiedHistorical {
            Some(SCHEMA_VERSION)
        } else {
            None
        },
        record_count: inventory.total_files,
        reason_code: inventory.reason_code,
    });

    let diagnostics = inspect_diagnostics(&canonical_root, &mut findings);
    checked_artifacts.push(ArtifactCheckSummary {
        artifact_key: "s4_observability_records",
        status: if diagnostics.observability_records_malformed > 0 {
            EvidenceStatus::Malformed
        } else if diagnostics.observability_records_wrong_scope > 0 {
            EvidenceStatus::WrongScope
        } else if diagnostics.observability_records_failed_or_active > 0 {
            EvidenceStatus::Failed
        } else if diagnostics.observability_records_valid > 0 {
            EvidenceStatus::VerifiedHistorical
        } else {
            EvidenceStatus::Missing
        },
        is_current_run: false,
        schema_version: if diagnostics.observability_records_valid > 0 {
            Some(SCHEMA_VERSION)
        } else {
            None
        },
        record_count: diagnostics.observability_records_valid,
        reason_code: if diagnostics.observability_records_valid > 0 {
            "historical_observability_records_scanned"
        } else {
            "missing_observability_records"
        },
    });
    checked_artifacts.push(ArtifactCheckSummary {
        artifact_key: "s1_dev_state_records",
        status: if diagnostics.dev_state_records_malformed > 0 {
            EvidenceStatus::Malformed
        } else if diagnostics.dev_state_records_wrong_scope > 0 {
            EvidenceStatus::WrongScope
        } else if diagnostics.dev_state_cleanup_missing_or_false > 0 {
            EvidenceStatus::Failed
        } else if diagnostics.dev_state_records_valid > 0 {
            EvidenceStatus::VerifiedHistorical
        } else {
            EvidenceStatus::Missing
        },
        is_current_run: false,
        schema_version: if diagnostics.dev_state_records_valid > 0 {
            Some(SCHEMA_VERSION)
        } else {
            None
        },
        record_count: diagnostics.dev_state_records_valid,
        reason_code: if diagnostics.dev_state_records_valid > 0 {
            "historical_dev_state_records_scanned"
        } else {
            "missing_dev_state_records"
        },
    });

    let independent_assertions = inspect_assertions(&canonical_root, &mut findings);
    checked_artifacts.push(ArtifactCheckSummary {
        artifact_key: "s7_business_oracle_json",
        status: independent_assertions.business_oracle_status,
        is_current_run: independent_assertions.is_current_run,
        schema_version: if matches!(
            independent_assertions.business_oracle_status,
            EvidenceStatus::VerifiedHistorical | EvidenceStatus::Failed
        ) {
            Some(SCHEMA_VERSION)
        } else {
            None
        },
        record_count: independent_assertions.total_checks,
        reason_code: independent_assertions.reason_code,
    });

    collect_unknowns(
        &performance,
        &inventory,
        &diagnostics,
        &independent_assertions,
        &mut unknown_and_incomplete,
    );

    let (release_verdict, verdict_reason_codes) = compute_release_verdict(
        &performance,
        &inventory,
        &diagnostics,
        &independent_assertions,
        &unknown_and_incomplete,
    );

    Ok(PilotReport {
        schema_version: SCHEMA_VERSION,
        report_mode: ReportMode::OptInReadOnlyLocal,
        release_verdict,
        verdict_reason_codes,
        provenance: ProvenanceInfo {
            read_only: true,
            network_egress: false,
            approved_root_kind: "local_qa_data",
            historical_evidence_only: true,
            checked_artifacts,
        },
        independent_assertions,
        diagnostics,
        performance,
        inventory,
        platform_capabilities: build_platform_capabilities(),
        s7_limits: build_s7_limits(),
        findings,
        unknown_and_incomplete: unknown_and_incomplete.into_iter().collect(),
    })
}

fn build_missing_root_report() -> PilotReport {
    let unknown_and_incomplete = vec![
        "qa_data_root_missing".to_string(),
        "s7_performance_missing".to_string(),
        "s7_source_index_missing".to_string(),
        "s7_business_oracle_missing".to_string(),
        "observability_evidence_missing".to_string(),
        "dev_state_evidence_missing".to_string(),
        "no_current_live_run_in_read_only_report".to_string(),
    ];
    PilotReport {
        schema_version: SCHEMA_VERSION,
        report_mode: ReportMode::OptInReadOnlyLocal,
        release_verdict: ReleaseVerdict::Incomplete,
        verdict_reason_codes: vec!["qa_data_root_missing".to_string()],
        provenance: ProvenanceInfo {
            read_only: true,
            network_egress: false,
            approved_root_kind: "local_qa_data",
            historical_evidence_only: true,
            checked_artifacts: vec![ArtifactCheckSummary {
                artifact_key: "qa_data_root",
                status: EvidenceStatus::Missing,
                is_current_run: false,
                schema_version: None,
                record_count: 0,
                reason_code: "qa_data_root_missing",
            }],
        },
        independent_assertions: AssertionsSummary {
            status: EvidenceStatus::Missing,
            is_current_run: false,
            business_oracle_status: EvidenceStatus::Missing,
            total_checks: 0,
            passed_checks: 0,
            failed_checks: 0,
            reason_code: "qa_data_root_missing",
        },
        diagnostics: DiagnosticsSummary {
            status: EvidenceStatus::Missing,
            is_current_run: false,
            observability_records_valid: 0,
            observability_records_stopped: 0,
            observability_records_failed_or_active: 0,
            observability_records_malformed: 0,
            observability_records_wrong_scope: 0,
            dev_state_records_valid: 0,
            dev_state_cleanup_confirmed: 0,
            dev_state_cleanup_missing_or_false: 0,
            dev_state_records_malformed: 0,
            dev_state_records_wrong_scope: 0,
            scan_truncated: false,
        },
        performance: PerformanceSummary {
            status: EvidenceStatus::Missing,
            is_current_run: false,
            workload_id: None,
            workload_mode: None,
            sample_count_per_variant: None,
            baseline_all_passed: None,
            slow_fixture_all_passed: None,
            cleanup_confirmed: None,
            slow_search_regression_observed: None,
            baseline_search_median_ms: None,
            slow_search_median_ms: None,
            packaged_metrics_available: false,
            tracing_available: false,
            reason_code: "qa_data_root_missing",
        },
        inventory: InventorySummary {
            status: EvidenceStatus::Missing,
            is_current_run: false,
            total_files: 0,
            total_symbols: 0,
            total_controls: 0,
            total_edges: 0,
            parse_error_files: 0,
            unsupported_files: 0,
            reason_code: "qa_data_root_missing",
        },
        platform_capabilities: build_platform_capabilities(),
        s7_limits: build_s7_limits(),
        findings: vec![NormalizedFinding {
            code: "missing_qa_data_root",
            category: "completeness",
            severity: "high",
            confidence: "high",
            status: "incomplete",
            artifact_key: "qa_data_root",
        }],
        unknown_and_incomplete,
    }
}

fn has_parent_traversal(path: &Path) -> bool {
    path.components().any(|c| matches!(c, Component::ParentDir))
}

fn reject_symlink_or_junction(path: &Path) -> Result<fs::Metadata, &'static str> {
    let meta = fs::symlink_metadata(path).map_err(|_| "metadata_unreadable")?;
    if meta.file_type().is_symlink() {
        return Err("symlink_rejected");
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return Err("reparse_point_rejected");
        }
    }
    Ok(meta)
}

fn ensure_safe_root_dir(root: &Path) -> Result<Option<PathBuf>, &'static str> {
    match fs::symlink_metadata(root) {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("root_metadata_unreadable"),
    }
    let meta = reject_symlink_or_junction(root)?;
    if !meta.is_dir() {
        return Err("root_not_directory");
    }
    let canonical = fs::canonicalize(root).map_err(|_| "root_canonicalize_failed")?;
    Ok(Some(canonical))
}

fn resolve_bounded_child(
    canonical_root: &Path,
    relative: &Path,
) -> Result<Option<PathBuf>, &'static str> {
    if relative.is_absolute() || has_parent_traversal(relative) {
        return Err("invalid_relative_path");
    }
    let mut current = canonical_root.to_path_buf();
    for comp in relative.components() {
        current.push(comp);
        match fs::symlink_metadata(&current) {
            Ok(_) => {
                reject_symlink_or_junction(&current)?;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err("child_metadata_unreadable"),
        }
    }
    let canonical_child = fs::canonicalize(&current).map_err(|_| "child_canonicalize_failed")?;
    if !canonical_child.starts_with(canonical_root) {
        return Err("path_escaped_approved_root");
    }
    Ok(Some(canonical_child))
}

fn read_bounded_json_file(
    canonical_root: &Path,
    relative: &Path,
) -> Result<Option<Vec<u8>>, &'static str> {
    let Some(path) = resolve_bounded_child(canonical_root, relative)? else {
        return Ok(None);
    };
    let meta = reject_symlink_or_junction(&path)?;
    if !meta.is_file() {
        return Err("expected_regular_file");
    }
    if meta.len() > MAX_JSON_ARTIFACT_BYTES as u64 {
        return Err("artifact_exceeds_byte_bound");
    }
    let file = File::open(&path).map_err(|_| "file_open_failed")?;
    let mut buf = Vec::with_capacity(meta.len().min(MAX_JSON_ARTIFACT_BYTES as u64) as usize);
    let mut limited = file.take((MAX_JSON_ARTIFACT_BYTES + 1) as u64);
    limited
        .read_to_end(&mut buf)
        .map_err(|_| "file_read_failed")?;
    if buf.len() > MAX_JSON_ARTIFACT_BYTES {
        return Err("artifact_exceeds_byte_bound");
    }
    Ok(Some(buf))
}

fn inspect_performance(
    canonical_root: &Path,
    findings: &mut Vec<NormalizedFinding>,
) -> PerformanceSummary {
    let rel = Path::new("s7-performance.json");
    let raw_bytes = match read_bounded_json_file(canonical_root, rel) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => {
            return PerformanceSummary {
                status: EvidenceStatus::Missing,
                is_current_run: false,
                workload_id: None,
                workload_mode: None,
                sample_count_per_variant: None,
                baseline_all_passed: None,
                slow_fixture_all_passed: None,
                cleanup_confirmed: None,
                slow_search_regression_observed: None,
                baseline_search_median_ms: None,
                slow_search_median_ms: None,
                packaged_metrics_available: false,
                tracing_available: false,
                reason_code: "missing_s7_performance_json",
            };
        }
        Err(code) => {
            findings.push(NormalizedFinding {
                code: "malformed_or_unsafe_performance_artifact",
                category: "schema_or_boundary",
                severity: "high",
                confidence: "high",
                status: "malformed",
                artifact_key: "s7_performance_json",
            });
            return PerformanceSummary {
                status: EvidenceStatus::Malformed,
                is_current_run: false,
                workload_id: None,
                workload_mode: None,
                sample_count_per_variant: None,
                baseline_all_passed: None,
                slow_fixture_all_passed: None,
                cleanup_confirmed: None,
                slow_search_regression_observed: None,
                baseline_search_median_ms: None,
                slow_search_median_ms: None,
                packaged_metrics_available: false,
                tracing_available: false,
                reason_code: code,
            };
        }
    };

    let parsed: RawPerformanceReport = match serde_json::from_slice(&raw_bytes) {
        Ok(v) => v,
        Err(_) => {
            findings.push(NormalizedFinding {
                code: "invalid_performance_json",
                category: "schema",
                severity: "high",
                confidence: "high",
                status: "malformed",
                artifact_key: "s7_performance_json",
            });
            return PerformanceSummary {
                status: EvidenceStatus::Malformed,
                is_current_run: false,
                workload_id: None,
                workload_mode: None,
                sample_count_per_variant: None,
                baseline_all_passed: None,
                slow_fixture_all_passed: None,
                cleanup_confirmed: None,
                slow_search_regression_observed: None,
                baseline_search_median_ms: None,
                slow_search_median_ms: None,
                packaged_metrics_available: false,
                tracing_available: false,
                reason_code: "invalid_performance_json",
            };
        }
    };

    if parsed.schema_version != SCHEMA_VERSION {
        findings.push(NormalizedFinding {
            code: "unsupported_performance_schema_version",
            category: "schema",
            severity: "high",
            confidence: "high",
            status: "malformed",
            artifact_key: "s7_performance_json",
        });
        return PerformanceSummary {
            status: EvidenceStatus::Malformed,
            is_current_run: false,
            workload_id: None,
            workload_mode: None,
            sample_count_per_variant: None,
            baseline_all_passed: None,
            slow_fixture_all_passed: None,
            cleanup_confirmed: None,
            slow_search_regression_observed: None,
            baseline_search_median_ms: None,
            slow_search_median_ms: None,
            packaged_metrics_available: false,
            tracing_available: false,
            reason_code: "unsupported_schema_version",
        };
    }

    if !APPROVED_WORKLOAD_IDS.contains(&parsed.workload_id.as_str()) {
        findings.push(NormalizedFinding {
            code: "unapproved_performance_workload_scope",
            category: "scope",
            severity: "high",
            confidence: "high",
            status: "wrong_scope",
            artifact_key: "s7_performance_json",
        });
        return PerformanceSummary {
            status: EvidenceStatus::WrongScope,
            is_current_run: false,
            workload_id: None,
            workload_mode: None,
            sample_count_per_variant: None,
            baseline_all_passed: None,
            slow_fixture_all_passed: None,
            cleanup_confirmed: None,
            slow_search_regression_observed: None,
            baseline_search_median_ms: None,
            slow_search_median_ms: None,
            packaged_metrics_available: false,
            tracing_available: false,
            reason_code: "wrong_workload_scope",
        };
    }

    let failed = !parsed.baseline.all_scenarios_passed
        || !parsed.slow_fixture.all_scenarios_passed
        || !parsed.cleanup_confirmed;

    if failed {
        findings.push(NormalizedFinding {
            code: "performance_workload_or_cleanup_failed",
            category: "performance",
            severity: "high",
            confidence: "high",
            status: "failed",
            artifact_key: "s7_performance_json",
        });
    }

    PerformanceSummary {
        status: if failed {
            EvidenceStatus::Failed
        } else {
            EvidenceStatus::VerifiedHistorical
        },
        is_current_run: false,
        workload_id: Some(parsed.workload_id),
        workload_mode: Some(normalize_mode(&parsed.workload_mode)),
        sample_count_per_variant: Some(parsed.sample_count_per_variant),
        baseline_all_passed: Some(parsed.baseline.all_scenarios_passed),
        slow_fixture_all_passed: Some(parsed.slow_fixture.all_scenarios_passed),
        cleanup_confirmed: Some(parsed.cleanup_confirmed),
        slow_search_regression_observed: Some(parsed.comparison.slow_search_regression_observed),
        baseline_search_median_ms: Some(parsed.baseline.search_action_ms.median),
        slow_search_median_ms: Some(parsed.slow_fixture.search_action_ms.median),
        packaged_metrics_available: parsed.packaged_metrics_available,
        tracing_available: parsed.tracing_available,
        reason_code: if failed {
            "historical_performance_failed"
        } else {
            "historical_s7b_dev_evidence_verified"
        },
    }
}

fn normalize_mode(mode: &str) -> String {
    match mode {
        "dev" | "packaged" => mode.to_string(),
        _ => "unknown".to_string(),
    }
}

fn inspect_source_index(
    canonical_root: &Path,
    findings: &mut Vec<NormalizedFinding>,
) -> InventorySummary {
    let rel = Path::new("source-index").join("tauri.sqlite3");
    let db_path = match resolve_bounded_child(canonical_root, &rel) {
        Ok(Some(p)) => p,
        Ok(None) => {
            return InventorySummary {
                status: EvidenceStatus::Missing,
                is_current_run: false,
                total_files: 0,
                total_symbols: 0,
                total_controls: 0,
                total_edges: 0,
                parse_error_files: 0,
                unsupported_files: 0,
                reason_code: "missing_source_index_sqlite",
            };
        }
        Err(code) => {
            findings.push(NormalizedFinding {
                code: "unsafe_source_index_path",
                category: "boundary",
                severity: "high",
                confidence: "high",
                status: "malformed",
                artifact_key: "s7_source_index_sqlite",
            });
            return InventorySummary {
                status: EvidenceStatus::Malformed,
                is_current_run: false,
                total_files: 0,
                total_symbols: 0,
                total_controls: 0,
                total_edges: 0,
                parse_error_files: 0,
                unsupported_files: 0,
                reason_code: code,
            };
        }
    };

    let meta = match reject_symlink_or_junction(&db_path) {
        Ok(m) if m.is_file() && m.len() <= MAX_SQLITE_ARTIFACT_BYTES => m,
        _ => {
            findings.push(NormalizedFinding {
                code: "invalid_source_index_file",
                category: "schema_or_boundary",
                severity: "high",
                confidence: "high",
                status: "malformed",
                artifact_key: "s7_source_index_sqlite",
            });
            return InventorySummary {
                status: EvidenceStatus::Malformed,
                is_current_run: false,
                total_files: 0,
                total_symbols: 0,
                total_controls: 0,
                total_edges: 0,
                parse_error_files: 0,
                unsupported_files: 0,
                reason_code: "invalid_or_oversized_sqlite",
            };
        }
    };
    let _ = meta;

    let conn = match Connection::open_with_flags(
        &db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    ) {
        Ok(c) => c,
        Err(_) => {
            findings.push(NormalizedFinding {
                code: "unreadable_source_index_sqlite",
                category: "schema",
                severity: "high",
                confidence: "high",
                status: "malformed",
                artifact_key: "s7_source_index_sqlite",
            });
            return InventorySummary {
                status: EvidenceStatus::Malformed,
                is_current_run: false,
                total_files: 0,
                total_symbols: 0,
                total_controls: 0,
                total_edges: 0,
                parse_error_files: 0,
                unsupported_files: 0,
                reason_code: "sqlite_open_read_only_failed",
            };
        }
    };

    let expected_tables = ["index_metadata", "files", "symbols", "controls", "edges"];
    for table in expected_tables {
        let exists: Result<i64, _> = conn.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [table],
            |row| row.get(0),
        );
        if !matches!(exists, Ok(1)) {
            findings.push(NormalizedFinding {
                code: "source_index_schema_mismatch",
                category: "schema",
                severity: "high",
                confidence: "high",
                status: "malformed",
                artifact_key: "s7_source_index_sqlite",
            });
            return InventorySummary {
                status: EvidenceStatus::Malformed,
                is_current_run: false,
                total_files: 0,
                total_symbols: 0,
                total_controls: 0,
                total_edges: 0,
                parse_error_files: 0,
                unsupported_files: 0,
                reason_code: "source_index_missing_tables",
            };
        }
    }

    let wrong_scope_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM files WHERE component_id NOT IN ('tauri-react-ui', 'tauri-host', 'qa-forge-core', 'web-fixture', 'target-csharp-mcp', 'windows-ui-worker', 'workspace-other')",
            [],
            |row| row.get(0),
        )
        .unwrap_or(-1);
    if wrong_scope_count != 0 {
        findings.push(NormalizedFinding {
            code: "source_index_wrong_component_scope",
            category: "scope",
            severity: "high",
            confidence: "high",
            status: "wrong_scope",
            artifact_key: "s7_source_index_sqlite",
        });
        return InventorySummary {
            status: EvidenceStatus::WrongScope,
            is_current_run: false,
            total_files: 0,
            total_symbols: 0,
            total_controls: 0,
            total_edges: 0,
            parse_error_files: 0,
            unsupported_files: 0,
            reason_code: "source_index_wrong_scope",
        };
    }

    let total_files = query_count(&conn, "SELECT COUNT(*) FROM files");
    let total_symbols = query_count(&conn, "SELECT COUNT(*) FROM symbols");
    let total_controls = query_count(&conn, "SELECT COUNT(*) FROM controls");
    let total_edges = query_count(&conn, "SELECT COUNT(*) FROM edges");
    let parse_error_files = query_count(
        &conn,
        "SELECT COUNT(*) FROM files WHERE status = 'parse_error'",
    );
    let unsupported_files = query_count(
        &conn,
        "SELECT COUNT(*) FROM files WHERE status = 'unsupported'",
    );

    InventorySummary {
        status: EvidenceStatus::VerifiedHistorical,
        is_current_run: false,
        total_files,
        total_symbols,
        total_controls,
        total_edges,
        parse_error_files,
        unsupported_files,
        reason_code: "historical_s7a_source_index_verified",
    }
}

fn query_count(conn: &Connection, sql: &str) -> usize {
    conn.query_row(sql, [], |row| row.get::<_, i64>(0))
        .ok()
        .and_then(|v| usize::try_from(v).ok())
        .unwrap_or(0)
}

fn inspect_diagnostics(
    canonical_root: &Path,
    findings: &mut Vec<NormalizedFinding>,
) -> DiagnosticsSummary {
    let mut summary = DiagnosticsSummary {
        status: EvidenceStatus::Missing,
        is_current_run: false,
        observability_records_valid: 0,
        observability_records_stopped: 0,
        observability_records_failed_or_active: 0,
        observability_records_malformed: 0,
        observability_records_wrong_scope: 0,
        dev_state_records_valid: 0,
        dev_state_cleanup_confirmed: 0,
        dev_state_cleanup_missing_or_false: 0,
        dev_state_records_malformed: 0,
        dev_state_records_wrong_scope: 0,
        scan_truncated: false,
    };

    if let Ok(Some(obs_dir)) = resolve_bounded_child(canonical_root, Path::new("observability"))
        && let Ok(entries) = fs::read_dir(&obs_dir)
    {
        for (idx, entry) in entries.enumerate() {
            if idx >= MAX_DIR_ENTRIES {
                summary.scan_truncated = true;
                break;
            }
            let Ok(entry) = entry else {
                summary.observability_records_malformed += 1;
                continue;
            };
            let file_name = entry.file_name();
            let Some(name_str) = file_name.to_str() else {
                summary.observability_records_malformed += 1;
                continue;
            };
            if !name_str.ends_with(".json") {
                continue;
            }
            let rel = Path::new("observability").join(name_str);
            match read_bounded_json_file(canonical_root, &rel) {
                Ok(Some(bytes)) => match serde_json::from_slice::<RawObservabilityRecord>(&bytes) {
                    Ok(rec)
                        if rec.schema_version == SCHEMA_VERSION
                            && !rec.run_id.trim().is_empty() =>
                    {
                        if !APPROVED_COMPONENT_IDS.contains(&rec.component_id.as_str()) {
                            summary.observability_records_wrong_scope += 1;
                        } else {
                            let _ = (rec.final_stdout_bytes, rec.final_stderr_bytes);
                            summary.observability_records_valid += 1;
                            if rec.status == "stopped" {
                                summary.observability_records_stopped += 1;
                            } else {
                                summary.observability_records_failed_or_active += 1;
                            }
                        }
                    }
                    _ => summary.observability_records_malformed += 1,
                },
                Ok(None) | Err(_) => summary.observability_records_malformed += 1,
            }
        }
    }

    if let Ok(Some(dev_dir)) = resolve_bounded_child(canonical_root, Path::new("dev"))
        && let Ok(entries) = fs::read_dir(&dev_dir)
    {
        for (idx, entry) in entries.enumerate() {
            if idx >= MAX_DIR_ENTRIES {
                summary.scan_truncated = true;
                break;
            }
            let Ok(entry) = entry else {
                summary.dev_state_records_malformed += 1;
                continue;
            };
            let file_name = entry.file_name();
            let Some(dir_name) = file_name.to_str() else {
                summary.dev_state_records_malformed += 1;
                continue;
            };
            let entry_path = entry.path();
            if reject_symlink_or_junction(&entry_path)
                .map(|m| !m.is_dir())
                .unwrap_or(true)
            {
                continue;
            }
            let rel = Path::new("dev").join(dir_name).join("state.json");
            match read_bounded_json_file(canonical_root, &rel) {
                Ok(Some(bytes)) => match serde_json::from_slice::<RawDevStateRecord>(&bytes) {
                    Ok(rec)
                        if rec.schema_version == SCHEMA_VERSION
                            && !rec.run_id.trim().is_empty() =>
                    {
                        if !APPROVED_COMPONENT_IDS.contains(&rec.component_id.as_str()) {
                            summary.dev_state_records_wrong_scope += 1;
                        } else {
                            let _ = (rec.status.as_str(), rec.exit_code);
                            summary.dev_state_records_valid += 1;
                            if rec.cleanup_confirmed == Some(true) {
                                summary.dev_state_cleanup_confirmed += 1;
                            } else {
                                summary.dev_state_cleanup_missing_or_false += 1;
                            }
                        }
                    }
                    _ => summary.dev_state_records_malformed += 1,
                },
                Ok(None) => {}
                Err(_) => summary.dev_state_records_malformed += 1,
            }
        }
    }

    if summary.observability_records_malformed > 0 || summary.dev_state_records_malformed > 0 {
        findings.push(NormalizedFinding {
            code: "malformed_diagnostic_records_detected",
            category: "schema",
            severity: "medium",
            confidence: "high",
            status: "malformed",
            artifact_key: "diagnostics",
        });
        summary.status = EvidenceStatus::Malformed;
    } else if summary.observability_records_wrong_scope > 0
        || summary.dev_state_records_wrong_scope > 0
    {
        findings.push(NormalizedFinding {
            code: "wrong_scope_diagnostic_records_detected",
            category: "scope",
            severity: "high",
            confidence: "high",
            status: "wrong_scope",
            artifact_key: "diagnostics",
        });
        summary.status = EvidenceStatus::WrongScope;
    } else if summary.observability_records_failed_or_active > 0
        || summary.dev_state_cleanup_missing_or_false > 0
    {
        findings.push(NormalizedFinding {
            code: "uncleaned_or_failed_diagnostic_records_detected",
            category: "diagnostics",
            severity: "high",
            confidence: "high",
            status: "failed",
            artifact_key: "diagnostics",
        });
        summary.status = EvidenceStatus::Failed;
    } else if summary.observability_records_valid > 0 || summary.dev_state_records_valid > 0 {
        summary.status = EvidenceStatus::VerifiedHistorical;
    }

    summary
}

fn inspect_assertions(
    canonical_root: &Path,
    findings: &mut Vec<NormalizedFinding>,
) -> AssertionsSummary {
    let rel = Path::new("s7-business-oracle.json");
    let raw_bytes = match read_bounded_json_file(canonical_root, rel) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => {
            return AssertionsSummary {
                status: EvidenceStatus::Missing,
                is_current_run: false,
                business_oracle_status: EvidenceStatus::Missing,
                total_checks: 0,
                passed_checks: 0,
                failed_checks: 0,
                reason_code: "missing_s7_business_oracle_json",
            };
        }
        Err(code) => {
            findings.push(NormalizedFinding {
                code: "malformed_or_unsafe_business_oracle_artifact",
                category: "schema_or_boundary",
                severity: "high",
                confidence: "high",
                status: "malformed",
                artifact_key: "s7_business_oracle_json",
            });
            return AssertionsSummary {
                status: EvidenceStatus::Malformed,
                is_current_run: false,
                business_oracle_status: EvidenceStatus::Malformed,
                total_checks: 0,
                passed_checks: 0,
                failed_checks: 0,
                reason_code: code,
            };
        }
    };

    let parsed: RawBusinessOracleReport = match serde_json::from_slice(&raw_bytes) {
        Ok(v) => v,
        Err(_) => {
            findings.push(NormalizedFinding {
                code: "invalid_business_oracle_json",
                category: "schema",
                severity: "high",
                confidence: "high",
                status: "malformed",
                artifact_key: "s7_business_oracle_json",
            });
            return AssertionsSummary {
                status: EvidenceStatus::Malformed,
                is_current_run: false,
                business_oracle_status: EvidenceStatus::Malformed,
                total_checks: 0,
                passed_checks: 0,
                failed_checks: 0,
                reason_code: "invalid_business_oracle_json",
            };
        }
    };

    if parsed.schema_version != SCHEMA_VERSION {
        findings.push(NormalizedFinding {
            code: "unsupported_business_oracle_schema_version",
            category: "schema",
            severity: "high",
            confidence: "high",
            status: "malformed",
            artifact_key: "s7_business_oracle_json",
        });
        return AssertionsSummary {
            status: EvidenceStatus::Malformed,
            is_current_run: false,
            business_oracle_status: EvidenceStatus::Malformed,
            total_checks: 0,
            passed_checks: 0,
            failed_checks: 0,
            reason_code: "unsupported_schema_version",
        };
    }

    if parsed.target != "synthetic_tauri_order" {
        findings.push(NormalizedFinding {
            code: "unapproved_business_oracle_scope",
            category: "scope",
            severity: "high",
            confidence: "high",
            status: "wrong_scope",
            artifact_key: "s7_business_oracle_json",
        });
        return AssertionsSummary {
            status: EvidenceStatus::WrongScope,
            is_current_run: false,
            business_oracle_status: EvidenceStatus::WrongScope,
            total_checks: 0,
            passed_checks: 0,
            failed_checks: 0,
            reason_code: "wrong_business_oracle_scope",
        };
    }

    let total_checks = parsed.requirements.len();
    let passed_checks = parsed.requirements.iter().filter(|c| c.passed).count();
    let failed_checks = total_checks.saturating_sub(passed_checks);
    let failed = !parsed.passed || failed_checks > 0 || total_checks != 3;

    if failed {
        findings.push(NormalizedFinding {
            code: "business_oracle_assertions_failed",
            category: "assertions",
            severity: "high",
            confidence: "high",
            status: "failed",
            artifact_key: "s7_business_oracle_json",
        });
    }

    let status = if failed {
        EvidenceStatus::Failed
    } else {
        EvidenceStatus::VerifiedHistorical
    };

    AssertionsSummary {
        status,
        is_current_run: false,
        business_oracle_status: status,
        total_checks,
        passed_checks,
        failed_checks,
        reason_code: if failed {
            "historical_business_oracle_failed"
        } else {
            "historical_business_oracle_verified"
        },
    }
}

fn collect_unknowns(
    performance: &PerformanceSummary,
    inventory: &InventorySummary,
    diagnostics: &DiagnosticsSummary,
    assertions: &AssertionsSummary,
    out: &mut BTreeSet<String>,
) {
    out.insert("no_current_live_run_in_read_only_report".to_string());
    if !performance.packaged_metrics_available {
        out.insert("packaged_performance_metrics_unavailable".to_string());
    }
    if !performance.tracing_available {
        out.insert("runtime_tracing_unavailable".to_string());
    }
    if performance.status == EvidenceStatus::Missing {
        out.insert("s7_performance_missing".to_string());
    }
    if inventory.status == EvidenceStatus::Missing {
        out.insert("s7_source_index_missing".to_string());
    }
    if assertions.status == EvidenceStatus::Missing {
        out.insert("s7_business_oracle_missing".to_string());
    }
    if diagnostics.observability_records_valid == 0 {
        out.insert("observability_evidence_missing".to_string());
    }
    if diagnostics.dev_state_records_valid == 0 {
        out.insert("dev_state_evidence_missing".to_string());
    }
    if diagnostics.scan_truncated {
        out.insert("diagnostic_directory_scan_bounded".to_string());
    }
}

fn compute_release_verdict(
    performance: &PerformanceSummary,
    inventory: &InventorySummary,
    diagnostics: &DiagnosticsSummary,
    assertions: &AssertionsSummary,
    unknowns: &BTreeSet<String>,
) -> (ReleaseVerdict, Vec<String>) {
    let statuses = [
        performance.status,
        inventory.status,
        diagnostics.status,
        assertions.status,
    ];

    let mut reasons = Vec::new();
    if statuses.contains(&EvidenceStatus::Failed) {
        reasons.push("failing_evidence_observed".to_string());
        return (ReleaseVerdict::Failed, reasons);
    }
    if statuses.contains(&EvidenceStatus::WrongScope) {
        reasons.push("wrong_scope_evidence_blocked".to_string());
        return (ReleaseVerdict::Blocked, reasons);
    }
    if statuses.contains(&EvidenceStatus::Malformed) {
        reasons.push("malformed_evidence_blocked".to_string());
        return (ReleaseVerdict::Blocked, reasons);
    }

    if statuses.contains(&EvidenceStatus::Missing)
        || statuses.contains(&EvidenceStatus::Unknown)
        || !unknowns.is_empty()
    {
        reasons.push("historical_or_incomplete_local_evidence_only".to_string());
        return (ReleaseVerdict::Incomplete, reasons);
    }

    (
        ReleaseVerdict::Incomplete,
        vec!["read_only_report_cannot_certify_without_current_run".to_string()],
    )
}

fn build_platform_capabilities() -> Vec<PlatformCapabilityEntry> {
    vec![
        PlatformCapabilityEntry {
            platform_id: "windows_chromium_web",
            driver_surface: "direct_cdp_plus_owned_vite_lifecycle",
            support_status: "verified_synthetic_fixture",
            style_and_visual: "cdp_computed_styles_and_masked_png_overlays",
            known_limits: "synthetic_web_fixture_only_not_arbitrary_apps",
        },
        PlatformCapabilityEntry {
            platform_id: "windows_winforms_wpf",
            driver_surface: "custom_csharp_uia_win32_mcp",
            support_status: "verified_synthetic_fixtures",
            style_and_visual: "debug_only_style_helper_plus_masked_png_overlays",
            known_limits: "synthetic_fixtures_only_debug_helper_excluded_in_release",
        },
        PlatformCapabilityEntry {
            platform_id: "windows_tauri_webview2",
            driver_surface: "tauri_target_mcp_plus_windows_uia_and_portable_release",
            support_status: "verified_synthetic_fixture",
            style_and_visual: "web_testids_plus_native_uia_dialogs",
            known_limits: "installer_install_uninstall_and_live_http_oracle_untested",
        },
        PlatformCapabilityEntry {
            platform_id: "non_windows_and_other_browsers",
            driver_surface: "firefox_bidi_electron_java_macos_linux_mobile",
            support_status: "unsupported",
            style_and_visual: "unavailable",
            known_limits: "out_of_pilot_scope_per_guide",
        },
    ]
}

fn build_s7_limits() -> Vec<KnownLimit> {
    vec![
        KnownLimit {
            area: "s7a_source_index",
            limit_code: "syntactic_rust_tsx_only",
            summary: "Tree-sitter Rust/TSX syntactic index only; compiler-resolved links and other languages are outside verified coverage.",
        },
        KnownLimit {
            area: "s7b_performance",
            limit_code: "dev_workload_only_no_tracing",
            summary: "Historical S7b metrics cover dev-mode Vite fixture only; packaged workload, browser PID metrics, and ETW/CDP tracing are unavailable.",
        },
        KnownLimit {
            area: "s7c_business_oracle",
            limit_code: "seeded_ui_observation_not_tauri_integrated",
            summary: "HTTP/SQLite oracle uses seeded UI observation in standalone tests and is not integrated with Tauri GUI.",
        },
    ]
}

#[cfg(test)]
mod tests;
