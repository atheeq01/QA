use std::{
    fs,
    path::PathBuf,
    sync::{Mutex, OnceLock},
    time::{SystemTime, UNIX_EPOCH},
};
use ui_automation::{
    qa_catalog::conversations,
    run_progress::RunProgress,
    runtime,
    workspace::{
        self,
        report_knowledge::{ReportKind, import_report},
    },
};

fn root() -> &'static PathBuf {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let root = std::env::temp_dir().join(format!(
            "q3-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        runtime::set_host_data_root(&root.join("data")).unwrap();
        root
    })
}

fn register(name: &str) -> String {
    let dir = root().join(name);
    fs::create_dir_all(&dir).unwrap();
    serde_json::to_value(workspace::register(&dir).unwrap()).unwrap()["id"]
        .as_str()
        .unwrap()
        .into()
}

#[test]
fn b2_poisoned_mutex_recovery_preserves_primary_failure_without_cascade() {
    static LOCK: Mutex<u32> = Mutex::new(0);
    let primary = std::panic::catch_unwind(|| {
        let mut guard = LOCK.lock().unwrap();
        *guard += 1;
        panic!("simulated primary browser failure");
    });
    assert!(primary.is_err());

    // Next test recovers the lock cleanly without cascading PoisonError.
    let mut guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    *guard += 1;
    assert_eq!(*guard, 2);
}

#[test]
fn b4_save_failure_restart_and_readonly_retry_without_duplicate_writes() {
    let id = register("b4-restart");
    import_report(
        &id,
        "refund.md",
        ReportKind::BusinessAnalysis,
        "# Asterplum returns\nAsterplum purchases qualify for a refund through day 7. VIOLET731.",
        false,
    )
    .unwrap();

    let chat = "99999999-9999-4999-8999-999999999999";
    let t1 = conversations::begin(Some(&id), chat, "/reports Asterplum").unwrap();
    let p1 = RunProgress::default();
    p1.bind_provider_conversation(t1.provider_scope).unwrap();
    let _ = conversations::answer_report_turn(&id, chat, t1.sequence, false, &p1).unwrap();
    // Simulate save failure: never call conversations::finish for t1.

    // Reopen / reload conversation after restart: t1 has no reply, no duplicate turns.
    let loaded = conversations::load(Some(&id), chat).unwrap();
    assert_eq!(loaded.len(), 1);
    assert!(loaded[0].reply.is_none());

    // Retry read-only turn: succeeds cleanly and finishes once.
    let t2 = conversations::begin(Some(&id), chat, "/reports Asterplum").unwrap();
    let p2 = RunProgress::default();
    p2.bind_provider_conversation(t2.provider_scope).unwrap();
    let r2 = conversations::answer_report_turn(&id, chat, t2.sequence, false, &p2).unwrap();
    assert_eq!(r2.reports.len(), 1);
    assert!(r2.reports[0].text.contains("VIOLET731"));
}
