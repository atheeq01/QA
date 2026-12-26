use crate::browser::{
    self,
    act::{InputSource, SecretStore, WaitPredicate},
    dom::FindQuery,
};
use crate::{invoice, qa_catalog, runtime, scenario, tauri, types::OutcomeStatus};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CaseRecord {
    pub schema_version: u32,
    pub case_id: String,
    pub case_revision: u32,
    pub rule: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule_hash: Option<String>,
    pub target: String,
    pub build: String,
    pub run_id: String,
    pub transaction: String,
    pub variation: String,
    pub seeded: bool,
    pub status: OutcomeStatus,
    pub expected: Value,
    pub actual: Value,
    pub artifact: String,
    pub artifact_sha256: String,
}

pub fn build_digest(paths: &[PathBuf]) -> Result<String, String> {
    let mut hash = Sha256::new();
    for path in paths {
        let meta = fs::symlink_metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
        if !meta.is_file() || meta.len() == 0 || meta.len() > 64 * 1024 * 1024 {
            return Err("approved build input is missing or exceeds its byte bound".into());
        }
        hash.update(meta.len().to_le_bytes());
        let file = fs::File::open(path).map_err(|e| e.to_string())?;
        if io::copy(&mut file.take(meta.len() + 1), &mut hash).map_err(|e| e.to_string())?
            != meta.len()
        {
            return Err("build input changed while being read".into());
        }
    }
    Ok(format!("{:x}", hash.finalize()))
}

pub fn web_build() -> Result<String, String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/web");
    build_digest(
        &[
            "src/App.tsx",
            "src/style.css",
            "src/main.tsx",
            "index.html",
            "vite.config.mjs",
            "package-lock.json",
        ]
        .map(|p| root.join(p)),
    )
}

pub fn quality(target: &str) -> Result<crate::code_quality::QualityReport, String> {
    let relative = match target {
        "invoice-fixture" => "fixtures/invoice/invoice.js",
        "web-fixture" => "fixtures/web/src/App.tsx",
        "tauri-fixture" => "fixtures/tauri/src/App.tsx",
        "target-sidecar" => "workers/target-mcp/QaForge.TargetMcp/Program.cs",
        _ => return Err("unregistered quality target".into()),
    };
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(relative);
    let bytes = crate::invoice::read_limited(&path, crate::code_quality::MAX_SOURCE_BYTES as u64)?;
    let source = std::str::from_utf8(&bytes).map_err(|e| e.to_string())?;
    crate::code_quality::analyze_source(relative, source)
}

fn id_query(id: &str) -> FindQuery {
    FindQuery::TestId { test_id: id.into() }
}

fn definition(case: &str, mode: Option<&str>) -> scenario::ScenarioDefinition {
    let mut def = scenario::builtin_login_search_scenario(mode);
    def.id = format!("CHAT-QA-{case}");
    def.version += 1;
    if case == "D02" {
        def.steps.retain(|step| {
            ![
                "s10_type_search_query",
                "s11_press_enter_search",
                "s12_wait_customer_row",
                "s13_assert_keydowns_fired",
            ]
            .contains(&step.id.as_str())
        });
    } else {
        for step in &mut def.steps {
            step.op = match step.id.as_str() {
                "s10_type_search_query" => scenario::ScenarioOp::Type {
                    locator: id_query("search-input"),
                    input: InputSource::Literal("Nobody QA Forge".into()),
                },
                "s11_press_enter_search" => scenario::ScenarioOp::Click {
                    locator: id_query("search-submit"),
                },
                "s12_wait_customer_row" => scenario::ScenarioOp::Wait {
                    predicate: WaitPredicate::Visible {
                        locator: id_query("search-outcome"),
                    },
                },
                "s13_assert_keydowns_fired" => scenario::ScenarioOp::Assert {
                    assertion: scenario::AssertionSpec::AccessibleNameContains {
                        locator: id_query("search-outcome"),
                        expected_substring: if mode.is_none() {
                            "No matching customers"
                        } else {
                            "Search unavailable"
                        }
                        .into(),
                    },
                },
                _ => continue,
            };
        }
    }
    def
}

fn oracle(port: u16, path: &str) -> Result<Value, String> {
    let (code, body) =
        scenario::loopback_oracle_request(port, "GET", path, None, Duration::from_secs(2))?;
    if code != 200 {
        return Err(format!("fixture oracle returned HTTP {code}"));
    }
    serde_json::from_str(&body).map_err(|e| e.to_string())
}

fn home() -> Result<PathBuf, String> {
    let home = runtime::resolve_qa_data_subdir("qa-checks")?;
    fs::create_dir_all(&home).map_err(|e| e.to_string())?;
    if fs::canonicalize(&home).map_err(|e| e.to_string())? != home {
        return Err("QA evidence root is redirected".into());
    }
    Ok(home)
}

fn web_case(case: &str, rule: &str, mode: Option<&str>) -> Result<CaseRecord, String> {
    let build = web_build()?;
    let raw = runtime::execute_dev_command(runtime::DevCommand::Start {
        profile: runtime::APPROVED_PROFILE_ID.into(),
        timeout_ms: runtime::DEFAULT_START_TIMEOUT_MS,
    })
    .map_err(|(_, e)| e)?;
    let owned: runtime::RunState = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
    let result = (|| {
        let port = browser::validate_loopback_root_url(&owned.url)?;
        let nonce = oracle(port, "/__qa/health")?
            .get("run_nonce")
            .and_then(Value::as_str)
            .ok_or("owned fixture nonce missing")?
            .to_string();
        let scenario = scenario::execute_approved_scenario(
            &definition(case, mode),
            &SecretStore::with_synthetic_defaults(),
        )?;
        let (expected, independent, expected_step, oracle_ok) = if case == "D02" {
            let actual = oracle(port, "/__qa/identity")?;
            let ok =
                actual["authenticated"] == true && actual["authenticated_user"] == "fixture-user";
            (
                json!({"authenticated": true, "user": "fixture-user"}),
                actual,
                "s9_assert_oracle_identity",
                ok,
            )
        } else {
            let actual = oracle(port, "/__qa/search-observation")?;
            let (http, rows, label) = if mode.is_none() {
                (200, json!(0), "No matching customers")
            } else {
                (503, Value::Null, "Search unavailable")
            };
            let ok = actual["run_nonce"] == nonce
                && actual["search"]
                    == json!({
                        "query": "nobody qa forge", "response_status": http, "row_count": rows,
                    });
            (
                json!({"http": http, "row_count": rows, "ui": label}),
                actual,
                "s13_assert_keydowns_fired",
                ok,
            )
        };
        let current = oracle(port, "/__qa/health")?;
        let trusted =
            current["run_nonce"] == nonce && web_build()? == build && scenario.cleanup_confirmed;
        let verdict = scenario
            .steps
            .iter()
            .find(|step| step.step_id == expected_step)
            .map(|step| step.status);
        let status = match (trusted, verdict, oracle_ok) {
            (true, Some(OutcomeStatus::Passed), true)
                if scenario.aggregate_status == crate::types::AggregateStatus::Passed =>
            {
                OutcomeStatus::Passed
            }
            (true, Some(OutcomeStatus::Failed | OutcomeStatus::Passed), _) => OutcomeStatus::Failed,
            _ => OutcomeStatus::Blocked,
        };
        let datum =
            json!({"fixture_run": owned.run_id, "independent": independent, "replay": scenario});
        let path = format!("{}/evidence.json", scenario.run_id);
        let dir = home()?.join(&scenario.run_id);
        fs::create_dir(&dir).map_err(|e| e.to_string())?;
        let bytes = serde_json::to_vec_pretty(&datum).map_err(|e| e.to_string())?;
        crate::cli::write_atomic_bytes(&dir.join("evidence.json"), &bytes)?;
        Ok::<_, String>(CaseRecord {
            schema_version: 1,
            case_id: case.into(),
            case_revision: 1,
            rule: rule.into(),
            rule_hash: None,
            target: "web-fixture".into(),
            build,
            run_id: scenario.run_id,
            transaction: format!("{}:{}", owned.run_id, expected_step),
            variation: mode.unwrap_or("baseline").into(),
            seeded: matches!(mode, Some("wrong_identity" | "search_error_hidden")),
            status,
            expected,
            actual: datum,
            artifact: format!(".qa-data/qa-checks/{path}"),
            artifact_sha256: invoice::sha256(&bytes),
        })
    })();
    let stopped = runtime::execute_dev_command(runtime::DevCommand::Stop {
        run_id: Some(owned.run_id.clone()),
    })
    .map_err(|(_, e)| e)
    .and_then(|raw| serde_json::from_str::<runtime::RunState>(&raw).map_err(|e| e.to_string()));
    let mut report = result?;
    if !stopped?.cleanup_confirmed {
        report.status = OutcomeStatus::Blocked;
    }
    save(&report, &report.run_id)?;
    Ok(report)
}

fn save(report: &CaseRecord, file: &str) -> Result<(), String> {
    runtime::validate_run_id(file)?;
    let bytes = serde_json::to_vec_pretty(report).map_err(|e| e.to_string())?;
    crate::write_atomic(&home()?.join(format!("{file}.json")), &bytes)
}

pub fn approved_revision(case: &str) -> Result<String, String> {
    let id = match case {
        "D01" => {
            return qa_catalog::approved_order_rule()
                .map(|review| format!("ORD-01@{}", review.rule.version));
        }
        "D02" => "AUTH-01",
        "D03" => "SEARCH-01",
        _ => return Err("registered workflow checks are D01, D02, and D03".into()),
    };
    let rule = qa_catalog::active_rule(qa_catalog::DEFAULT_WORKSPACE, id)?;
    if !rule.cases.iter().any(|registered| registered == case) {
        return Err("This approved rule revision has no executable case.".into());
    }
    Ok(format!("{id}@{}", rule.revision))
}

pub fn execute(case: &str) -> Result<Vec<CaseRecord>, String> {
    execute_scoped(case, None)
}

pub(crate) const ORDER_VARIATIONS: [&str; 5] = [
    "below_threshold",
    "threshold",
    "same_operation_retry",
    "department_difference",
    "wrong_durable_total",
];

pub(crate) fn execute_bound_order(
    rule_hash: &str,
    build: &str,
    fixture: &str,
) -> Result<Vec<CaseRecord>, String> {
    execute_scoped("D01", Some((rule_hash, build, fixture)))
}

fn execute_scoped(
    case: &str,
    bindings: Option<(&str, &str, &str)>,
) -> Result<Vec<CaseRecord>, String> {
    let order_rule = (case == "D01")
        .then(qa_catalog::approved_order_rule)
        .transpose()?;
    let revision = if let Some(review) = &order_rule {
        format!("ORD-01@{}", review.rule.version)
    } else {
        approved_revision(case)?
    };
    match case {
        "D01" => {
            let review = order_rule.ok_or("Typed order rule is required.")?;
            if let Some((hash, build, fixture)) = bindings
                && (review.rule_hash != hash
                    || tauri::order_build()? != build
                    || tauri::order_fixture_hash()? != fixture)
            {
                return Err("The bound rule, build, or fixture changed before execution.".into());
            }
            let observations = tauri::run_order_observations(&review.rule)?;
            if let Some((_, build, _)) = bindings
                && observations.build != build
            {
                return Err("The observed build did not match the bound build.".into());
            }
            if qa_catalog::approved_order_rule()?.rule_hash != review.rule_hash {
                return Err("The approved order rule changed during the run.".into());
            }
            let mut records = Vec::new();
            for (i, check) in observations.checks.iter().enumerate() {
                let seeded = i + 1 == observations.checks.len();
                let record = CaseRecord {
                    schema_version: 1,
                    case_id: case.into(),
                    case_revision: 1,
                    rule: revision.clone(),
                    rule_hash: Some(review.rule_hash.clone()),
                    target: "tauri-fixture".into(),
                    build: observations.build.clone(),
                    run_id: observations.run_id.clone(),
                    transaction: check
                        .operation_id
                        .clone()
                        .unwrap_or_else(|| check.order_id.clone()),
                    variation: ORDER_VARIATIONS[i].into(),
                    seeded,
                    status: match (
                        observations.cleanup_confirmed,
                        check.matches,
                        check.comparison.verdict,
                    ) {
                        (true, true, crate::rules::Verdict::Verified) => OutcomeStatus::Passed,
                        (
                            true,
                            false,
                            crate::rules::Verdict::Verified | crate::rules::Verdict::Failed,
                        ) => OutcomeStatus::Failed,
                        _ => OutcomeStatus::Blocked,
                    },
                    expected: json!({"total_minor": check.expected_total_minor, "order_count": check.expected_order_count}),
                    actual: serde_json::to_value(check).map_err(|e| e.to_string())?,
                    artifact: format!(
                        ".qa-data/tauri/{}/order-check-{}.json",
                        observations.run_id,
                        i + 1
                    ),
                    artifact_sha256: check.artifact_sha256.clone(),
                };
                save(&record, &format!("{}-{i}", record.run_id))?;
                records.push(record);
            }
            Ok(records)
        }
        "D02" => [None, Some("wrong_identity")]
            .into_iter()
            .map(|m| web_case(case, &revision, m))
            .collect(),
        "D03" => [None, Some("search_error"), Some("search_error_hidden")]
            .into_iter()
            .map(|m| web_case(case, &revision, m))
            .collect(),
        _ => Err("registered workflow checks are D01, D02, and D03".into()),
    }
}

pub fn history() -> Result<Vec<CaseRecord>, String> {
    let home = home()?;
    let mut paths: Vec<_> = fs::read_dir(&home)
        .map_err(|e| e.to_string())?
        .take(10_000)
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "json")
        })
        .collect();
    paths.sort_unstable_by(|a, b| b.cmp(a));
    Ok(paths
        .into_iter()
        .take(500)
        .filter_map(|path| {
            let bytes = crate::invoice::read_limited(&path, 2 * 1024 * 1024).ok()?;
            let report: CaseRecord = serde_json::from_slice(&bytes).ok()?;
            Some(report)
        })
        .collect())
}
