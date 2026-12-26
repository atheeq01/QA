use crate::gitops::adapters::{
    AdapterParseBounds, parse_azure_devops_pr, parse_github_pr, parse_gitlab_mr,
};
use crate::gitops::clone::{
    CloneBounds, DisposableCloneDir, classify_git_stderr, inspect_target_diff,
};
use crate::gitops::registry::GitTargetRegistry;
use crate::gitops::types::{
    DiffChangeKind, GITOPS_SCHEMA_VERSION, GitOid, GitOpsOutcome, GitRef, HostedProvider,
    RevisionSpec, UnavailableReason,
};
use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

fn run_seed_git(cwd: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "NUL")
        .output()
        .expect("spawn git for synthetic test fixture");
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

struct SyntheticBareRepo {
    _guard: DisposableCloneDir,
    bare_path: std::path::PathBuf,
    commit1_oid: String,
    commit2_oid: String,
}

fn create_synthetic_bare_repo() -> SyntheticBareRepo {
    let guard = DisposableCloneDir::create(None).expect("create temp dir for synthetic bare repo");
    let bare_path = guard.path().join("remote.git");
    let work_path = guard.path().join("seed_work");
    fs::create_dir_all(&bare_path).expect("mkdir bare");
    fs::create_dir_all(&work_path).expect("mkdir seed_work");

    run_seed_git(&bare_path, &["init", "--bare", "--initial-branch=main"]);
    run_seed_git(&work_path, &["init", "--initial-branch=main"]);
    run_seed_git(&work_path, &["config", "user.name", "QA Forge Test"]);
    run_seed_git(
        &work_path,
        &["config", "user.email", "qa-test@example.invalid"],
    );

    fs::write(work_path.join("alpha.txt"), "line1\nline2\n").expect("write alpha");
    fs::write(work_path.join("remove_me.txt"), "bye\n").expect("write remove_me");
    run_seed_git(&work_path, &["add", "."]);
    run_seed_git(&work_path, &["commit", "-m", "initial commit"]);
    let commit1_oid = run_seed_git(&work_path, &["rev-parse", "HEAD"]);

    fs::write(work_path.join("alpha.txt"), "line1\nline2-edited\nline3\n").expect("edit alpha");
    fs::remove_file(work_path.join("remove_me.txt")).expect("remove file");
    fs::write(work_path.join("beta.txt"), "new file\n").expect("write beta");
    run_seed_git(&work_path, &["add", "-A"]);
    run_seed_git(&work_path, &["commit", "-m", "second commit"]);
    let commit2_oid = run_seed_git(&work_path, &["rev-parse", "HEAD"]);

    run_seed_git(&work_path, &["remote", "add", "origin", "../remote.git"]);
    run_seed_git(&work_path, &["push", "origin", "main"]);

    SyntheticBareRepo {
        _guard: guard,
        bare_path,
        commit1_oid,
        commit2_oid,
    }
}

#[test]
fn strict_oid_and_ref_validation_rejects_abbreviated_and_injection() {
    assert!(GitOid::parse("0123456789abcdef0123456789ABCDEF01234567").is_ok());
    assert_eq!(
        GitOid::parse("0123456789abcdef0123456789ABCDEF01234567")
            .unwrap()
            .as_str(),
        "0123456789abcdef0123456789abcdef01234567"
    );
    assert!(GitOid::parse("0123456").is_err());
    assert!(GitOid::parse("0123456789abcdef0123456789abcdef0123456g").is_err());

    assert!(GitRef::parse("main").is_ok());
    assert!(GitRef::parse("refs/heads/feature/s12").is_ok());
    assert!(GitRef::parse("--upload-pack=calc").is_err());
    assert!(GitRef::parse("main..dev").is_err());
    assert!(GitRef::parse("refs/heads/bad.lock").is_err());
    assert!(GitRef::parse("bad*glob").is_err());
}

#[test]
fn registry_rejects_arbitrary_endpoints_and_unregistered_targets() {
    let reg = GitTargetRegistry::default_approved();
    let approved = reg
        .resolve("github-octocat-hello-world")
        .expect("default approved target exists");
    assert_eq!(
        approved.clone_source(),
        "https://github.com/octocat/Hello-World.git"
    );
    assert_eq!(approved.allowed_protocol(), "https");

    let denied = reg.resolve("arbitrary-model-target").unwrap_err();
    assert_eq!(denied.reason, UnavailableReason::DeniedOrPrivate);

    assert_eq!(
        reg.reject_arbitrary_endpoint("ssh://git@github.com/org/repo.git")
            .reason,
        UnavailableReason::Unsupported
    );
    assert_eq!(
        reg.reject_arbitrary_endpoint("http://example.com/repo.git")
            .reason,
        UnavailableReason::Unsupported
    );
    assert_eq!(
        reg.reject_arbitrary_endpoint("https://evil.example/org/repo.git")
            .reason,
        UnavailableReason::DeniedOrPrivate
    );

    let mut custom = GitTargetRegistry::new();
    let traversal_err = custom
        .register_local_repo("bad-local", "../outside")
        .unwrap_err();
    assert_eq!(traversal_err.reason, UnavailableReason::Unsupported);
}

#[test]
fn local_bare_repo_diff_inventory_and_cleanup() {
    let fixture = create_synthetic_bare_repo();
    let work_parent = DisposableCloneDir::create(None).expect("owned work parent");

    let mut reg = GitTargetRegistry::new();
    reg.register_local_repo("synthetic-bare", &fixture.bare_path)
        .expect("register local bare repo");
    let target = reg.resolve("synthetic-bare").unwrap();

    let base = RevisionSpec::parse(&fixture.commit1_oid).unwrap();
    let head = RevisionSpec::parse(&fixture.commit2_oid).unwrap();

    let inventory = inspect_target_diff(
        target,
        Some(&base),
        &head,
        CloneBounds {
            depth: None,
            ..CloneBounds::default()
        },
        Some(work_parent.path()),
    )
    .expect("inspect diff on local bare repo");

    assert_eq!(inventory.schema_version, GITOPS_SCHEMA_VERSION);
    assert_eq!(
        inventory.base_oid.as_deref(),
        Some(fixture.commit1_oid.as_str())
    );
    assert_eq!(inventory.head_oid, fixture.commit2_oid);
    assert_eq!(inventory.total_files, 3);
    assert_eq!(inventory.total_additions, 3);
    assert_eq!(inventory.total_deletions, 2);
    assert!(!inventory.truncated);

    let alpha = inventory
        .files
        .iter()
        .find(|f| f.path == "alpha.txt")
        .expect("alpha.txt present");
    assert_eq!(alpha.status, DiffChangeKind::Modified);
    assert_eq!(alpha.additions, Some(2));
    assert_eq!(alpha.deletions, Some(1));

    let beta = inventory
        .files
        .iter()
        .find(|f| f.path == "beta.txt")
        .expect("beta.txt present");
    assert_eq!(beta.status, DiffChangeKind::Added);

    let removed = inventory
        .files
        .iter()
        .find(|f| f.path == "remove_me.txt")
        .expect("remove_me.txt present");
    assert_eq!(removed.status, DiffChangeKind::Deleted);

    // Verify disposable clone directory was cleaned up inside work_parent.
    let remaining: Vec<_> = fs::read_dir(work_parent.path()).unwrap().collect();
    assert!(
        remaining.is_empty(),
        "expected disposable clone dir to be cleaned up, found {remaining:?}"
    );
}

#[test]
fn local_bare_repo_single_commit_and_truncation() {
    let fixture = create_synthetic_bare_repo();
    let mut reg = GitTargetRegistry::new();
    reg.register_local_repo("synthetic-bare", &fixture.bare_path)
        .unwrap();
    let target = reg.resolve("synthetic-bare").unwrap();

    let head = RevisionSpec::parse(&fixture.commit1_oid).unwrap();
    let inv = inspect_target_diff(
        target,
        None,
        &head,
        CloneBounds {
            max_diff_files: 1,
            depth: None,
            ..CloneBounds::default()
        },
        None,
    )
    .expect("inspect root commit");

    assert_eq!(inv.base_oid, None);
    assert_eq!(inv.total_files, 2);
    assert_eq!(inv.files.len(), 1);
    assert!(inv.truncated);
}

#[test]
fn local_bare_repo_unavailable_cases_and_size_cap() {
    let fixture = create_synthetic_bare_repo();
    let work_parent = DisposableCloneDir::create(None).expect("owned work parent");

    let mut reg = GitTargetRegistry::new();
    reg.register_local_repo("synthetic-bare", &fixture.bare_path)
        .unwrap();
    let target = reg.resolve("synthetic-bare").unwrap();

    // 1. TooLarge via tiny max_repo_bytes
    let too_large = inspect_target_diff(
        target,
        None,
        &RevisionSpec::parse("main").unwrap(),
        CloneBounds {
            max_repo_bytes: 64,
            depth: None,
            ..CloneBounds::default()
        },
        Some(work_parent.path()),
    )
    .unwrap_err();
    assert_eq!(too_large.reason, UnavailableReason::TooLarge);
    assert!(too_large.observed_bytes.unwrap_or(0) > 64);
    assert!(fs::read_dir(work_parent.path()).unwrap().next().is_none());

    // 2. NotFound for missing ref
    let missing_ref = inspect_target_diff(
        target,
        None,
        &RevisionSpec::parse("refs/heads/does-not-exist").unwrap(),
        CloneBounds {
            depth: None,
            ..CloneBounds::default()
        },
        Some(work_parent.path()),
    )
    .unwrap_err();
    assert_eq!(missing_ref.reason, UnavailableReason::NotFound);

    // 3. NotFound for missing local bare repo path
    reg.register_local_repo("missing-bare", work_parent.path().join("no_such_repo.git"))
        .unwrap();
    let missing_repo = inspect_target_diff(
        reg.resolve("missing-bare").unwrap(),
        None,
        &RevisionSpec::parse("HEAD").unwrap(),
        CloneBounds::default(),
        Some(work_parent.path()),
    )
    .unwrap_err();
    assert_eq!(missing_repo.reason, UnavailableReason::NotFound);

    // 4. Empty bare repo
    let empty_bare = work_parent.path().join("empty.git");
    fs::create_dir_all(&empty_bare).unwrap();
    run_seed_git(&empty_bare, &["init", "--bare", "--initial-branch=main"]);
    reg.register_local_repo("empty-bare", &empty_bare).unwrap();
    let empty_err = inspect_target_diff(
        reg.resolve("empty-bare").unwrap(),
        None,
        &RevisionSpec::parse("HEAD").unwrap(),
        CloneBounds {
            timeout: Duration::from_secs(15),
            depth: None,
            ..CloneBounds::default()
        },
        None,
    )
    .unwrap_err();
    assert_eq!(empty_err.reason, UnavailableReason::Empty);
}

#[test]
fn git_stderr_classification_keeps_unknown_honest() {
    assert_eq!(
        classify_git_stderr("fatal: repository 'https://github.com/x/y.git/' not found"),
        UnavailableReason::NotFound
    );
    assert_eq!(
        classify_git_stderr(
            "fatal: could not read Username for 'https://github.com': terminal prompts disabled"
        ),
        UnavailableReason::DeniedOrPrivate
    );
    assert_eq!(
        classify_git_stderr(
            "fatal: unable to access 'https://github.com/a/b.git/': Could not resolve host: github.com"
        ),
        UnavailableReason::Network
    );
    assert_eq!(
        classify_git_stderr("warning: You appear to have cloned an empty repository."),
        UnavailableReason::Empty
    );
    assert_eq!(
        classify_git_stderr("fatal: pack exceeds maximum allowed size"),
        UnavailableReason::TooLarge
    );
    assert_eq!(
        classify_git_stderr("fatal: protocol 'ssh' is not supported"),
        UnavailableReason::Unsupported
    );
    assert_eq!(
        classify_git_stderr("fatal: some unexpected internal index corruption 0x99"),
        UnavailableReason::Unknown
    );
}

#[test]
fn hosted_adapters_parse_recorded_github_gitlab_ado_mocks_offline() {
    let bounds = AdapterParseBounds::default();

    let gh_pr = r#"{
        "number": 42,
        "title": "Fix login button",
        "state": "open",
        "base": { "ref": "main", "sha": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa" },
        "head": { "ref": "feat/login", "sha": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb" }
    }"#;
    let gh_files = r#"[
        { "filename": "src/login.tsx", "status": "modified", "additions": 10, "deletions": 2 },
        { "filename": "src/new.ts", "previous_filename": "src/old.ts", "status": "renamed", "additions": 0, "deletions": 0 }
    ]"#;
    let gh = parse_github_pr("gh-mock", "org/app", gh_pr, Some(gh_files), bounds).unwrap();
    assert_eq!(gh.provider, HostedProvider::GitHub);
    assert_eq!(gh.pr_id, 42);
    assert_eq!(gh.source_ref, "feat/login");
    assert_eq!(gh.target_ref, "main");
    assert_eq!(gh.changed_files.len(), 2);
    assert_eq!(gh.changed_files[0].status, DiffChangeKind::Modified);
    assert_eq!(gh.changed_files[1].old_path.as_deref(), Some("src/old.ts"));

    let gl_mr = r#"{
        "iid": 17,
        "title": "Update API client",
        "state": "opened",
        "source_branch": "fix/api",
        "target_branch": "main",
        "diff_refs": {
            "base_sha": "cccccccccccccccccccccccccccccccccccccccc",
            "head_sha": "dddddddddddddddddddddddddddddddddddddddd"
        }
    }"#;
    let gl_changes = r#"{
        "changes": [
            { "old_path": "api.rs", "new_path": "api.rs", "new_file": false, "renamed_file": false, "deleted_file": false },
            { "old_path": "legacy.rs", "new_path": "legacy.rs", "new_file": false, "renamed_file": false, "deleted_file": true }
        ]
    }"#;
    let gl = parse_gitlab_mr("gl-mock", "group/proj", gl_mr, Some(gl_changes), bounds).unwrap();
    assert_eq!(gl.provider, HostedProvider::GitLab);
    assert_eq!(gl.pr_id, 17);
    assert_eq!(gl.changed_files[1].status, DiffChangeKind::Deleted);

    let ado_pr = r#"{
        "pullRequestId": 99,
        "title": "ADO pipeline update",
        "status": "active",
        "sourceRefName": "refs/heads/topic/ado",
        "targetRefName": "refs/heads/main",
        "lastMergeTargetCommit": { "commitId": "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee" },
        "lastMergeSourceCommit": { "commitId": "ffffffffffffffffffffffffffffffffffffffff" }
    }"#;
    let ado_changes = r#"{
        "changeEntries": [
            { "item": { "path": "/azure-pipelines.yml" }, "changeType": "edit" },
            { "item": { "path": "/docs/note.md" }, "changeType": "add" }
        ]
    }"#;
    let ado =
        parse_azure_devops_pr("ado-mock", "proj/repo", ado_pr, Some(ado_changes), bounds).unwrap();
    assert_eq!(ado.provider, HostedProvider::AzureDevOps);
    assert_eq!(ado.pr_id, 99);
    assert_eq!(ado.source_ref, "topic/ado");
    assert_eq!(ado.target_ref, "main");
    assert_eq!(ado.changed_files[0].path, "azure-pipelines.yml");
    assert_eq!(ado.changed_files[1].status, DiffChangeKind::Added);

    // Error & boundary payloads
    let gh_404 = parse_github_pr(
        "gh-404",
        "org/app",
        r#"{"message":"Not Found"}"#,
        None,
        bounds,
    )
    .unwrap_err();
    assert_eq!(gh_404.reason, UnavailableReason::NotFound);

    let gl_401 = parse_gitlab_mr(
        "gl-401",
        "group/proj",
        r#"{"message":"401 Unauthorized"}"#,
        None,
        bounds,
    )
    .unwrap_err();
    assert_eq!(gl_401.reason, UnavailableReason::DeniedOrPrivate);

    let ado_empty =
        parse_azure_devops_pr("ado-empty", "proj/repo", "   ", None, bounds).unwrap_err();
    assert_eq!(ado_empty.reason, UnavailableReason::Empty);

    let too_large = parse_github_pr(
        "gh-big",
        "org/app",
        "{}",
        None,
        AdapterParseBounds {
            max_payload_bytes: 1,
            max_files: 10,
        },
    )
    .unwrap_err();
    assert_eq!(too_large.reason, UnavailableReason::TooLarge);

    let outcome: GitOpsOutcome<crate::gitops::HostedPrSnapshot> = Ok(gh).into();
    let json = serde_json::to_string(&outcome).expect("serialize GitOpsOutcome");
    assert!(json.contains("\"status\":\"available\""));
}
