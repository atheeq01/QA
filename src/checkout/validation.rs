use super::{
    Assets,
    handler::read_receipt,
    oracle::oracle,
    pricing::{Cart, Mutation, Quote},
    run_dir,
};
use crate::{
    browser::{
        OwnedBrowser,
        act::{ActionStatus, InputSource, SecretStore, WaitPredicate, WebAction},
        dom::FindQuery,
    },
    business_oracle::loopback_get_json_path,
    invoice::sha256,
    rules::Verdict,
    sec_api::{self, HttpMethod, LoopbackHttpRequest},
    test_plan::{
        Action, Draft, TestStep,
        execution::{ExecutionAudit, ReviewedPlan, StepObservation},
    },
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    path::Path,
    time::{Duration, Instant},
};

const TIMEOUT: Duration = Duration::from_secs(6);
pub(super) const CART: Cart = Cart {
    subtotal_minor: 12_000,
    quantity: 10,
    member: true,
    coupon: true,
    express: false,
    zone: 1,
};

#[derive(Debug, Serialize)]
pub struct CheckoutEvidence {
    pub verdict: Verdict,
    pub artifact_sha256: String,
    pub expected_total_minor: i64,
    pub observed_ui_total_minor: i64,
    pub observed_http_total_minor: i64,
    pub observed_sqlite_total_minor: i64,
    pub screenshot_sha256: String,
    pub observations_sha256: String,
    pub evidence_directory: String,
    pub elapsed_ms: u128,
}

#[derive(Deserialize)]
struct Build {
    artifact_sha256: String,
}

pub fn live_verify() -> Result<CheckoutEvidence, String> {
    verify(None)
}

#[derive(Debug, Serialize)]
pub struct ReliabilityReport {
    pub trials: usize,
    pub matched_verdicts: usize,
    pub matches_threshold: bool,
    pub verdict_mismatches: Vec<usize>,
    pub infrastructure_failures: Vec<(usize, String)>,
    pub elapsed_ms: u128,
}

pub fn repeat() -> ReliabilityReport {
    let started = Instant::now();
    let trials = 20;
    let mut matched_verdicts = 0;
    let mut verdict_mismatches = Vec::new();
    let mut infrastructure_failures = Vec::new();
    for trial in 1..=trials {
        let (mutation, expected) = if trial % 2 == 0 {
            (Some(Mutation::TotalIgnoresDiscount), Verdict::Failed)
        } else {
            (None, Verdict::Verified)
        };
        match verify(mutation) {
            Ok(evidence) if evidence.verdict == expected => matched_verdicts += 1,
            Ok(_) => verdict_mismatches.push(trial),
            Err(error) => infrastructure_failures.push((trial, error)),
        }
    }
    ReliabilityReport {
        trials,
        matched_verdicts,
        matches_threshold: matched_verdicts * 100 >= trials * 95,
        verdict_mismatches,
        infrastructure_failures,
        elapsed_ms: started.elapsed().as_millis(),
    }
}

fn verify(mutation: Option<Mutation>) -> Result<CheckoutEvidence, String> {
    verify_assets(Assets::load()?, mutation)
}

pub(super) fn verify_assets(
    assets: Assets,
    mutation: Option<Mutation>,
) -> Result<CheckoutEvidence, String> {
    let expected_digest = mutation.map_or_else(
        || assets.digest.clone(),
        |mutation| sha256(format!("{}:{}", assets.digest, mutation.id()).as_bytes()),
    );
    let folder = run_dir()?;
    let database = folder.join("checkout.sqlite");
    let server = assets.launch(&database, mutation)?;
    let target = Target::new(server.port(), &database, &folder, &expected_digest)?;
    let mut browser = target.browser()?;
    submit(&mut browser)?;
    let evidence = target.observe(&mut browser)?;
    target.finish(browser, &evidence)?;
    server.stop();
    Ok(evidence)
}

pub(super) fn observed_artifact(port: u16) -> Result<String, String> {
    let build: Build = loopback_get_json_path(port, "/__qa/build")?;
    Ok(build.artifact_sha256)
}

struct Target<'a> {
    artifact_sha256: &'a str,
    origin: String,
    database: &'a Path,
    folder: &'a Path,
    started: Instant,
}

impl<'a> Target<'a> {
    fn new(
        port: u16,
        database: &'a Path,
        folder: &'a Path,
        expected: &'a str,
    ) -> Result<Self, String> {
        if observed_artifact(port)? != expected {
            return Err("Checkout endpoint identity differs from the owned artifact.".into());
        }
        Ok(Self {
            artifact_sha256: expected,
            origin: format!("http://127.0.0.1:{port}/"),
            database,
            folder,
            started: Instant::now(),
        })
    }

    fn browser(&self) -> Result<OwnedBrowser, String> {
        let mut browser = OwnedBrowser::launch(&self.folder.join("browser"), TIMEOUT)?;
        browser
            .attach_and_verify_fixture(&self.origin, TIMEOUT)
            .map_err(|error| format!("{error:?}"))?;
        Ok(browser)
    }

    fn observe(&self, browser: &mut OwnedBrowser) -> Result<CheckoutEvidence, String> {
        wait(
            browser,
            WaitPredicate::Visible {
                locator: locator("total-minor"),
            },
        )?;
        let (ui, screenshot_sha256) = capture(browser, self.folder)?;
        let http = api_receipt(&self.origin)?;
        let sqlite = read_receipt(self.database)?;
        let expected = oracle(&CART)?;
        let observations = serde_json::to_vec_pretty(&json!({
            "artifact_sha256": self.artifact_sha256, "expected": expected, "ui": ui,
            "http": http, "sqlite": sqlite,
        }))
        .map_err(|error| error.to_string())?;
        crate::cli::write_atomic_bytes(&self.folder.join("observations.json"), &observations)?;
        let verdict = if expected == http && expected == sqlite && expected == ui {
            Verdict::Verified
        } else {
            Verdict::Failed
        };
        Ok(CheckoutEvidence {
            verdict,
            artifact_sha256: self.artifact_sha256.into(),
            expected_total_minor: expected.total_minor,
            observed_ui_total_minor: ui.total_minor,
            observed_http_total_minor: http.total_minor,
            observed_sqlite_total_minor: sqlite.total_minor,
            screenshot_sha256,
            observations_sha256: sha256(&observations),
            evidence_directory: self.folder.to_string_lossy().into_owned(),
            elapsed_ms: self.started.elapsed().as_millis(),
        })
    }

    fn finish(&self, browser: OwnedBrowser, evidence: &CheckoutEvidence) -> Result<(), String> {
        if !browser.close().is_complete() {
            return Err("Checkout browser cleanup could not be confirmed.".into());
        }
        let bytes = serde_json::to_vec_pretty(evidence).map_err(|error| error.to_string())?;
        crate::cli::write_atomic_bytes(&self.folder.join("evidence.json"), &bytes)
    }
}

pub(super) fn verify_plan(
    port: u16,
    database: &Path,
    folder: &Path,
    digest: &str,
    reviewed: &ReviewedPlan,
    draft: &Draft,
) -> Result<(CheckoutEvidence, ExecutionAudit), String> {
    let target = Target::new(port, database, folder, digest)?;
    let mut browser = target.browser()?;
    let mut evidence = None;
    let mut secrets = SecretStore::default();
    secrets.insert("checkout.access", "training-only");
    let audit = reviewed.execute(draft, Instant::now() + Duration::from_secs(100), |step| {
        if matches!(&step.action, Action::RuleEvaluate { .. }) {
            let observed = target.observe(&mut browser)?;
            let verdict = observed.verdict;
            evidence = Some(observed);
            Ok(StepObservation::Oracle(verdict))
        } else {
            play_step(&mut browser, &secrets, draft, step)?;
            Ok(StepObservation::Observed)
        }
    })?;
    let evidence = evidence.ok_or("Approved plan did not collect required observations.")?;
    target.finish(browser, &evidence)?;
    Ok((evidence, audit))
}

fn play_step(
    browser: &mut OwnedBrowser,
    secrets: &SecretStore,
    draft: &Draft,
    step: &TestStep,
) -> Result<(), String> {
    let label = || {
        draft
            .discovery
            .iter()
            .find(|node| {
                node.evidence_id == step.evidence_node_id
                    && node.kind == crate::source_graph::knowledge::NodeKind::Screen
            })
            .map(|node| node.label.as_str())
            .ok_or("The reviewed step has no current checkout control.")
    };
    let find = |reference: &str| {
        if reference != step.evidence_node_id {
            return Err("The checkout step referenced a different graph node.");
        }
        label().map(locator)
    };
    match &step.action {
        Action::UiInspect { target } if target == &step.evidence_node_id => {
            let inventory = browser
                .inspect_dom_inventory(TIMEOUT)
                .map_err(|err| format!("{err:?}"))?;
            if inventory.truncated {
                return Err("The required checkout inventory was truncated.".into());
            }
            Ok(())
        }
        Action::UiFind { target } => wait(
            browser,
            WaitPredicate::Visible {
                locator: find(target)?,
            },
        ),
        Action::UiClick { target } => {
            let locator = find(target)?;
            wait(
                browser,
                WaitPredicate::Enabled {
                    locator: locator.clone(),
                },
            )?;
            perform(browser, secrets, WebAction::Click { locator })
        }
        Action::UiFill {
            target,
            input_alias,
        } if label()? == input_alias => {
            perform(browser, secrets, bound_input(input_alias, find(target)?)?)
        }
        _ => Err("No checkout adapter is registered for the reviewed operation.".into()),
    }
}

fn bound_input(alias: &str, locator: FindQuery) -> Result<WebAction, String> {
    let input = match alias {
        "member-alias" => InputSource::Literal("checkout-guest".into()),
        "access-code" => InputSource::SecretRef("checkout.access".into()),
        "subtotal-minor" => InputSource::Literal(CART.subtotal_minor.to_string()),
        "quantity" => InputSource::Literal(CART.quantity.to_string()),
        "zone" => InputSource::Literal(CART.zone.to_string()),
        "member" | "coupon" | "express" => {
            return Ok(WebAction::SetChecked {
                locator,
                checked: match alias {
                    "member" => CART.member,
                    "coupon" => CART.coupon,
                    _ => CART.express,
                },
            });
        }
        _ => return Err("The fixture has no bound input for this reviewed alias.".into()),
    };
    Ok(WebAction::Fill { locator, input })
}

fn locator(test_id: &str) -> FindQuery {
    FindQuery::TestId {
        test_id: test_id.into(),
    }
}

fn perform(
    browser: &mut OwnedBrowser,
    secrets: &SecretStore,
    action: WebAction,
) -> Result<(), String> {
    let result = browser.perform_action(
        &action,
        Some(browser.observation_revision()),
        secrets,
        TIMEOUT,
    );
    if result.status != ActionStatus::Performed {
        return Err(format!(
            "Checkout action blocked with {:?}: {:?}",
            result.status, result.detail
        ));
    }
    Ok(())
}

fn wait(browser: &mut OwnedBrowser, predicate: WaitPredicate) -> Result<(), String> {
    let status = browser.wait_for_predicate(&predicate, TIMEOUT);
    if status.matched {
        Ok(())
    } else {
        Err(format!(
            "Checkout UI did not reach {predicate:?}: {:?}",
            status.error,
        ))
    }
}

fn submit(browser: &mut OwnedBrowser) -> Result<(), String> {
    let mut secrets = SecretStore::default();
    secrets.insert("checkout.access", "training-only");
    let fill = |test_id, input| WebAction::Fill {
        locator: locator(test_id),
        input,
    };
    let literal = |input: &str| InputSource::Literal(input.into());
    perform(
        browser,
        &secrets,
        fill("member-alias", literal("checkout-guest")),
    )?;
    perform(
        browser,
        &secrets,
        fill(
            "access-code",
            InputSource::SecretRef("checkout.access".into()),
        ),
    )?;
    perform(
        browser,
        &secrets,
        WebAction::Click {
            locator: locator("enter-workshop"),
        },
    )?;
    wait(
        browser,
        WaitPredicate::Enabled {
            locator: locator("calculate-quote"),
        },
    )?;
    for (field, value) in [
        ("subtotal-minor", CART.subtotal_minor.to_string()),
        ("quantity", CART.quantity.to_string()),
        ("zone", CART.zone.to_string()),
    ] {
        perform(browser, &secrets, fill(field, literal(&value)))?;
    }
    for (field, checked) in [
        ("member", CART.member),
        ("coupon", CART.coupon),
        ("express", CART.express),
    ] {
        perform(
            browser,
            &secrets,
            WebAction::SetChecked {
                locator: locator(field),
                checked,
            },
        )?;
    }
    perform(
        browser,
        &secrets,
        WebAction::Click {
            locator: locator("calculate-quote"),
        },
    )?;
    wait(
        browser,
        WaitPredicate::Visible {
            locator: locator("total-minor"),
        },
    )
}

fn capture(browser: &mut OwnedBrowser, folder: &Path) -> Result<(Quote, String), String> {
    let cdp = browser.cdp_mut().map_err(|error| format!("{error:?}"))?;
    let deadline = Instant::now() + TIMEOUT;
    let response = cdp.send_command("Runtime.evaluate", json!({
        "expression": r"(() => {const q = {}; for (const field of ['discount','shipping','tax','total']) {const rows = document.querySelectorAll('[data-testid='+field+'-minor]'); if(rows.length!==1||!/^[0-9]+$/.test(rows[0].textContent.trim())) return null; q[field+'_minor']=Number(rows[0].textContent.trim());} return q;})()",
        "returnByValue": true
    }), deadline)?;
    let quote = serde_json::from_value(
        response
            .pointer("/result/value")
            .cloned()
            .unwrap_or_default(),
    )
    .map_err(|_| "The required CDP quote values are missing.")?;
    let image = cdp.send_command(
        "Page.captureScreenshot",
        json!({"format":"png","fromSurface":true}),
        deadline,
    )?;
    let data = image
        .get("data")
        .and_then(serde_json::Value::as_str)
        .filter(|data| !data.is_empty() && data.len() < 2 * 1024 * 1024)
        .ok_or("The checkout screenshot is missing or over its size bound.")?;
    let raw = STANDARD.decode(data).map_err(|error| error.to_string())?;
    if !raw.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err("The checkout screenshot did not contain a PNG.".into());
    }
    crate::cli::write_atomic_bytes(&folder.join("checkout.png"), &raw)?;
    Ok((quote, sha256(&raw)))
}

fn api_receipt(origin: &str) -> Result<Quote, String> {
    let base = sec_api::parse_loopback_base_url(origin)?;
    let access = sec_api::send_loopback_request(&LoopbackHttpRequest {
        method: HttpMethod::Post,
        target: sec_api::resolve_loopback_target(&base, "/api/access")?,
        headers: vec![("Content-Type".into(), "application/json".into())],
        body: br#"{"alias":"checkout-guest","code":"training-only"}"#.to_vec(),
        timeout_ms: 1_000,
    })?;
    let cookie = access
        .header("Set-Cookie")
        .and_then(|value| value.split(';').next())
        .filter(|value| access.status == 200 && value.starts_with("qa_session="))
        .ok_or("Checkout did not emit the expected fixture session.")?;
    let receipt = sec_api::send_loopback_request(&LoopbackHttpRequest {
        method: HttpMethod::Get,
        target: sec_api::resolve_loopback_target(&base, "/api/receipt")?,
        headers: vec![("Cookie".into(), cookie.into())],
        body: vec![],
        timeout_ms: 1_000,
    })?;
    if receipt.status != 200 || receipt.truncated {
        return Err("Checkout HTTP receipt could not be verified.".into());
    }
    serde_json::from_slice(&receipt.body).map_err(|error| error.to_string())
}

#[test]
#[ignore = "requires the built React bundle and an interactive Windows browser session"]
fn live_checkout_correct_and_wrong_business_total() {
    let good = live_verify().unwrap();
    assert_eq!(good.verdict, Verdict::Verified);
    let bad = verify(Some(Mutation::TotalIgnoresDiscount)).unwrap();
    assert_eq!(bad.verdict, Verdict::Failed);
    assert_ne!(bad.observed_sqlite_total_minor, bad.expected_total_minor);
}
