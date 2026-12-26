use crate::{invoice, probe, qa_catalog, qa_checks, runtime, source_graph, types::OutcomeStatus};
use serde::Serialize;
use serde_json::json;
use std::{collections::BTreeSet, fmt::Write, fs, path::Path};

#[derive(Serialize)]
struct Target {
    id: &'static str,
    source: &'static str,
    anchor: &'static str,
    line: Option<usize>,
    roles: &'static str,
    flow: &'static str,
    controls: &'static str,
    api_jobs: &'static str,
    data: &'static str,
    gaps: &'static str,
    probe: Result<probe::ProjectProbeResult, String>,
    graph: Result<source_graph::SourceGraphReport, String>,
}

fn inventory(dir: &Path) -> Vec<Target> {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"));
    [
        ("invoice-fixture", "invoice", "invoice.js", "function wirePrintControls", "Synthetic billing operator and fixture owner",
         "Open final invoice → confirm scope → Print → Chrome preview → Save As → independently compare delivered pages",
         "Invoice Print, preview destination, Save, fixture confirmation and cancelled state",
         "GET /config.json, browser Print handler, Windows Save As; no target background job",
         "Immutable fixture rows, per-transaction delivered PDF, inspected page PNGs",
         "Physical printing and customer templates are outside the approved surface."),
        ("web-fixture", "web", "src/App.tsx", "async function handleSignIn", "Synthetic qa and ops users",
         "Sign-in → dashboard → customer query → rows, empty or service error; customers and settings routes",
         "sign-in, username, synthetic-secret, search-submit, search-outcome and navigation",
         "Vite reviewed jobs; /__qa/login, /__qa/identity, /__qa/search and /__qa/search-observation",
         "Synthetic loopback session and fixed customer rows; no durable web DB",
         "Customers and settings have no approved business oracle."),
        ("tauri-fixture", "tauri", "src-tauri/src/main.rs", "fn ipc_submit_form", "Synthetic qa and ops departments",
         "WebView login and search → order submit/retry → native dialog; debug-only fault paths",
         "login-submit, search-submit, form-submit, form-new-order, native-dialog-btn",
         "Tauri IPC → C# sidecar JSON-RPC, reviewed composite launch",
         "Durable target_state.json, operation ID, order ID, stored total",
         "Owner confirmation of production retry rules and cross-app recovery remains open."),
        ("winforms-fixture", "winforms", "QaForge.WinFormsFixture/Program.cs", "HandleSignIn()", "Owner unresolved; synthetic qa and ops controls",
         "Login, dashboard navigation, search, covered and disabled actions",
         "SignInButton, SearchSubmitButton, BackToLoginButton, covered action",
         "Owned UIA worker; no HTTP API declared",
         "Fixture runtime state and independently inspected synthetic oracle artifacts in desktop tests",
         "No approved BA rule for the full native workflow."),
        ("wpf-fixture", "wpf", "QaForge.WpfFixture/Program.cs", "HandleSignIn()", "Owner unresolved; synthetic qa and ops controls",
         "Login, dashboard navigation, search and overlay transitions",
         "Sign in, Search, Back to login, covered action and overlay",
         "Owned UIA worker; no HTTP API declared",
         "Fixture runtime state and synthetic oracle files from desktop tests",
         "No approved BA rule for the full native workflow."),
    ].into_iter().map(|(id, folder, file, anchor, roles, flow, controls, api_jobs, data, gaps)| {
        let root = repo.join("fixtures").join(folder);
        let source = match id {
            "invoice-fixture" => "fixtures/invoice/invoice.js",
            "web-fixture" => "fixtures/web/src/App.tsx",
            "tauri-fixture" => "fixtures/tauri/src-tauri/src/main.rs",
            "winforms-fixture" => "fixtures/winforms/QaForge.WinFormsFixture/Program.cs",
            _ => "fixtures/wpf/QaForge.WpfFixture/Program.cs",
        };
        let line = fs::read_to_string(root.join(file)).ok().and_then(|text| text.lines().position(|line| line.contains(anchor))).map(|n| n + 1);
        Target { id, source, anchor, line, roles, flow, controls, api_jobs, data, gaps,
            probe: probe::probe_project(&root),
            graph: source_graph::index(&root, &dir.join(format!("{id}-graph.sqlite")), "studio-inventory-v1"),
        }
    }).collect()
}

#[derive(Serialize)]
struct Coverage {
    rule: String,
    target: String,
    status: &'static str,
    required_cases: Vec<String>,
    latest_runs: Vec<String>,
    gap: &'static str,
}

fn coverage(
    workspace: &str,
    rules: &[qa_catalog::Rule],
    invoice_runs: &[invoice::Run],
    cases: &[qa_checks::CaseRecord],
) -> Result<Vec<Coverage>, String> {
    let invoice_build = invoice::current_build()?;
    let web_build = qa_checks::web_build().ok();
    let order_build = crate::tauri::order_build().ok();
    let order_rule = (workspace == qa_catalog::DEFAULT_WORKSPACE)
        .then(qa_catalog::approved_order_rule)
        .and_then(Result::ok);
    let order_mapping_stale = workspace == qa_catalog::DEFAULT_WORKSPACE
        && crate::source_graph::knowledge::catalog_case_invalidated("D01").unwrap_or(true);
    let mut rows = Vec::new();
    for rule in rules {
        if rule.state == qa_catalog::RuleState::Superseded {
            continue;
        }
        let revision = format!("{}@{}", rule.id, rule.revision);
        let mut latest_runs = BTreeSet::new();
        let mut missing = false;
        let mut failed = false;
        for case in &rule.cases {
            if case == "D01" && order_mapping_stale {
                missing = true;
                continue;
            }
            if let Some(r) = invoice_runs.iter().find(|r| {
                r.scope.rule == revision
                    && r.scope.case_id == *case
                    && invoice::is_current(r, &invoice_build)
                    && r.cleanup
                    && (case != "P04" || r.mode == invoice::Mode::Clipped)
            }) {
                let expected_status = if matches!(case.as_str(), "P02" | "P03" | "P04") {
                    OutcomeStatus::Failed
                } else {
                    OutcomeStatus::Passed
                };
                let intact = r.pdf.is_some()
                    && invoice::artifact_for(workspace, &r.scope.run_id, None).is_ok();
                failed |= r.status != expected_status;
                missing |= !intact;
                latest_runs.insert(r.scope.run_id.clone());
            } else if case.starts_with('D') && workspace == qa_catalog::DEFAULT_WORKSPACE {
                let build = if case == "D01" {
                    order_build.as_ref()
                } else {
                    web_build.as_ref()
                };
                let expected: &[&str] = match case.as_str() {
                    "D01" => &[
                        "below_threshold",
                        "threshold",
                        "same_operation_retry",
                        "department_difference",
                        "wrong_durable_total",
                    ],
                    "D02" => &["baseline", "wrong_identity"],
                    "D03" => &["baseline", "search_error", "search_error_hidden"],
                    _ => &[],
                };
                for name in expected {
                    let found = cases.iter().find(|r| {
                        r.case_id == *case
                            && r.rule == revision
                            && (case != "D01"
                                || order_rule.as_ref().is_some_and(|approved| {
                                    approved.rule.version == rule.revision
                                        && r.rule_hash.as_deref()
                                            == Some(approved.rule_hash.as_str())
                                }))
                            && Some(&r.build) == build
                            && r.variation == *name
                    });
                    if let Some(r) = found {
                        latest_runs.insert(r.run_id.clone());
                        let status = if r.seeded {
                            OutcomeStatus::Failed
                        } else {
                            OutcomeStatus::Passed
                        };
                        failed |= r.status != status;
                        missing |= !case_artifact_intact(r);
                    } else {
                        missing = true;
                    }
                }
                missing |= expected.is_empty();
            } else {
                missing = true;
            }
        }
        let (status, gap) = if rule.state != qa_catalog::RuleState::Approved {
            ("draft", "Owner decision or approval pending")
        } else if rule.cases.is_empty() {
            ("not_run", "Approved rule lacks an executable case")
        } else if missing {
            (
                "incomplete",
                "Current build, rule-bound evidence, or matching artifact is missing",
            )
        } else if failed {
            (
                "failed",
                "One or more required current checks did not meet the acceptance sequence",
            )
        } else {
            ("verified", "")
        };
        rows.push(Coverage {
            rule: revision,
            target: rule.target.clone(),
            status,
            required_cases: rule.cases.clone(),
            latest_runs: latest_runs.into_iter().collect(),
            gap,
        });
    }
    Ok(rows)
}

fn case_artifact_intact(record: &qa_checks::CaseRecord) -> bool {
    let file = match record.target.as_str() {
        "web-fixture" => format!(".qa-data/qa-checks/{}/evidence.json", record.run_id),
        "tauri-fixture" => {
            let index = [
                "below_threshold",
                "threshold",
                "same_operation_retry",
                "department_difference",
                "wrong_durable_total",
            ]
            .iter()
            .position(|variation| *variation == record.variation);
            let Some(index) = index else { return false };
            format!(
                ".qa-data/tauri/{}/order-check-{}.json",
                record.run_id,
                index + 1
            )
        }
        _ => return false,
    };
    if file != record.artifact || runtime::validate_run_id(&record.run_id).is_err() {
        return false;
    }
    let Ok(root) = fs::canonicalize(env!("CARGO_MANIFEST_DIR")) else {
        return false;
    };
    let path = file.split('/').fold(root, |path, part| path.join(part));
    if fs::canonicalize(&path).ok().as_deref() != Some(path.as_path()) {
        return false;
    }
    invoice::read_limited(&path, 2 * 1024 * 1024)
        .is_ok_and(|bytes| invoice::sha256(&bytes) == record.artifact_sha256)
}

fn md(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('|', "&#124;")
        .replace(['\r', '\n'], " ")
}

#[derive(Clone, Serialize)]
pub struct Export {
    pub workspace: String,
    pub directory: String,
    pub verified: usize,
    pub approved: usize,
    pub ba: String,
    pub qa: String,
    pub matrix: String,
}

pub fn export(workspace: &str) -> Result<Export, String> {
    export_inner(workspace, false)
}

pub fn coverage_counts(workspace: &str) -> Result<(usize, usize), String> {
    let rules = qa_catalog::rules(workspace)?;
    let runs = invoice::history_for(workspace, 100)?;
    let cases = if workspace == qa_catalog::DEFAULT_WORKSPACE {
        qa_checks::history()?
    } else {
        Vec::new()
    };
    let verified = coverage(workspace, &rules, &runs, &cases)?
        .iter()
        .filter(|row| row.status == "verified")
        .count();
    let approved = rules
        .iter()
        .filter(|rule| rule.state == qa_catalog::RuleState::Approved)
        .count();
    Ok((verified, approved))
}

fn export_inner(workspace: &str, report_pdf: bool) -> Result<Export, String> {
    let profile = qa_catalog::profile(workspace)?;
    let dir = qa_catalog::root()?.join("reports").join(workspace);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    if fs::canonicalize(&dir).map_err(|e| e.to_string())? != dir {
        return Err("Report output directory is redirected".into());
    }
    let mut catalog = inventory(&dir);
    if workspace == qa_catalog::ALTERNATE_WORKSPACE {
        catalog.retain(|t| t.id == invoice::TARGET);
    }
    let rules = qa_catalog::rules(workspace)?;
    let runs = invoice::history_for(workspace, 100)?;
    let cases = if workspace == qa_catalog::DEFAULT_WORKSPACE {
        qa_checks::history()?
    } else {
        Vec::new()
    };
    let matrix = coverage(workspace, &rules, &runs, &cases)?;
    let approved = rules
        .iter()
        .filter(|rule| rule.state == qa_catalog::RuleState::Approved)
        .count();
    let verified = matrix.iter().filter(|row| row.status == "verified").count();
    let mut ba = format!(
        "# Business analysis · {}\n\nDraft inventory · profile v{} · {} · {}\n\n",
        workspace, profile.revision, profile.locale, profile.currency
    );
    for t in &catalog {
        let _ = writeln!(
            ba,
            "## {}\n\n- Roles: {}\n- Process: {}\n- Controls: {}\n- Interfaces and jobs: {}\n- Records and artifacts: {}\n- Source inspection: `{}:{}` (`{}`)\n- Gaps: {}",
            t.id,
            t.roles,
            t.flow,
            t.controls,
            t.api_jobs,
            t.data,
            t.source,
            t.line.unwrap_or(0),
            t.anchor,
            t.gaps
        );
        if let Ok(graph) = &t.graph {
            let _ = writeln!(
                ba,
                "- Graph: {} files, {} symbols, {} controls, {} edges, {} unsupported files, {} parse-error files.",
                graph.total_files,
                graph.total_symbols,
                graph.total_controls,
                graph.total_edges,
                graph.unsupported_files,
                graph.parse_error_files
            );
        }
        let observed: Vec<_> = runs
            .iter()
            .filter(|run| run.scope.target == t.id && run.browser.is_some())
            .take(2)
            .map(|run| run.scope.run_id.as_str())
            .chain(
                cases
                    .iter()
                    .filter(|r| r.target == t.id)
                    .take(3)
                    .map(|r| r.run_id.as_str()),
            )
            .collect();
        let _ = writeln!(
            ba,
            "- Runtime observations in this workspace: {}\n",
            if observed.is_empty() {
                "None recorded by the chat QA runner".into()
            } else {
                observed.join(", ")
            }
        );
    }
    ba.push_str("## Rule register\n\n| Rule | Target | State | Owner | Claim and provenance | Open question |\n|---|---|---|---|---|---|\n");
    for r in &rules {
        let _ = writeln!(
            ba,
            "| {}@{} | {} | {:?} | {} | {} · {} · `{}` | {} |",
            r.id,
            r.revision,
            r.target,
            r.state,
            md(r.owner.as_deref().unwrap_or("Unowned")),
            md(&r.statement),
            r.origin,
            md(&r.locator),
            md(r.open_question.as_deref().unwrap_or("—"))
        );
    }
    ba.push_str("\n## Decisions and examples\n\n| Condition | Required outcome |\n|---|---|\n| Full A4 invoice | 4 pages and L001–L048, once in order, visible total 4800. |\n| Letter landscape | Pagination may change. Every invoice row and the total still reconcile. |\n| Save cancelled | No current file. Invoice state is unchanged. |\n| Service fails during customer search | Recoverable error · compare with HTTP 200 and zero valid rows. |\n| QA order exactly 10000 units | One order at 9000 minor units; resubmission of the same operation keeps one record. |\n");
    ba.push_str("\n## Disagreements for review\n\n- Dashboard navigation can bypass sign-in. A screen transition alone cannot support AUTH-01. Compare independent fixture identity.\n- Trace from previous search handler: HTTP and parse errors were mapped to zero results. The D03 fault retains this disagreement as a deliberate seed.\n- Draft native workflows require a named owner and an authoritative durable postcondition.\n\n## External specifications\n\n- HTML Living Standard §8.9.2 defines the browser printing interaction. Business content comes from the supplied invoice manifest. [WHATWG](https://html.spec.whatwg.org/multipage/timers-and-user-prompts.html#printing)\n- CSS Fragmentation Level 3 defines forced breaks and fragmentation. It applies to the synthetic browser template. [W3C](https://www.w3.org/TR/css-break-3/)\n");

    let mut matrix_md = format!(
        "# Coverage · {workspace}\n\n{verified}/{approved} approved rules have all current required evidence. Drafts are excluded from the denominator.\n\n| Rule | Target | Required cases | Status | Run evidence | Gap |\n|---|---|---|---|---|---|\n"
    );
    for row in &matrix {
        let _ = writeln!(
            matrix_md,
            "| {} | {} | {} | {} | {} | {} |",
            row.rule,
            row.target,
            row.required_cases.join(", "),
            row.status,
            row.latest_runs.join(", "),
            row.gap
        );
    }
    let mut qa = format!(
        "# QA report · {workspace}\n\nEnvironment: {} · profile v{} · invoice build `{}` · verified coverage {verified}/{approved}.\n\n{}",
        std::env::consts::OS,
        profile.revision,
        invoice::current_build()?,
        matrix_md
    );
    qa.push_str("\n## Invoice runs\n");
    for run in &runs {
        let base = if workspace == qa_catalog::DEFAULT_WORKSPACE {
            format!("../../../invoice/{}", run.scope.run_id)
        } else {
            format!("../../{workspace}/{}", run.scope.run_id)
        };
        let _ = writeln!(
            qa,
            "\n### {} · {} · {:?}\n\n- Scope: {} · {} · {} · `{}`\n- Expected pages {:?}. Delivered pages {:?}. Missing {}. Duplicate {}.\n- Evidence: [run record]({base}/run.json){}",
            run.scope.case_id,
            run.scope.run_id,
            run.status,
            run.scope.target,
            run.scope.subject,
            run.scope.rule,
            run.scope.build,
            run.expected_pages,
            run.actual_pages,
            run.missing.join(", "),
            run.duplicate.join(", "),
            if run.pdf.is_some() {
                format!(" · [delivered file]({base}/delivered.pdf)")
            } else {
                String::new()
            }
        );
        for check in run
            .assertions
            .iter()
            .filter(|a| a.status != OutcomeStatus::Passed)
        {
            let _ = writeln!(
                qa,
                "- Observed mismatch `{}` · expected `{}` · actual `{}`.",
                check.name, check.expected, check.actual
            );
        }
        if let Some(diagnostic) = &run.diagnostic {
            let _ = writeln!(qa, "- Diagnostic: {}", md(diagnostic));
        }
        if run.status == OutcomeStatus::Failed {
            qa.push_str("- Severity: high for incomplete or incorrect invoice output. Proposed repair: compare the page composition and footer bounds with the independent manifest, then rerun the same check. Cause needs source confirmation.\n");
        }
    }
    qa.push_str("\n## Other workflows\n");
    for record in &cases {
        let relative = record
            .artifact
            .strip_prefix(".qa-data/")
            .unwrap_or(&record.artifact);
        let _ = writeln!(
            qa,
            "\n- {} · {} · {:?} · `{}` · `{}` · [{}](../../../{}). Expected `{}`. Actual `{}`.",
            record.case_id,
            record.variation,
            record.status,
            record.build,
            record.transaction,
            record.run_id,
            relative,
            record.expected,
            compact_actual(record)
        );
        if record.status == OutcomeStatus::Failed {
            let _ = writeln!(
                qa,
                "  Observed defect · high severity. Proposed repair: {}.",
                match record.case_id.as_str() {
                    "D01" =>
                        "reconcile the saved total with the independent threshold arithmetic for the same order",
                    "D02" => "bind login success to the independently read authenticated identity",
                    _ =>
                        "preserve service failure as a recoverable error distinct from a healthy empty result",
                }
            );
        }
    }
    let snapshot = json!({"schema_version":1,"profile":profile,"inventory":catalog,"rules":rules,"invoice_runs":runs,"workflow_cases":cases,"coverage":matrix,"verified":verified,"approved":approved});
    for (name, content) in [
        ("BA.md", ba.as_bytes()),
        ("QA.md", qa.as_bytes()),
        ("coverage.md", matrix_md.as_bytes()),
    ] {
        crate::write_atomic(&dir.join(name), content)?;
    }
    crate::write_atomic(
        &dir.join("catalog.json"),
        &serde_json::to_vec_pretty(&snapshot).map_err(|e| e.to_string())?,
    )?;
    crate::write_atomic(&dir.join("QA.html"), html(&qa).as_bytes())?;
    if report_pdf {
        export_pdf(&dir)?;
    }
    qa_catalog::audit(
        workspace,
        "reports_exported",
        json!({"verified":verified,"approved":approved,"pdf":report_pdf}),
    )?;
    Ok(Export {
        workspace: workspace.into(),
        directory: dir.display().to_string(),
        verified,
        approved,
        ba,
        qa,
        matrix: matrix_md,
    })
}

fn compact_actual(record: &qa_checks::CaseRecord) -> serde_json::Value {
    if let Some(independent) = record.actual.get("independent") {
        return independent.clone();
    }
    record.actual.clone()
}

fn html(text: &str) -> String {
    let mut out = String::from(
        "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\"><title>QA Forge evidence</title><style>body{color:#071b2b;background:#eee;font:16px/1.5 system-ui;margin:2rem auto;max-width:76ch;padding:0 1rem}p,li{overflow-wrap:anywhere}</style><main>",
    );
    for line in text.lines() {
        let clean = md(line);
        match clean.as_str() {
            s if s.starts_with("### ") => {
                let _ = writeln!(out, "<h3>{}</h3>", &s[4..]);
            }
            s if s.starts_with("## ") => {
                let _ = writeln!(out, "<h2>{}</h2>", &s[3..]);
            }
            s if s.starts_with("# ") => {
                let _ = writeln!(out, "<h1>{}</h1>", &s[2..]);
            }
            "" => (),
            s => {
                let _ = writeln!(out, "<p>{s}</p>");
            }
        }
    }
    out.push_str("</main></html>");
    out
}

pub fn export_with_pdf(workspace: &str) -> Result<Export, String> {
    export_inner(workspace, true)
}

fn export_pdf(dir: &Path) -> Result<(), String> {
    use pdf_oxide::writer::{PdfWriter, PdfWriterConfig};

    const PAGE_HEIGHT: f32 = 842.0;
    const LINES_PER_PAGE: usize = 53;
    const MAX_PAGES: usize = 200;
    let bytes = invoice::read_limited(&dir.join("QA.md"), 4 * 1024 * 1024)?;
    let markdown = std::str::from_utf8(&bytes).map_err(|error| error.to_string())?;
    if markdown.is_empty() {
        return Err("Report PDF needs a nonempty QA report.".into());
    }
    let config = PdfWriterConfig::default()
        .with_title("QA Forge verification report")
        .with_author("QA Forge Studio");
    let mut writer = PdfWriter::with_config(config);
    let mut rendered_lines = Vec::new();
    for line in markdown.lines() {
        let heading = line.starts_with('#');
        let text = if heading {
            line.trim_start_matches(['#', ' '])
        } else {
            line
        };
        let text = text
            .replace(['–', '—'], "-")
            .replace('→', ">")
            .replace('·', "|");
        let width = if heading { 78 } else { 88 };
        let mut remaining = text.as_str();
        while let Some((boundary, _)) = remaining.char_indices().nth(width) {
            let split = remaining[..boundary]
                .rfind(char::is_whitespace)
                .filter(|&position| position > 0)
                .unwrap_or(boundary);
            rendered_lines.push((remaining[..split].to_owned(), heading));
            remaining = remaining[split..].trim_start();
        }
        rendered_lines.push((remaining.to_owned(), heading));
        if rendered_lines.len() > LINES_PER_PAGE * MAX_PAGES {
            return Err("Report PDF exceeds 200 pages.".into());
        }
    }
    for lines in rendered_lines.chunks(LINES_PER_PAGE) {
        let mut page = writer.add_a4_page();
        page.set_fill_color(0.027, 0.106, 0.169);
        for (index, (text, heading)) in lines.iter().enumerate() {
            let (font, size) = if *heading {
                ("Courier-Bold", 10.0)
            } else {
                ("Courier", 9.0)
            };
            page.add_text(
                text,
                42.0,
                PAGE_HEIGHT - 50.0 - index as f32 * 14.0,
                font,
                size,
            );
        }
    }
    let pdf = writer
        .finish()
        .map_err(|error| format!("Report PDF render failed: {error}"))?;
    crate::cli::write_atomic_bytes(&dir.join("QA.pdf"), &pdf)
}

#[cfg(test)]
mod tests {
    use super::export_pdf;
    use crate::gitops::clone::DisposableCloneDir;
    use pdf_oxide::PdfDocument;

    #[test]
    fn pdf_export_preserves_text_and_pagination() {
        let dir = DisposableCloneDir::create(None).expect("create temporary report directory");
        let text = format!(
            "# Synthetic verification\n{}Final evidence VERIFIED-42\n",
            "Expected scenario passed.\n".repeat(56)
        );
        std::fs::write(dir.path().join("QA.md"), text).expect("write canonical report");
        export_pdf(dir.path()).expect("export canonical report as PDF");
        let pdf = PdfDocument::open(dir.path().join("QA.pdf")).expect("read the exported PDF");
        assert_eq!(pdf.page_count().expect("count exported pages"), 2);
        assert!(
            pdf.extract_text(0)
                .expect("extract first page")
                .contains("Synthetic verification")
        );
        assert!(
            pdf.extract_text(1)
                .expect("extract last page")
                .contains("Final evidence VERIFIED-42")
        );
    }
}
