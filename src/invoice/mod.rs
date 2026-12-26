mod capture;
#[cfg(windows)]
mod native_save;
mod pdf;
mod verify;

use crate::{browser, qa_catalog, runtime, types::OutcomeStatus};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

pub const TARGET: &str = "invoice-fixture";
pub const SUBJECT: &str = "INV-QA-004";
pub const RULE: &str = "INV-01@1";
pub const WORKSPACE: &str = "synthetic-billing";
const MANIFEST: &str = include_str!("../../docs/evidence/INV-QA-004.csv");
const ASSETS: [&str; 3] = ["index.html", "invoice.js", "invoice.css"];
const EMBEDDED_ASSETS: [&[u8]; 3] = [
    include_bytes!("../../fixtures/invoice/index.html"),
    include_bytes!("../../fixtures/invoice/invoice.js"),
    include_bytes!("../../fixtures/invoice/invoice.css"),
];
const MAX_PDF: u64 = 8 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Good,
    FirstPage,
    Duplicate,
    Clipped,
    WrongTotal,
    Alternative,
    Range,
    #[serde(rename = "boundary_11")]
    Boundary11,
    #[serde(rename = "boundary_12")]
    Boundary12,
    #[serde(rename = "boundary_13")]
    Boundary13,
    Cancel,
    Corrupt,
}

impl Mode {
    pub fn workspace(self) -> &'static str {
        if self == Self::Alternative {
            qa_catalog::ALTERNATE_WORKSPACE
        } else {
            WORKSPACE
        }
    }

    pub fn rule_id(self) -> &'static str {
        match self {
            Self::Alternative => "INV-ALT",
            Self::Range
            | Self::Cancel
            | Self::Corrupt
            | Self::Boundary11
            | Self::Boundary12
            | Self::Boundary13 => "INV-02",
            _ => "INV-01",
        }
    }

    pub fn case(self) -> &'static str {
        match self {
            Self::Good => "P01",
            Self::FirstPage => "P02",
            Self::Duplicate => "P03",
            Self::Clipped | Self::WrongTotal => "P04",
            Self::Alternative => "P05",
            Self::Range => "P06",
            Self::Cancel | Self::Corrupt => "P07",
            Self::Boundary11 | Self::Boundary12 | Self::Boundary13 => "P08",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Scope {
    pub workspace: String,
    pub target: String,
    pub subject: String,
    pub rule: String,
    pub case_id: String,
    #[serde(default = "initial_revision")]
    pub case_revision: u32,
    #[serde(default = "initial_revision")]
    pub profile_revision: u32,
    pub build: String,
    pub run_id: String,
    pub transaction: String,
}

fn initial_revision() -> u32 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Artifact {
    pub file: String,
    pub sha256: String,
    pub bytes: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Assertion {
    pub name: String,
    pub expected: serde_json::Value,
    pub actual: serde_json::Value,
    pub status: OutcomeStatus,
    pub scope: Scope,
    pub artifact_sha256: Option<String>,
    pub expectation_sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PageDifference {
    pub page: usize,
    pub expected: Vec<String>,
    pub actual: Vec<String>,
    pub unreadable: Vec<String>,
    pub actual_total: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Run {
    pub schema_version: u32,
    pub scope: Scope,
    pub previous_run: Option<String>,
    pub mode: Mode,
    pub status: OutcomeStatus,
    pub cancelled: bool,
    pub expected_pages: Option<usize>,
    pub actual_pages: Option<usize>,
    pub missing: Vec<String>,
    pub duplicate: Vec<String>,
    pub pages: Vec<PageDifference>,
    pub pdf: Option<Artifact>,
    pub previews: Vec<Artifact>,
    pub assertions: Vec<Assertion>,
    pub timeline: Vec<String>,
    pub diagnostic: Option<String>,
    pub browser: Option<String>,
    pub cleanup: bool,
}

pub fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn repo() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

pub(crate) fn read_limited(path: &Path, max: u64) -> Result<Vec<u8>, String> {
    let meta = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !meta.file_type().is_file() || meta.len() == 0 || meta.len() > max {
        return Err("artifact must be a bounded, nonempty regular file".into());
    }
    let mut data = Vec::new();
    fs::File::open(path)
        .map_err(|e| e.to_string())?
        .take(max + 1)
        .read_to_end(&mut data)
        .map_err(|e| e.to_string())?;
    if data.len() as u64 != meta.len() {
        return Err("artifact changed while being read".into());
    }
    Ok(data)
}

fn target_assets() -> Result<Vec<Vec<u8>>, String> {
    if !repo().join("Cargo.toml").is_file() {
        return Ok(EMBEDDED_ASSETS.iter().map(|asset| asset.to_vec()).collect());
    }
    ASSETS
        .iter()
        .map(|name| read_limited(&repo().join("fixtures/invoice").join(name), 128 * 1024))
        .collect()
}

fn build_id(assets: &[Vec<u8>]) -> String {
    let mut hash = Sha256::new();
    for (name, content) in ASSETS.iter().zip(assets) {
        hash.update(name);
        hash.update((content.len() as u64).to_le_bytes());
        hash.update(content);
    }
    format!("{:x}", hash.finalize())
}

pub fn current_build() -> Result<String, String> {
    Ok(build_id(&target_assets()?))
}

pub fn home() -> Result<PathBuf, String> {
    let dir = runtime::resolve_qa_data_subdir("invoice")?;
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    if fs::canonicalize(&dir).map_err(|e| e.to_string())? != dir {
        return Err("invoice evidence directory is redirected".into());
    }
    Ok(dir)
}

fn workspace_home(workspace: &str) -> Result<PathBuf, String> {
    qa_catalog::validate_workspace(workspace)?;
    if workspace == WORKSPACE {
        return home();
    }
    let dir = qa_catalog::root()?.join(workspace);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    if fs::canonicalize(&dir).map_err(|e| e.to_string())? != dir {
        return Err("workspace evidence is redirected".into());
    }
    Ok(dir)
}

fn run_dir(id: &str) -> Result<PathBuf, String> {
    runtime::validate_run_id(id)?;
    for workspace in [WORKSPACE, qa_catalog::ALTERNATE_WORKSPACE] {
        let dir = workspace_home(workspace)?.join(id);
        if dir.is_dir() {
            return scoped_dir(workspace, id);
        }
    }
    Err("invoice run not found".into())
}

fn scoped_dir(workspace: &str, id: &str) -> Result<PathBuf, String> {
    runtime::validate_run_id(id)?;
    if !id.starts_with("chrome-") {
        return Err("invalid invoice run ID".into());
    }
    let dir = workspace_home(workspace)?.join(id);
    if fs::canonicalize(&dir).map_err(|e| e.to_string())? != dir {
        return Err("invoice run directory is redirected".into());
    }
    Ok(dir)
}

pub fn load(id: &str) -> Result<Run, String> {
    load_from(&run_dir(id)?, id)
}

pub fn load_for(workspace: &str, id: &str) -> Result<Run, String> {
    let run = load_from(&scoped_dir(workspace, id)?, id)?;
    if run.scope.workspace != workspace {
        return Err("Run evidence belongs to a different workspace".into());
    }
    Ok(run)
}

fn load_from(dir: &Path, id: &str) -> Result<Run, String> {
    let mut report: Run =
        serde_json::from_slice(&read_limited(&dir.join("run.json"), 2 * 1024 * 1024)?)
            .map_err(|e| e.to_string())?;
    if report.scope.run_id != id
        || qa_catalog::validate_workspace(&report.scope.workspace).is_err()
        || report.scope.target != TARGET
    {
        return Err("stored invoice run does not match this workspace".into());
    }
    if report
        .timeline
        .last()
        .is_some_and(|step| step == "Confirmation accepted")
    {
        report.diagnostic = Some(
            "Execution was interrupted before evidence was finalized. A fresh run is required."
                .into(),
        );
    }
    if report.status == OutcomeStatus::Passed
        && !report.pdf.as_ref().is_some_and(|artifact| {
            artifact.file == "delivered.pdf"
                && read_limited(&dir.join("delivered.pdf"), MAX_PDF).is_ok_and(|bytes| {
                    bytes.len() == artifact.bytes && sha256(&bytes) == artifact.sha256
                })
        })
    {
        report.status = OutcomeStatus::Inconclusive;
        report.diagnostic = Some(
            "The retained PDF is missing or its digest differs from the captured file.".into(),
        );
    }
    Ok(report)
}

pub fn history(limit: usize) -> Result<Vec<Run>, String> {
    history_for(WORKSPACE, limit)
}

pub fn history_for(workspace: &str, limit: usize) -> Result<Vec<Run>, String> {
    let mut entries = fs::read_dir(workspace_home(workspace)?)
        .map_err(|e| e.to_string())?
        .take(10_000)
        .filter_map(Result::ok)
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| name.starts_with("chrome-"))
        .collect::<Vec<_>>();
    entries.sort_unstable_by(|a, b| b.cmp(a));
    Ok(entries
        .iter()
        .filter_map(|id| load_for(workspace, id).ok())
        .take(limit.min(100))
        .collect())
}

pub fn artifact(id: &str, page: Option<usize>) -> Result<Vec<u8>, String> {
    let report = load(id)?;
    artifact_for(&report.scope.workspace, id, page)
}

pub fn artifact_for(workspace: &str, id: &str, page: Option<usize>) -> Result<Vec<u8>, String> {
    let report = load_for(workspace, id)?;
    let entry = match page {
        None => report.pdf.as_ref(),
        Some(n) => n.checked_sub(1).and_then(|i| report.previews.get(i)),
    }
    .ok_or("this run has no such artifact")?;
    let name = page
        .map(|n| format!("page-{n}.png"))
        .unwrap_or_else(|| "delivered.pdf".into());
    if entry.file != name {
        return Err("stored artifact name is invalid".into());
    }
    let data = read_limited(&scoped_dir(workspace, id)?.join(name), MAX_PDF)?;
    if sha256(&data) != entry.sha256 {
        return Err("stored artifact digest mismatch".into());
    }
    Ok(data)
}

pub fn run(
    mode: Mode,
    approved_build: &str,
    previous: Option<String>,
    cancel: &AtomicBool,
) -> Result<Run, String> {
    let profile = qa_catalog::profile(mode.workspace())?;
    let rule = execution_rule(mode)?;
    let assets = target_assets()?;
    let build = build_id(&assets);
    if build != approved_build {
        return Err("Target build changed. Request a new confirmation.".into());
    }
    if let Some(id) = previous.as_deref() {
        load_for(&profile.workspace, id)?;
    }
    let id = browser::next_browser_run_id();
    let dir = workspace_home(&profile.workspace)?.join(&id);
    fs::create_dir(&dir).map_err(|e| e.to_string())?;
    let mut report = Run {
        schema_version: 1,
        scope: Scope {
            workspace: profile.workspace.clone(),
            target: TARGET.into(),
            subject: SUBJECT.into(),
            rule,
            case_id: mode.case().into(),
            case_revision: 1,
            profile_revision: profile.revision,
            build,
            run_id: id.clone(),
            transaction: id,
        },
        previous_run: previous,
        mode,
        status: OutcomeStatus::NotRun,
        cancelled: false,
        expected_pages: verify::expected_pages(mode),
        actual_pages: None,
        missing: Vec::new(),
        duplicate: Vec::new(),
        pages: Vec::new(),
        pdf: None,
        previews: Vec::new(),
        assertions: Vec::new(),
        timeline: vec!["Confirmation accepted".into()],
        diagnostic: None,
        browser: None,
        cleanup: false,
    };
    persist(&dir, &report)?;
    qa_catalog::audit(
        &profile.workspace,
        "invoice_started",
        serde_json::to_value(&report.scope).map_err(|e| e.to_string())?,
    )?;
    if let Err((status, detail)) = capture::run(&dir, assets, cancel, &mut report) {
        report.status = status;
        report.diagnostic = Some(detail);
    }
    if cancel.load(std::sync::atomic::Ordering::Acquire) {
        report.cancelled = true;
        report.status = OutcomeStatus::NotRun;
    }
    report.timeline.push("Run record finalized".into());
    persist(&dir, &report)?;
    qa_catalog::audit(
        &profile.workspace,
        "invoice_finalized",
        serde_json::json!({
            "run_id":report.scope.run_id, "status":report.status, "cancelled":report.cancelled,
            "artifact_sha256":report.pdf.as_ref().map(|artifact| &artifact.sha256),
        }),
    )?;
    Ok(report)
}

pub fn execution_rule(mode: Mode) -> Result<String, String> {
    let id = mode.rule_id();
    if id == "INV-02" {
        return Ok("INV-02@1".into());
    }
    let workspace = mode.workspace();
    let rule = qa_catalog::active_rule(workspace, id)?;
    if !rule.cases.iter().any(|case| case == mode.case()) {
        return Err("No executable case is bound to the current invoice rule revision.".into());
    }
    Ok(format!("{id}@{}", rule.revision))
}

pub fn is_current(run: &Run, build: &str) -> bool {
    run.scope.build == build
        && qa_catalog::profile(&run.scope.workspace)
            .is_ok_and(|profile| profile.revision == run.scope.profile_revision)
        && execution_rule(run.mode).is_ok_and(|rule| rule == run.scope.rule)
}

fn persist(dir: &Path, report: &Run) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(report).map_err(|e| e.to_string())?;
    crate::write_atomic(&dir.join("run.json"), &bytes)
}

impl Run {
    fn check(
        &mut self,
        name: &str,
        expected: serde_json::Value,
        actual: serde_json::Value,
        passed: bool,
    ) {
        self.assertions.push(Assertion {
            name: name.into(),
            expected,
            actual,
            status: if passed {
                OutcomeStatus::Passed
            } else {
                OutcomeStatus::Failed
            },
            scope: self.scope.clone(),
            artifact_sha256: self.pdf.as_ref().map(|a| a.sha256.clone()),
            expectation_sha256: sha256(MANIFEST.as_bytes()),
        });
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn interrupted_record_does_not_adopt_an_unindexed_artifact() -> Result<(), String> {
        let id = browser::next_browser_run_id();
        let root = runtime::resolve_qa_data_subdir("invoice-test")?;
        let dir = root.join(&id);
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let pending = Run {
            schema_version: 1,
            scope: Scope {
                workspace: WORKSPACE.into(),
                target: TARGET.into(),
                subject: SUBJECT.into(),
                rule: RULE.into(),
                case_id: "P01".into(),
                case_revision: 1,
                profile_revision: 1,
                build: "interrupted-build".into(),
                run_id: id.clone(),
                transaction: id.clone(),
            },
            previous_run: None,
            mode: Mode::Good,
            status: OutcomeStatus::NotRun,
            cancelled: false,
            expected_pages: Some(4),
            actual_pages: None,
            missing: Vec::new(),
            duplicate: Vec::new(),
            pages: Vec::new(),
            pdf: None,
            previews: Vec::new(),
            assertions: Vec::new(),
            timeline: vec!["Confirmation accepted".into()],
            diagnostic: None,
            browser: None,
            cleanup: false,
        };
        persist(&dir, &pending)?;
        fs::write(dir.join("delivered.pdf"), b"orphaned file before indexing")
            .map_err(|e| e.to_string())?;
        let first = load_from(&dir, &id)?;
        let second = load_from(&dir, &id)?;
        assert_eq!(first.status, OutcomeStatus::NotRun);
        assert_eq!(first.diagnostic, second.diagnostic);
        assert!(
            first
                .diagnostic
                .as_deref()
                .is_some_and(|message| message.contains("interrupted"))
        );
        assert!(first.pdf.is_none() && first.assertions.is_empty());
        fs::remove_file(dir.join("delivered.pdf")).map_err(|e| e.to_string())?;
        fs::remove_file(dir.join("run.json")).map_err(|e| e.to_string())?;
        fs::remove_dir(dir).map_err(|e| e.to_string())?;
        Ok(())
    }

    #[test]
    #[ignore = "opens approved real Chrome Print and Windows Save As dialogs"]
    fn real_invoice_print_matrix_checks_delivered_bytes() -> Result<(), String> {
        let build = current_build()?;
        let cancel = AtomicBool::new(false);
        let cases = [
            (Mode::Good, OutcomeStatus::Passed, Some(4), 0),
            (Mode::FirstPage, OutcomeStatus::Failed, Some(1), 36),
            (Mode::Duplicate, OutcomeStatus::Failed, Some(4), 12),
            (Mode::Clipped, OutcomeStatus::Failed, Some(4), 0),
            (Mode::WrongTotal, OutcomeStatus::Failed, Some(4), 0),
            (Mode::Alternative, OutcomeStatus::Passed, Some(6), 0),
            (Mode::Range, OutcomeStatus::Passed, Some(1), 0),
            (Mode::Boundary11, OutcomeStatus::Passed, Some(1), 0),
            (Mode::Boundary12, OutcomeStatus::Passed, Some(1), 0),
            (Mode::Boundary13, OutcomeStatus::Passed, Some(2), 0),
            (Mode::Cancel, OutcomeStatus::NotRun, None, 0),
            (Mode::Corrupt, OutcomeStatus::Error, None, 0),
        ];
        let mut results = Vec::new();
        for _ in 0..2 {
            for (mode, expected, pages, missing) in cases {
                let run = run(mode, &build, None, &cancel)?;
                eprintln!(
                    "{mode:?} — {} {:?} {:?}",
                    run.scope.run_id, run.status, run.diagnostic
                );
                results.push((run, expected, pages, missing));
            }
        }
        let broken = results
            .iter()
            .find(|(r, ..)| r.mode == Mode::FirstPage)
            .ok_or("missing fault run")?;
        let repaired = run(
            Mode::Good,
            &build,
            Some(broken.0.scope.run_id.clone()),
            &cancel,
        )?;
        eprintln!(
            "Post-fix rerun — {} {:?}",
            repaired.scope.run_id, repaired.status
        );
        for (run, expected, pages, missing) in &results {
            let id = &run.scope.run_id;
            assert_eq!(
                (run.status, run.actual_pages, run.missing.len()),
                (*expected, *pages, *missing),
                "{id}: {:?}",
                run.diagnostic
            );
            assert!(run.cleanup, "{id}");
            if run.mode == Mode::Clipped {
                assert!(
                    run.pages
                        .last()
                        .unwrap()
                        .actual_total
                        .contains(&"TOTAL USD 4800".to_string()),
                    "{id}"
                );
                assert!(
                    run.pages
                        .last()
                        .unwrap()
                        .unreadable
                        .contains(&"TOTAL USD 4800".to_string()),
                    "{id}"
                );
            }
            if run.mode == Mode::Cancel {
                assert!(run.cancelled && run.pdf.is_none(), "{id}");
                assert!(
                    fs::read_dir(run_dir(id)?.join("capture"))
                        .map_err(|e| e.to_string())?
                        .filter_map(Result::ok)
                        .all(|entry| entry.path().extension().is_none_or(|ext| ext != "pdf"))
                );
            }
        }
        assert_eq!(repaired.status, OutcomeStatus::Passed);
        let old = &results[0].0;
        let mut swapped = repaired.clone();
        swapped.pdf = old.pdf.clone();
        swapped.assertions.clear();
        swapped.pages.clear();
        let pdf = serde_json::from_slice(&read_limited(
            &run_dir(&old.scope.run_id)?.join("parsed.json"),
            1024 * 1024,
        )?)
        .map_err(|e| e.to_string())?;
        verify::verify(&mut swapped, pdf);
        assert_eq!(swapped.status, OutcomeStatus::Failed);
        assert!(
            swapped
                .assertions
                .iter()
                .any(|a| a.name == "printed_identity" && a.status == OutcomeStatus::Failed)
        );
        Ok(())
    }
}
