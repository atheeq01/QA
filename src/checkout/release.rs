use super::{Assets, native_review, oracle, run_dir, validation};
use crate::{
    gitops::{
        controlled_release::{self, Deployment},
        func_diff::{self, BlobReadOutcome},
        release_gate::{Check, CheckDisposition, ReleaseBindings, ReleaseManifest},
        types::GitOid,
    },
    invoice::sha256,
    runtime::epoch_ms_now,
    source_graph::knowledge,
    test_plan::{self, Bindings, Draft, execution::ReviewedPlan},
};
use serde::Serialize;
use std::{collections::BTreeMap, path::Path};

const FRONTEND: &str = "Checkout.tsx";
const ASSET: &str = "checkout.js";
const RULES: &[u8] = include_bytes!("../../fixtures/checkout/REQUIREMENTS.md");
const SOURCE: &[u8] = include_bytes!("../../fixtures/checkout/Checkout.tsx");
const CONTEXT: &str = "Controlled checkout · isolated loopback";

#[derive(Debug, Serialize)]
pub struct ControlledReleaseReport {
    pub verified: bool,
    deployment: Deployment,
    evidence_directory: String,
}

pub fn controlled_release() -> Result<ControlledReleaseReport, String> {
    run_release(native_review::confirm)
}

fn run_release(
    mut confirm: impl FnMut(&str, &str) -> Result<String, String>,
) -> Result<ControlledReleaseReport, String> {
    let folder = run_dir()?;
    let repo = folder.join("desired-state");
    let assets = Assets::load()?;
    let oid = fixture_git(&repo, &assets)?;
    let rule_hash = sha256(RULES);
    save(&folder.join("requirements.md"), RULES)?;
    let ba_actor = confirm(
        "QA Forge · Review checkout business rules",
        &format!(
            "{CONTEXT}\n\nReview the checkout pricing requirements at:\n{}\n\nApprove rule SHA-256 {rule_hash}?",
            folder.join("requirements.md").display()
        ),
    )?;
    validate_actor(&ba_actor)?;
    let rule_observed_at = epoch_ms_now();

    let draft = checkout_draft(&repo, &oid, &rule_hash)?;
    let draft_path = folder.join("test-plan.json");
    save(&draft_path, &encode(&draft)?)?;
    let current = checkout_draft(&repo, &oid, &rule_hash)?;
    let plan = ReviewedPlan::approve(&draft, &current, |_| {
        confirm(
            "QA Forge · Review checkout test plan",
            &format!(
                "{CONTEXT}\n\nReview the test steps and graph citations at:\n{}\n\nApprove plan SHA-256 {}?",
                draft_path.display(),
                draft.sha256
            ),
        )
    })?;
    let plan_observed_at = epoch_ms_now();

    let scope = ReleaseBindings {
        source_revision: oid.as_str().into(),
        artifact_sha256: assets.digest.clone(),
        ba_version: draft.case.bindings.ba_version.clone(),
        rule_hash,
        plan_sha256: draft.sha256.clone(),
        fixture_sha256: draft.case.bindings.fixture_hash.clone(),
        environment: draft.case.bindings.environment.clone(),
        graph_revision: draft.case.bindings.graph_revision.clone(),
    };
    let ci = oracle::evaluate();
    let ci_observed_at = epoch_ms_now();
    if ci.baseline_wrong_outputs != 0
        || ci.effective_denominator < 20
        || ci.killed_mutants * 5 < ci.effective_denominator * 4
    {
        return Err("The checkout mutation and oracle checks did not qualify for release.".into());
    }
    let stage_assets = pinned_assets(&repo, &oid)?;
    if stage_assets.digest != scope.artifact_sha256 {
        return Err("The pinned checkout package does not match the candidate artifact.".into());
    }
    let stage_dir = folder.join("staging");
    std::fs::create_dir(&stage_dir).map_err(|error| error.to_string())?;
    let stage_db = stage_dir.join("checkout.sqlite");
    let staging = stage_assets.launch(&stage_db, None)?;
    let (stage_result, audit) = validation::verify_plan(
        staging.port(),
        &stage_db,
        &stage_dir,
        &scope.artifact_sha256,
        &plan,
        &current,
    )?;
    let staged_at = epoch_ms_now();

    let evidence = BTreeMap::from([
        (
            "business-rule",
            encode(&serde_json::json!({
                "actor": ba_actor, "rule_hash": scope.rule_hash, "ba_version": scope.ba_version,
            }))?,
        ),
        ("test-plan", encode(&audit)?),
        ("ci", encode(&ci)?),
        ("staging", encode(&stage_result)?),
    ]);
    let bindings_digest = scope.canonical_digest();
    let observed_at = BTreeMap::from([
        ("business-rule", rule_observed_at),
        ("test-plan", plan_observed_at),
        ("ci", ci_observed_at),
        ("staging", staged_at),
    ]);
    let manifest = ReleaseManifest {
        schema_version: "1.0".into(),
        bindings: scope.clone(),
        checks: evidence
            .iter()
            .map(|(id, bytes)| Check {
                id: (*id).into(),
                disposition: CheckDisposition::Passed,
                evidence_sha256: sha256(bytes),
                manifest_bindings_sha256: bindings_digest.clone(),
                observed_at_ms: observed_at[id],
            })
            .collect(),
    };
    let manifest_path = folder.join("manifest.json");
    save(&manifest_path, &encode(&manifest)?)?;
    for (name, bytes) in &evidence {
        save(&folder.join(format!("{name}.json")), bytes)?;
    }

    let desired = controlled_release::promote(
        &repo,
        &manifest,
        &scope,
        &evidence,
        || validation::observed_artifact(staging.port()),
        |digest| {
            let actor = confirm(
                "QA Forge · Authorize local checkout promotion",
                &format!(
                    "{CONTEXT}\n\nManifest {}\nArtifact {}\nEvidence {}\n\nApply the verified checkout bundle to this disposable target?",
                    digest,
                    scope.artifact_sha256,
                    manifest_path.display()
                ),
            )?;
            validate_actor(&actor)?;
            save(
                &folder.join("approval.json"),
                &encode(&serde_json::json!({
                    "manifest_sha256": digest, "actor": actor, "approved_at_ms": epoch_ms_now(),
                }))?,
            )?;
            Ok(actor)
        },
    )?;
    staging.stop();
    let deployment = controlled_release::verify_observed(&repo, desired, |commit| {
        let reconciled = pinned_assets(&repo, &GitOid::parse(commit)?)?;
        let endpoint = reconciled.launch(&folder.join("deployment.sqlite"), None)?;
        let observed = validation::observed_artifact(endpoint.port());
        endpoint.stop();
        observed
    });
    let report = ControlledReleaseReport {
        verified: deployment.verified,
        deployment,
        evidence_directory: folder.to_string_lossy().into_owned(),
    };
    save(&folder.join("deployment.json"), &encode(&report)?)?;
    Ok(report)
}

fn checkout_draft(repo: &Path, oid: &GitOid, rule_hash: &str) -> Result<Draft, String> {
    let graph = knowledge::snapshot(repo, oid)?;
    let fixture = encode(&(
        "checkout-v1",
        validation::CART,
        "checkout-guest",
        "training-only",
    ))?;
    let bindings = Bindings {
        source_revision: oid.as_str().into(),
        graph_revision: graph.revision.clone(),
        story_id: "checkout/quote".into(),
        rule_id: "CHECKOUT-PRICE".into(),
        ba_version: "checkout-ba-1".into(),
        approved_rule_hash: rule_hash.into(),
        fixture_hash: sha256(&fixture),
        environment: "controlled-checkout".into(),
    };
    let draft = test_plan::draft(&graph, FRONTEND, bindings, true)?;
    if draft.blocked {
        return Err(format!(
            "The controlled checkout plan is blocked: {}",
            draft.gaps.join(" ")
        ));
    }
    Ok(draft)
}

fn fixture_git(repo: &Path, assets: &Assets) -> Result<GitOid, String> {
    std::fs::create_dir(repo).map_err(|error| error.to_string())?;
    git(repo, &["init", "--quiet"])?;
    save(&repo.join(FRONTEND), SOURCE)?;
    save(&repo.join(ASSET), &assets.bundle)?;
    save(&repo.join("requirements.md"), RULES)?;
    git(
        repo,
        &[
            "-c",
            "core.autocrlf=false",
            "add",
            "--",
            FRONTEND,
            ASSET,
            "requirements.md",
        ],
    )?;
    git(
        repo,
        &[
            "-c",
            "user.name=QA Forge Fixture",
            "-c",
            "user.email=fixture@example.test",
            "-c",
            "core.hooksPath=NUL",
            "-c",
            "commit.gpgSign=false",
            "commit",
            "--quiet",
            "-m",
            "Pin the controlled checkout package",
        ],
    )?;
    func_diff::resolve_commit_oid_local(repo, "HEAD")
}

fn pinned_assets(repo: &Path, oid: &GitOid) -> Result<Assets, String> {
    match func_diff::read_git_blob_text(repo, oid, ASSET)? {
        BlobReadOutcome::Text(text) => Assets::from_bundle(text.into_bytes()),
        _ => Err("The desired Git revision lacks a supported checkout asset.".into()),
    }
}

pub(crate) struct PackageVerification {
    pub(crate) draft: Draft,
    pub(crate) unit_checks: oracle::EvaluationReport,
    pub(crate) runtime: validation::CheckoutEvidence,
}

pub(crate) fn verification_package(
    repo: &Path,
    oid: &GitOid,
) -> Result<Option<PackageVerification>, String> {
    if !matches_verification_package(repo, oid)? {
        return Ok(None);
    }
    let trusted = Assets::load()?;
    let candidate = pinned_assets(repo, oid)?;
    if candidate.digest != trusted.digest {
        return Err(
            "The candidate checkout bundle does not match the approved synthetic artifact.".into(),
        );
    }
    let draft = checkout_draft(repo, oid, &sha256(RULES))?;
    let unit_checks = oracle::evaluate();
    let runtime = validation::verify_assets(candidate, None)?;
    Ok(Some(PackageVerification {
        draft,
        unit_checks,
        runtime,
    }))
}

fn matches_verification_package(repo: &Path, oid: &GitOid) -> Result<bool, String> {
    let args = ["ls-tree", "-r", "-z", oid.as_str()].map(str::to_owned);
    let tree = func_diff::run_sanitized_git(repo, &args, 1024)?;
    if tree.exit_code != Some(0) {
        return Err("Could not read the candidate Git tree.".into());
    }
    if tree.stdout_exceeded {
        return Ok(false);
    }
    let entries = String::from_utf8(tree.stdout)
        .map_err(|_| "The candidate Git tree contains non-UTF-8 paths.")?;
    let mut paths = Vec::new();
    for entry in entries.split_terminator('\0') {
        let Some((metadata, path)) = entry.split_once('\t') else {
            return Ok(false);
        };
        if !metadata.starts_with("100644 blob ") {
            return Ok(false);
        }
        paths.push(path);
    }
    paths.sort_unstable();
    if paths != [FRONTEND, ASSET, "requirements.md"] {
        return Ok(false);
    }
    for (path, expected) in [(FRONTEND, SOURCE), ("requirements.md", RULES)] {
        if !matches!(func_diff::read_git_blob_text(repo, oid, path)?, BlobReadOutcome::Text(text) if text.as_bytes() == expected)
        {
            return Err("The candidate checkout source or requirements differ from the approved synthetic package.".into());
        }
    }
    Ok(true)
}

#[test]
#[ignore = "requires the built synthetic bundle and Chrome"]
fn commit_review_verifies_the_exact_checkout_fixture() -> Result<(), String> {
    let temp = crate::gitops::clone::DisposableCloneDir::create(None)
        .map_err(|error| error.to_string())?;
    let repo = temp.path().join("checkout");
    let approved = fixture_git(&repo, &Assets::load()?)?;
    git(&repo, &["checkout", "-b", "baseline"])?;
    save(
        &repo.join(ASSET),
        b"/* Synthetic baseline with a broken checkout bundle. */",
    )?;
    git(&repo, &["add", ASSET])?;
    git(
        &repo,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.test",
            "-c",
            "commit.gpgSign=false",
            "-c",
            "core.hooksPath=NUL",
            "commit",
            "-m",
            "Seed a broken checkout bundle",
        ],
    )?;
    let baseline = func_diff::resolve_commit_oid_local(&repo, "baseline")?;
    assert!(verification_package(&repo, &baseline).is_err());
    git(&repo, &["checkout", "-b", "candidate", approved.as_str()])?;
    git(
        &repo,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.test",
            "-c",
            "commit.gpgSign=false",
            "-c",
            "core.hooksPath=NUL",
            "commit",
            "--allow-empty",
            "-m",
            "Review the approved checkout artifact",
        ],
    )?;
    let workspace = crate::workspace::register(&repo)?;
    let report = crate::workspace::commit_review::review(
        crate::workspace::commit_review::CommitReviewRequest {
            workspace_id: workspace.id,
            base: baseline.as_str().into(),
            head: "candidate".into(),
            report_query: None,
            gemini: false,
            run_candidate: true,
            run_checkout_reference: false,
        },
        &Default::default(),
    )?;
    assert_eq!(report.verdict, "verified_synthetic_candidate");
    assert_eq!(report.cases.len(), 3);
    assert!(
        Path::new(&report.directory)
            .join("checkout-plan.json")
            .is_file()
    );
    assert!(
        report
            .markdown
            .contains("Live Chrome checkout and UI/HTTP/SQLite oracle")
    );
    Ok(())
}

pub(super) fn git(repo: &Path, args: &[&str]) -> Result<(), String> {
    let args = args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>();
    let result = func_diff::run_sanitized_git(repo, &args, 4096)?;
    if result.exit_code == Some(0) && !result.stdout_exceeded {
        Ok(())
    } else {
        Err(format!(
            "Controlled Git operation failed: {}",
            String::from_utf8_lossy(&result.stderr).trim()
        ))
    }
}

fn encode(value: &impl Serialize) -> Result<Vec<u8>, String> {
    serde_json::to_vec_pretty(value).map_err(|error| error.to_string())
}

fn validate_actor(actor: &str) -> Result<(), String> {
    if actor.trim().is_empty() || actor.len() > 128 || actor.chars().any(char::is_control) {
        Err("The checkout approver identity is invalid.".into())
    } else {
        Ok(())
    }
}

fn save(path: &Path, bytes: &[u8]) -> Result<(), String> {
    crate::cli::write_atomic_bytes(path, bytes)
}

#[test]
#[ignore = "requires the built React bundle and an interactive Windows browser session"]
fn controlled_release_executes_graph_plan_and_verifies_desired_artifact() {
    let result = run_release(|_, _| Ok("synthetic-test-operator".into())).unwrap();
    assert!(result.verified);
    assert_eq!(
        result.deployment.observed_sha256.as_deref(),
        Some(result.deployment.desired.artifact_sha256.as_str())
    );
    assert_eq!(
        result.deployment.desired.approved_by,
        "synthetic-test-operator"
    );
}

#[test]
fn controlled_desired_ref_requires_exact_evidence_approval_and_observed_artifact() {
    let folder = run_dir().unwrap();
    let repo = folder.join("desired-state");
    let assets = Assets::from_bundle(b"/* controlled gate fixture */".to_vec()).unwrap();
    let oid = fixture_git(&repo, &assets).unwrap();
    let draft = checkout_draft(&repo, &oid, &sha256(RULES)).unwrap();
    let scope = ReleaseBindings {
        source_revision: oid.as_str().into(),
        artifact_sha256: assets.digest.clone(),
        ba_version: draft.case.bindings.ba_version.clone(),
        rule_hash: draft.case.bindings.approved_rule_hash.clone(),
        plan_sha256: draft.sha256,
        fixture_sha256: draft.case.bindings.fixture_hash,
        environment: draft.case.bindings.environment,
        graph_revision: draft.case.bindings.graph_revision,
    };
    let evidence = BTreeMap::from([
        ("business-rule", b"controlled test approval".to_vec()),
        ("test-plan", b"controlled test plan".to_vec()),
        ("ci", b"controlled test CI".to_vec()),
        ("staging", b"controlled test staging".to_vec()),
    ]);
    let manifest = ReleaseManifest {
        schema_version: "1.0".into(),
        bindings: scope.clone(),
        checks: evidence
            .iter()
            .map(|(id, bytes)| Check {
                id: (*id).into(),
                disposition: CheckDisposition::Passed,
                evidence_sha256: sha256(bytes),
                manifest_bindings_sha256: scope.canonical_digest(),
                observed_at_ms: epoch_ms_now(),
            })
            .collect(),
    };
    let stage = assets
        .launch(&folder.join("test-stage.sqlite"), None)
        .unwrap();
    let observe = || validation::observed_artifact(stage.port());
    let confirm = |_: &str| Ok("synthetic-test-operator".into());
    let mut tampered = evidence.clone();
    tampered.insert("ci", b"different evidence".to_vec());
    assert!(
        controlled_release::promote(&repo, &manifest, &scope, &tampered, observe, confirm).is_err()
    );
    assert!(
        controlled_release::promote(
            &repo,
            &manifest,
            &scope,
            &evidence,
            || Ok("wrong".into()),
            confirm
        )
        .is_err()
    );
    assert!(
        controlled_release::promote(&repo, &manifest, &scope, &evidence, observe, |_| Err(
            "denied".into()
        ))
        .is_err()
    );
    assert!(func_diff::resolve_commit_oid_local(&repo, controlled_release::DESIRED_REF).is_err());

    let desired =
        controlled_release::promote(&repo, &manifest, &scope, &evidence, observe, confirm).unwrap();
    assert!(
        controlled_release::promote(&repo, &manifest, &scope, &evidence, observe, confirm).is_err()
    );
    let wrong = Assets::from_bundle(b"/* different deployed artifact */".to_vec()).unwrap();
    let missing = controlled_release::verify_observed(&repo, desired.clone(), |_| {
        Err("No deployment observation".into())
    });
    assert!(missing.observed_sha256.is_none());
    assert!(!missing.verified);
    let wrong_endpoint = wrong
        .launch(&folder.join("test-wrong.sqlite"), None)
        .unwrap();
    let deployment = controlled_release::verify_observed(&repo, desired, |_| {
        validation::observed_artifact(wrong_endpoint.port())
    });
    assert_eq!(
        deployment.observed_sha256.as_deref(),
        Some(wrong.digest.as_str())
    );
    assert!(!deployment.verified);
}
