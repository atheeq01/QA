use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine as _;

use super::*;
use crate::rules::{BusinessRule, Verdict};

const TICKET_KEY: &str = "SYN-123";
const DEFECT_CASE: &str = "at threshold";

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(prefix: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "qa-forge-{prefix}-{}-{nanos}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

struct TestFixture {
    dir: TempDir,
    rule: BusinessRule,
    rule_hash: String,
    review: OrderRuleReview,
    baseline: Build,
    base_oid: GitOid,
    cand_oid: GitOid,
    fixture_hash: String,
    png_b64: String,
}

impl TestFixture {
    fn new(prefix: &str) -> Self {
        let dir = TempDir::new(prefix);
        let mut rule = crate::business_oracle::order_rule(1, false);
        rule.rule_id = "ORD-JIRA".into();
        let rule_hash = rule.hash().unwrap();

        run_git(dir.path(), &["init"]);
        run_git(dir.path(), &["config", "user.name", "QA Forge Test"]);
        run_git(
            dir.path(),
            &["config", "user.email", "qa-forge@example.test"],
        );

        let base_json = manifest_json(&rule.story_id, &rule_hash, &[9999, 10000, 9005, 10000]);
        let cand_json = manifest_json(&rule.story_id, &rule_hash, &[9999, 9000, 9005, 10000]);
        let base_oid = commit_manifest(dir.path(), &base_json, "baseline defect");
        let cand_oid = commit_manifest(dir.path(), &cand_json, "candidate fix");

        let baseline = Build::load(dir.path(), base_oid.clone(), TICKET_KEY, &rule, &rule_hash)
            .expect("load baseline");
        let fixture_hash = super::fixture::fixture_hash(&rule, baseline.defect_case()).unwrap();
        let review = OrderRuleReview {
            rule: rule.clone(),
            rule_hash: rule_hash.clone(),
            statement: "Apply 10% discount on eligible orders >= 10000 minor units, rounded down."
                .to_string(),
            previous_statement: None,
            approved: true,
            blocked_reason: None,
        };

        Self {
            dir,
            rule,
            rule_hash,
            review,
            baseline,
            base_oid,
            cand_oid,
            fixture_hash,
            png_b64: valid_1x1_png_base64(),
        }
    }

    fn load_candidate(&self) -> Result<Build, String> {
        Build::load(
            self.dir.path(),
            self.cand_oid.clone(),
            TICKET_KEY,
            &self.rule,
            &self.rule_hash,
        )
    }

    fn raw_evidence(
        &self,
        identity: BuildIdentity,
        fixture_hash: &str,
        ui_values: BTreeMap<String, i64>,
        api_values: BTreeMap<String, i64>,
        sqlite_values: BTreeMap<String, i64>,
    ) -> super::fixture::RawEvidence {
        super::fixture::RawEvidence {
            identity: identity.clone(),
            fixture_hash: fixture_hash.to_string(),
            ui: super::fixture::Observations {
                identity: identity.clone(),
                values: ui_values,
            },
            api: super::fixture::Observations {
                identity: identity.clone(),
                values: api_values,
            },
            sqlite: super::fixture::Observations {
                identity,
                values: sqlite_values,
            },
            screenshot_png: self.png_b64.clone(),
            cleanup_confirmed: true,
        }
    }
}

fn valid_1x1_png_base64() -> String {
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, 1, 1);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("png header");
        writer
            .write_image_data(&[255, 255, 255, 255])
            .expect("png data");
    }
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn case_names() -> [&'static str; 4] {
    [
        "below threshold",
        "at threshold",
        "round down",
        "ineligible department",
    ]
}

fn values_map(totals: [i64; 4]) -> BTreeMap<String, i64> {
    case_names()
        .into_iter()
        .zip(totals)
        .map(|(name, total)| (name.to_string(), total))
        .collect()
}

fn manifest_json(story_id: &str, rule_hash: &str, totals: &[i64; 4]) -> String {
    let cases: Vec<String> = case_names()
        .into_iter()
        .zip(totals.iter())
        .map(|(name, total)| {
            format!(
                "{{\"name\":\"{name}\",\"ui_minor\":{total},\"api_minor\":{total},\"sqlite_minor\":{total}}}"
            )
        })
        .collect();
    format!(
        "{{\"version\":1,\"target\":\"synthetic-order-readback\",\"ticket_key\":\"{TICKET_KEY}\",\"story_id\":\"{story_id}\",\"rule_hash\":\"{rule_hash}\",\"defect_case\":\"{DEFECT_CASE}\",\"cases\":[{}]}}",
        cases.join(",")
    )
}

fn run_git(repo: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .expect("spawn git");
    assert!(
        output.status.success(),
        "git {:?} failed: stdout={}, stderr={}",
        args,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn write_manifest(repo: &Path, json: &str) {
    let path = repo.join(super::fixture::BUILD_PATH);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create manifest parent");
    }
    fs::write(path, json).expect("write manifest");
}

fn commit_manifest(repo: &Path, json: &str, message: &str) -> GitOid {
    write_manifest(repo, json);
    run_git(repo, &["add", super::fixture::BUILD_PATH]);
    run_git(repo, &["commit", "-m", message]);
    let oid_hex = run_git(repo, &["rev-parse", "HEAD"]);
    GitOid::parse(&oid_hex).expect("parse GitOid")
}

#[test]
fn fake_runtime_good_pair_is_verified_without_checkpoint() {
    let fx = TestFixture::new("good-pair");
    let candidate_loaded = Cell::new(false);
    let capture_calls = Cell::new(0usize);

    let (verification, checkpoint) = super::replay(
        &fx.review,
        &fx.fixture_hash,
        &fx.baseline,
        || {
            candidate_loaded.set(true);
            fx.load_candidate()
        },
        fx.dir.path(),
        "run-good-pair",
        |build, run_id, _folder, fixture_hash| {
            let idx = capture_calls.get();
            capture_calls.set(idx + 1);
            let values = if idx == 0 {
                values_map([9999, 10000, 9005, 10000])
            } else {
                values_map([9999, 9000, 9005, 10000])
            };
            Ok(fx.raw_evidence(
                build.identity(run_id),
                fixture_hash,
                values.clone(),
                values.clone(),
                values,
            ))
        },
        || Ok(()),
    );

    assert!(candidate_loaded.get());
    assert_eq!(capture_calls.get(), 2);
    assert_eq!(verification.verdict, Verdict::Verified);
    assert_eq!(checkpoint, None);
}

#[test]
fn fake_runtime_candidate_never_loaded_or_captured_on_no_repro() {
    let fx = TestFixture::new("no-repro");
    let candidate_loaded = Cell::new(false);
    let capture_calls = Cell::new(0usize);

    let (_verification, checkpoint) = super::replay(
        &fx.review,
        &fx.fixture_hash,
        &fx.baseline,
        || {
            candidate_loaded.set(true);
            fx.load_candidate()
        },
        fx.dir.path(),
        "run-no-repro",
        |build, run_id, _folder, fixture_hash| {
            capture_calls.set(capture_calls.get() + 1);
            let values = values_map([9999, 9000, 9005, 10000]);
            Ok(fx.raw_evidence(
                build.identity(run_id),
                fixture_hash,
                values.clone(),
                values.clone(),
                values,
            ))
        },
        || Ok(()),
    );

    assert!(!candidate_loaded.get());
    assert_eq!(capture_calls.get(), 1);
    assert_eq!(checkpoint, Some(CheckpointKind::BaselineReproduction));
}

#[test]
fn fake_runtime_candidate_never_loaded_or_captured_on_identity_mismatch() {
    let fx = TestFixture::new("identity-mismatch");
    let candidate_loaded = Cell::new(false);
    let capture_calls = Cell::new(0usize);

    let (_verification, checkpoint) = super::replay(
        &fx.review,
        &fx.fixture_hash,
        &fx.baseline,
        || {
            candidate_loaded.set(true);
            fx.load_candidate()
        },
        fx.dir.path(),
        "run-identity-mismatch",
        |build, _run_id, _folder, fixture_hash| {
            capture_calls.set(capture_calls.get() + 1);
            let values = values_map([9999, 10000, 9005, 10000]);
            Ok(fx.raw_evidence(
                build.identity("mismatched-run-id"),
                fixture_hash,
                values.clone(),
                values.clone(),
                values,
            ))
        },
        || Ok(()),
    );

    assert!(!candidate_loaded.get());
    assert_eq!(capture_calls.get(), 1);
    assert_eq!(checkpoint, Some(CheckpointKind::BuildIdentity));
}

#[test]
fn fake_runtime_candidate_never_loaded_or_captured_on_missing_layer() {
    let fx = TestFixture::new("missing-layer");
    let candidate_loaded = Cell::new(false);
    let capture_calls = Cell::new(0usize);

    let (_verification, checkpoint) = super::replay(
        &fx.review,
        &fx.fixture_hash,
        &fx.baseline,
        || {
            candidate_loaded.set(true);
            fx.load_candidate()
        },
        fx.dir.path(),
        "run-missing-layer",
        |build, run_id, _folder, fixture_hash| {
            capture_calls.set(capture_calls.get() + 1);
            let values = values_map([9999, 10000, 9005, 10000]);
            Ok(fx.raw_evidence(
                build.identity(run_id),
                fixture_hash,
                values.clone(),
                values,
                BTreeMap::new(),
            ))
        },
        || Ok(()),
    );

    assert!(!candidate_loaded.get());
    assert_eq!(capture_calls.get(), 1);
    assert_eq!(checkpoint, Some(CheckpointKind::BuildIdentity));
}

#[test]
fn fake_runtime_candidate_regression_returns_failed_without_checkpoint() {
    let fx = TestFixture::new("bad-regression");
    let capture_calls = Cell::new(0usize);

    let (verification, checkpoint) = super::replay(
        &fx.review,
        &fx.fixture_hash,
        &fx.baseline,
        || fx.load_candidate(),
        fx.dir.path(),
        "run-bad-regression",
        |build, run_id, _folder, fixture_hash| {
            let idx = capture_calls.get();
            capture_calls.set(idx + 1);
            let values = if idx == 0 {
                values_map([9999, 10000, 9005, 10000])
            } else {
                values_map([9000, 9000, 9005, 10000])
            };
            Ok(fx.raw_evidence(
                build.identity(run_id),
                fixture_hash,
                values.clone(),
                values.clone(),
                values,
            ))
        },
        || Ok(()),
    );

    assert_eq!(capture_calls.get(), 2);
    assert_eq!(verification.verdict, Verdict::Failed);
    assert_eq!(checkpoint, None);
}

#[test]
fn fake_runtime_approval_lost_fails_closed_with_checkpoint() {
    let fx = TestFixture::new("approval-lost");

    let (_verification, checkpoint) = super::replay(
        &fx.review,
        &fx.fixture_hash,
        &fx.baseline,
        || fx.load_candidate(),
        fx.dir.path(),
        "run-approval-lost",
        |build, run_id, _folder, fixture_hash| {
            let values = values_map([9999, 10000, 9005, 10000]);
            Ok(fx.raw_evidence(
                build.identity(run_id),
                fixture_hash,
                values.clone(),
                values.clone(),
                values,
            ))
        },
        || Err("rule approval revoked".to_string()),
    );

    assert_eq!(checkpoint, Some(CheckpointKind::BaApproval));
}

#[test]
fn real_git_pinned_and_dirty_worktree_fixture_ignored() {
    let fx = TestFixture::new("git-pinned-dirty");
    write_manifest(fx.dir.path(), "{not-valid-json");

    let pinned_baseline = Build::load(
        fx.dir.path(),
        fx.base_oid.clone(),
        TICKET_KEY,
        &fx.rule,
        &fx.rule_hash,
    )
    .expect("pinned baseline commit should ignore dirty worktree");
    let pinned_candidate = fx
        .load_candidate()
        .expect("pinned candidate commit should ignore dirty worktree");

    assert_eq!(pinned_baseline.defect_case(), DEFECT_CASE);
    assert_eq!(pinned_candidate.defect_case(), DEFECT_CASE);
    assert_eq!(
        pinned_baseline.identity("run-pinned"),
        fx.baseline.identity("run-pinned")
    );
    assert_ne!(
        pinned_baseline.identity("run-pinned"),
        pinned_candidate.identity("run-pinned")
    );
}

#[test]
#[ignore]
fn jira_live_pinned_baseline_and_candidate() {
    let fx = TestFixture::new("live-pinned-pair");
    let captured = RefCell::new(Vec::<super::fixture::RawEvidence>::new());

    let (verification, checkpoint) = super::replay(
        &fx.review,
        &fx.fixture_hash,
        &fx.baseline,
        || fx.load_candidate(),
        fx.dir.path(),
        "run-live-jira",
        |build, run_id, folder, fixture_hash| {
            let evidence = super::fixture::capture(build, run_id, folder, fixture_hash)?;
            captured.borrow_mut().push(evidence.clone());
            Ok(evidence)
        },
        || Ok(()),
    );

    assert_eq!(verification.verdict, Verdict::Verified, "{verification:?}");
    assert_eq!(checkpoint, None);

    let evidences = captured.borrow();
    assert_eq!(evidences.len(), 2);

    let base_ev = &evidences[0];
    assert_eq!(base_ev.fixture_hash, fx.fixture_hash);
    assert!(base_ev.cleanup_confirmed);
    assert!(!base_ev.screenshot_png.is_empty());
    assert_eq!(base_ev.ui.identity, base_ev.identity);
    assert_eq!(base_ev.api.identity, base_ev.identity);
    assert_eq!(base_ev.sqlite.identity, base_ev.identity);
    assert_eq!(base_ev.ui.values.get("at threshold"), Some(&10000));
    assert_eq!(base_ev.api.values.get("at threshold"), Some(&10000));
    assert_eq!(base_ev.sqlite.values.get("at threshold"), Some(&10000));

    let cand_ev = &evidences[1];
    assert_eq!(cand_ev.fixture_hash, fx.fixture_hash);
    assert!(cand_ev.cleanup_confirmed);
    assert!(!cand_ev.screenshot_png.is_empty());
    assert_eq!(cand_ev.ui.identity, cand_ev.identity);
    assert_eq!(cand_ev.api.identity, cand_ev.identity);
    assert_eq!(cand_ev.sqlite.identity, cand_ev.identity);

    for (case_name, expected_total) in case_names().into_iter().zip([9999, 9000, 9005, 10000]) {
        assert_eq!(cand_ev.ui.values.get(case_name), Some(&expected_total));
        assert_eq!(cand_ev.api.values.get(case_name), Some(&expected_total));
        assert_eq!(cand_ev.sqlite.values.get(case_name), Some(&expected_total));
    }
}
