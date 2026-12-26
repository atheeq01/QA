use serde::Serialize;
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use ui_automation::mcp_tools::{McpGroup, McpScope, call_tool};
use ui_automation::run_progress::RunProgress;
use ui_automation::runtime;
use ui_automation::source_graph;
use ui_automation::workspace;
use ui_automation::workspace::report_knowledge::{
    ReportKind, get_coverage, import_report, search_with_progress,
};

static TEST_ROOT: OnceLock<PathBuf> = OnceLock::new();
static REPO_COUNTER: AtomicU64 = AtomicU64::new(0);

const ERP_ASSUMPTION_MARKERS: &[&str] = &[
    "erp",
    "invoice",
    "asterplum",
    "purchase_order",
    "general_ledger",
    "accounts_payable",
    "sales_order",
    "vendor",
];

fn host_root() -> &'static PathBuf {
    TEST_ROOT.get_or_init(|| {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "qa-forge-release-unfamiliar-{}-{nanos}",
            std::process::id()
        ));
        let data_root = root.join("host-data");
        fs::create_dir_all(&data_root).unwrap();
        runtime::set_host_data_root(&data_root).unwrap();
        root
    })
}

fn new_temp_repo(prefix: &str) -> PathBuf {
    let seq = REPO_COUNTER.fetch_add(1, Ordering::Relaxed);
    let repo = host_root().join(format!("{prefix}-{seq}"));
    fs::create_dir_all(repo.join("src")).unwrap();
    repo
}

fn write_library_lending_repo(repo: &Path) {
    fs::create_dir_all(repo.join("src/web")).unwrap();
    fs::write(
        repo.join("Cargo.toml"),
        "[package]\nname = \"community_library_lending\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .unwrap();
    fs::write(
        repo.join("src/lib.rs"),
        r#"pub fn checkout_patron_book(patron_card: &str, isbn: &str, days_overdue: u32) -> u32 {
    if patron_card.is_empty() || isbn.is_empty() {
        return 0;
    }
    calculate_overdue_fine(days_overdue)
}

pub fn calculate_overdue_fine(days_overdue: u32) -> u32 {
    if days_overdue <= 2 {
        0
    } else {
        (days_overdue - 2) * 25
    }
}

pub fn renew_loan_period(active_holds: u32) -> bool {
    active_holds == 0
}
"#,
    )
    .unwrap();
    fs::write(
        repo.join("src/web/LoanDesk.tsx"),
        r#"export function LoanDesk() {
  return (
    <section>
      <button data-testid="checkout-book-btn">Checkout Book</button>
      <button data-testid="return-book-btn">Return Book</button>
    </section>
  );
}
"#,
    )
    .unwrap();
}

fn write_pet_clinic_repo(repo: &Path) {
    fs::write(
        repo.join("Cargo.toml"),
        "[package]\nname = \"pet_clinic_scheduler\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .unwrap();
    fs::write(
        repo.join("src/lib.rs"),
        r#"pub fn schedule_vaccination_visit(pet_microchip: &str, booster_weeks: u32) -> bool {
    !pet_microchip.is_empty() && booster_weeks >= 3
}
"#,
    )
    .unwrap();
}

fn assert_no_erp_assumptions<T: Serialize>(label: &str, value: &T) {
    let serialized = serde_json::to_string(value).unwrap().to_ascii_lowercase();
    for marker in ERP_ASSUMPTION_MARKERS {
        assert!(
            !serialized
                .split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_')
                .any(|word| word == *marker),
            "{label} unexpectedly contained ERP marker '{marker}': {serialized}"
        );
    }
}

#[test]
fn unfamiliar_library_lending_project_graph_and_report_evidence() {
    let repo = new_temp_repo("library-lending");
    write_library_lending_repo(&repo);

    // 1. Project registration, analysis, explanation, and case planning.
    let registered = workspace::register(&repo)
        .unwrap()
        .with_project_analysis()
        .unwrap();
    let ws_id = registered.id().to_owned();
    let inspected = workspace::inspect_registered(&ws_id).unwrap();
    assert_eq!(inspected.id(), ws_id);
    assert_no_erp_assumptions("registered workspace", &registered);

    let progress = RunProgress::default();
    let explanation = workspace::explain_project(
        &ws_id,
        "How does checkout_patron_book handle calculate_overdue_fine?",
        &[],
        &progress,
    )
    .unwrap();
    let explained_json = serde_json::to_string(&explanation).unwrap();
    assert!(
        explained_json.contains("checkout_patron_book")
            || explained_json.contains("calculate_overdue_fine"),
        "expected library symbol evidence in explanation: {explained_json}"
    );
    assert_no_erp_assumptions("project explanation", &explanation);

    let plan = call_tool(
        McpGroup::Full,
        McpScope::Qa,
        "project_plan_cases",
        &json!({
            "workspace_id": ws_id,
            "question": "Test checkout book and overdue fine"
        }),
    )
    .unwrap();
    let plan_text = plan.to_string().to_ascii_lowercase();
    assert!(
        plan_text.contains("checkout")
            || plan_text.contains("book")
            || plan_text.contains("loan")
            || plan_text.contains("library"),
        "expected library-specific evidence in planned cases: {plan}"
    );
    assert_no_erp_assumptions("project_plan_cases", &plan);

    // 2. Source graph indexing, FTS lookup, and syntactic impact tracing.
    let graph_db = host_root().join(format!("{ws_id}-graph.sqlite"));
    let graph_report = source_graph::index(&repo, &graph_db, "lib-rev-1").unwrap();
    assert!(graph_report.total_files >= 2);
    assert!(graph_report.total_symbols >= 3);
    assert!(graph_report.total_controls >= 2);
    assert_no_erp_assumptions("source graph report", &graph_report);

    let fts = source_graph::query_fts(&graph_db, "checkout_patron_book", 10).unwrap();
    assert!(
        fts.hits
            .iter()
            .any(|hit| hit.name == "checkout_patron_book" && hit.rel_path == "src/lib.rs"),
        "expected FTS hit for checkout_patron_book in src/lib.rs: {fts:?}"
    );
    assert_no_erp_assumptions("source graph FTS", &fts);

    let impact =
        source_graph::impact_from_paths(&graph_db, &["src/lib.rs".to_string()], 2).unwrap();
    assert!(
        impact
            .impacted_symbols
            .iter()
            .any(|sym| sym.name == "checkout_patron_book"),
        "expected impacted symbol checkout_patron_book: {impact:?}"
    );
    assert_no_erp_assumptions("source graph impact", &impact);

    // 3. Workspace-scoped report ingestion, coverage, and offline keyword retrieval.
    let ingested = import_report(
        &ws_id,
        "lending_policy.md",
        ReportKind::BusinessAnalysis,
        "Patrons receive a two-day grace period before overdue book fines accrue at 25 cents per day.",
        false,
    )
    .unwrap();
    assert_eq!(ingested.name, "lending_policy.md");
    assert!(ingested.chunks >= 1);

    let coverage = get_coverage(&ws_id).unwrap();
    assert_eq!(coverage.active_documents, 1);
    assert!(coverage.total_chunks >= 1);
    assert_no_erp_assumptions("report coverage", &coverage);

    let hits = search_with_progress(&ws_id, "grace period overdue", false, &progress).unwrap();
    assert!(
        hits.iter()
            .any(|hit| hit.name == "lending_policy.md" && hit.text.contains("grace period")),
        "expected library lending policy hit: {hits:?}"
    );
    assert_no_erp_assumptions("report search hits", &hits);
}

#[test]
fn unfamiliar_workspaces_stay_isolated_across_projects_graphs_and_reports() {
    let lib_repo = new_temp_repo("iso-library");
    let clinic_repo = new_temp_repo("iso-clinic");
    write_library_lending_repo(&lib_repo);
    write_pet_clinic_repo(&clinic_repo);

    let lib_ws = workspace::register(&lib_repo).unwrap();
    let clinic_ws = workspace::register(&clinic_repo).unwrap();
    assert_ne!(lib_ws.id(), clinic_ws.id());

    import_report(
        lib_ws.id(),
        "lending_rules.md",
        ReportKind::BusinessAnalysis,
        "Overdue library books cannot be renewed when holds exist.",
        false,
    )
    .unwrap();
    import_report(
        clinic_ws.id(),
        "clinic_rules.md",
        ReportKind::BusinessAnalysis,
        "Rabies vaccination booster requires a three-week interval.",
        false,
    )
    .unwrap();

    let progress = RunProgress::default();
    let lib_cross_hits =
        search_with_progress(lib_ws.id(), "vaccination", false, &progress).unwrap();
    assert!(
        lib_cross_hits.is_empty(),
        "library workspace must not see clinic report hits: {lib_cross_hits:?}"
    );

    let clinic_cross_hits =
        search_with_progress(clinic_ws.id(), "overdue", false, &progress).unwrap();
    assert!(
        clinic_cross_hits.is_empty(),
        "clinic workspace must not see library report hits: {clinic_cross_hits:?}"
    );

    let lib_explain =
        workspace::explain_project(lib_ws.id(), "schedule_vaccination_visit", &[], &progress)
            .unwrap();
    let lib_explain_json = serde_json::to_string(&lib_explain).unwrap();
    assert!(!lib_explain_json.contains("schedule_vaccination_visit"));
    assert!(!lib_explain_json.contains("pet_clinic_scheduler"));
    assert_no_erp_assumptions("isolated library explanation", &lib_explain);

    let lib_graph_db = host_root().join(format!("{}-iso-graph.sqlite", lib_ws.id()));
    source_graph::index(&lib_repo, &lib_graph_db, "iso-lib-1").unwrap();
    let cross_fts =
        source_graph::query_fts(&lib_graph_db, "schedule_vaccination_visit", 10).unwrap();
    assert!(
        cross_fts.hits.is_empty(),
        "library graph must not contain clinic symbols: {cross_fts:?}"
    );
}
