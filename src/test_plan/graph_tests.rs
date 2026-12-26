use std::collections::BTreeSet;

use std::fs;

use std::path::{Path, PathBuf};

use std::sync::atomic::{AtomicU64, Ordering};

use super::{Action, Bindings};
use crate::gitops::func_diff::{resolve_commit_oid_local, run_sanitized_git};
use crate::source_graph::knowledge::snapshot;

static SEQ: AtomicU64 = AtomicU64::new(0);

struct TempRepo(PathBuf);

impl TempRepo {
    fn new(tag: &str) -> Self {
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("plan_graph_{}_{}_{}", tag, std::process::id(), id));
        fs::create_dir_all(&dir).expect("create temp dir");
        git(&dir, &["init"]);
        git(&dir, &["config", "user.email", "fixture@example.test"]);
        git(&dir, &["config", "user.name", "Fixture Bot"]);
        Self(dir)
    }

    fn write(&self, rel: &str, content: &str) {
        let path = self.0.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent dirs");
        }
        fs::write(path, content).expect("write fixture file");
    }

    fn commit_all(&self, msg: &str) {
        git(&self.0, &["add", "."]);
        git(&self.0, &["commit", "-m", msg]);
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempRepo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn git(dir: &Path, args: &[&str]) {
    let mut options = vec![
        "-c".to_string(),
        "core.hooksPath=NUL".to_string(),
        "-c".to_string(),
        "commit.gpgSign=false".to_string(),
    ];
    options.extend(args.iter().map(|arg| (*arg).to_owned()));
    let out = run_sanitized_git(dir, &options, 8192).expect("run git");
    assert!(
        out.exit_code == Some(0),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
}

fn bindings(src_rev: &str, graph_rev: &str, ba_ver: &str, rule_hash: &str) -> Bindings {
    Bindings {
        source_revision: src_rev.to_string(),
        graph_revision: graph_rev.to_string(),
        story_id: "STORY-101".to_string(),
        rule_id: "RULE-202".to_string(),
        ba_version: ba_ver.to_string(),
        approved_rule_hash: rule_hash.to_string(),
        fixture_hash: "d".repeat(64),
        environment: "local".to_string(),
    }
}

fn step_aliases(steps: &[super::TestStep]) -> BTreeSet<(String, String)> {
    steps
        .iter()
        .filter_map(|s| match &s.action {
            Action::UiFill {
                target,
                input_alias,
            } => Some((target.clone(), input_alias.clone())),
            Action::UiClick { target } => Some((target.clone(), "click".to_string())),
            _ => None,
        })
        .collect()
}

fn setup_repo() -> TempRepo {
    let repo = TempRepo::new("auth");
    repo.write("src/alpha/LoginA.tsx", r#"
export function LoginA() {
  const send = () => fetch("/api/v1/alpha-gate", { method: "POST" });
  return <form><input type="password" data-testid="pw-alpha-91" /><button data-testid="btn-alpha-91" onClick={send}>Go</button></form>;
}
"#);
    repo.write("src/beta/LoginB.tsx", r#"
export function LoginB() {
  const send = () => fetch("/api/v2/beta-door", { method: "POST" });
  return <form><input type="password" data-testid="pw-beta-42" /><button data-testid="btn-beta-42" onClick={send}>Enter</button></form>;
}
"#);
    repo.write(
        "src/server/routes.ts",
        r#"
export function register(app: any, db: any, authMiddleware: any, handler: any) {
  app.get("/api/v1/alpha-gate", authMiddleware, handler);
  return db.prepare("SELECT id, handle FROM accounts WHERE id = ?");
}
"#,
    );
    repo.commit_all("initial synthetic fixtures");
    repo
}

#[test]
fn plan_graph_discovers_aliases_boundaries_and_staleness() {
    let repo = setup_repo();
    let oid = resolve_commit_oid_local(repo.path(), "HEAD").expect("resolve HEAD");
    let snap = snapshot(repo.path(), &oid).expect("snapshot");
    let b = bindings(&snap.commit, &snap.revision, "ba-v1", &"a".repeat(64));

    let draft_a =
        super::draft(&snap, "src/alpha/LoginA.tsx", b.clone(), true).expect("draft alpha");
    let draft_b = super::draft(&snap, "src/beta/LoginB.tsx", b.clone(), true).expect("draft beta");
    assert_ne!(
        step_aliases(&draft_a.case.steps),
        step_aliases(&draft_b.case.steps)
    );

    let full = super::draft(&snap, "src/alpha/LoginA.tsx", b.clone(), true).expect("draft full");
    let disc = format!("{:?}", full.discovery);
    assert!(
        full.discovery
            .iter()
            .any(|e| format!("{:?}", e.kind).contains("AuthBoundary"))
    );
    assert!(disc.contains("alpha-gate") && disc.contains("accounts"));
    assert!(format!("{:?}", full.gaps).to_lowercase().contains("native"));

    let full_repeat = super::draft(&snap, "src/alpha/LoginA.tsx", b, true).expect("repeat draft");
    assert_eq!(full.sha256, full_repeat.sha256);

    let ba_changed = bindings(&snap.commit, &snap.revision, "ba-v2", &"b".repeat(64));
    let blocked_ba =
        super::draft(&snap, "src/alpha/LoginA.tsx", ba_changed, false).expect("ba change");
    assert!(blocked_ba.blocked);

    repo.write("src/server/routes.ts", "// modified\n");
    repo.commit_all("modify server route");
    let oid2 = resolve_commit_oid_local(repo.path(), "HEAD").expect("resolve HEAD 2");
    let snap2 = snapshot(repo.path(), &oid2).expect("snapshot 2");
    assert_ne!(snap2.commit, snap.commit);

    let stale_b = bindings(&snap.commit, &snap.revision, "ba-v1", &"a".repeat(64));
    let stale_draft = super::draft(&snap2, "src/alpha/LoginA.tsx", stale_b, true);
    assert!(stale_draft.is_err());
}
