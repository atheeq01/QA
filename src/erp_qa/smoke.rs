use super::*;

pub(crate) fn dashboard_smoke(prompt: &str) -> bool {
    let lower = prompt
        .trim()
        .trim_end_matches(['?', '.', '!'])
        .to_ascii_lowercase();
    let words = lower.split_whitespace().collect::<Vec<_>>();
    let Some((verb, target)) = words.split_first() else {
        return false;
    };
    matches!(*verb, "test" | "check" | "verify" | "is" | "run")
        && target.iter().any(|word| {
            matches!(
                *word,
                "this" | "app" | "application" | "dashboard" | "smoke"
            )
        })
        && target.iter().all(|word| {
            matches!(
                *word,
                "this"
                    | "the"
                    | "my"
                    | "in"
                    | "is"
                    | "working"
                    | "or"
                    | "not"
                    | "app"
                    | "application"
                    | "dashboard"
                    | "smoke"
                    | "test"
                    | "operational"
                    | "admin"
                    | "selected"
                    | "erp"
                    | "and"
                    | "backend"
                    | "ui"
                    | "if"
                    | "it"
                    | "works"
            )
        })
}

pub(super) fn dashboard(
    ui: &mut Ui<'_>,
    evidence: &Path,
    results: &mut Vec<Value>,
    artifacts: &mut Vec<PathBuf>,
) -> Result<(), String> {
    ui.progress
        .phase("Checking dashboard data and View All Orders")?;
    let settled = ui.wait(
        "document.body.innerText.includes('No recent orders found.') || document.body.innerText.includes('Dashboard data could not be loaded')",
    );
    ui.progress.check()?;
    let loaded = settled.is_ok() && ui.eval(r#"(() => {
        const text = document.body.innerText.replace(/\s+/g, ' ');
        return location.pathname === '/dashboard' && !text.includes('Dashboard data could not be loaded')
            && ['Operational Dashboard', 'Overview & Daily Activity', 'Recent Order Ledger',
                'No recent orders found.'].every(label => text.includes(label));
    })()"#)? == true;
    ui.capture(evidence, "dashboard-data", artifacts)?;
    results.push(case(
        "Load the Admin dashboard",
        if loaded { "passed" } else { "failed" },
        if loaded {
            "Dashboard headings and the empty ledger appeared for the fresh catalog."
        } else {
            "Expected the dashboard headings and an empty ledger after loading. See dashboard-data."
        },
    ));
    let started = crate::dynamic_runner::epoch_millis();
    let clicked = ui.click("button", Some("View All Orders")).is_ok();
    let arrived = clicked && ui.wait("location.pathname === '/orders' && [...document.querySelectorAll('h2')].some(h => h.getClientRects().length && h.innerText.trim() === 'Customer Orders')").is_ok();
    ui.progress.check()?;
    let route = ui.eval("location.pathname")?;
    ui.capture(evidence, "dashboard-view-all-orders", artifacts)?;
    let mut check = case(
        "Open View All Orders",
        if arrived { "passed" } else { "failed" },
        &format!(
            "Click dispatched = {clicked}. Expected /orders with Customer Orders. Observed {route}, destination verified = {arrived}."
        ),
    );
    check["target_control"] = json!("View All Orders");
    check["expected_route"] = json!("/orders");
    check["observed_route"] = route;
    results.push(check);
    crate::dynamic_runner::save_action_trace(
        evidence,
        &[json!({
            "id":"dashboard-orders", "operation":"click_button", "target":"View All Orders",
            "route_at_turn_start":"/dashboard", "started_epoch_ms": started,
            "finished_epoch_ms":crate::dynamic_runner::epoch_millis(),
            "status":if arrived {"completed"} else {"failed"}
        })],
        results,
    );
    Ok(())
}

pub(super) fn filter_order(
    ui: &mut Ui<'_>,
    db: &str,
    evidence: &Path,
    results: &mut Vec<Value>,
    artifacts: &mut Vec<PathBuf>,
) -> Result<(), String> {
    let number = sql(
        db,
        "SELECT OrderNumber FROM dbo.Orders WHERE CustomerName=N'QA Backend Customer'",
    )?;
    if number.is_empty() {
        results.push(case(
            "Filter recent orders",
            "failed",
            "The synthetic order was missing from LocalDB.",
        ));
        return Ok(());
    }
    let visible = format!(
        "document.querySelector('tbody')?.innerText.includes({}) === true",
        json!(number)
    );
    let filter = "input[placeholder='Filter recent orders...']";
    let outcome = (|| {
        ui.click("a[href='/dashboard']", None)?;
        ui.wait(&format!(
            "location.pathname === '/dashboard' && ({visible})"
        ))?;
        ui.field(filter, "qa-no-such-order")?;
        ui.wait(&format!(
            "!({visible}) && document.body.innerText.includes('Try adjusting your search terms')"
        ))?;
        ui.field(filter, &number)?;
        ui.wait(&visible)
    })();
    ui.progress.check()?;
    ui.capture(evidence, "dashboard-filter", artifacts)?;
    results.push(match outcome {
        Ok(()) => case(
            "Filter recent orders",
            "passed",
            "A nonmatching filter hid the order and its LocalDB order number restored it.",
        ),
        Err(error) => case("Filter recent orders", "failed", &error),
    });
    Ok(())
}

pub(super) fn backend_reads(
    ui: &mut Ui<'_>,
    db: &str,
    results: &mut Vec<Value>,
) -> Result<(), String> {
    ui.progress
        .phase("Comparing authenticated backend reads with LocalDB")?;
    for (tool, key, query) in [
        (
            "get_inventory",
            "inventory",
            "SELECT COUNT(*) FROM dbo.Inventory WHERE IsActive=1",
        ),
        ("get_orders", "orders", "SELECT COUNT(*) FROM dbo.Orders"),
    ] {
        let expected = sql(db, query)?
            .parse::<usize>()
            .map_err(|e| e.to_string())?;
        let response = ui.call_authenticated_mcp(tool, json!({}))?;
        let rows = response
            .as_array()
            .or_else(|| response[key].as_array())
            .or_else(|| response["items"].as_array());
        let count = rows.map(Vec::len);
        let ok = response["success"] != false && count == Some(expected);
        let actual = count.map_or_else(|| "invalid response".into(), |n| n.to_string());
        let mut check = case(
            &format!("Compare {tool} with LocalDB"),
            if ok { "passed" } else { "failed" },
            &format!("LocalDB expected {expected} rows. Authenticated {tool} returned {actual}."),
        );
        check["kind"] = json!("backend_mcp");
        results.push(check);
    }
    Ok(())
}

#[test]
fn smoke_scope_preserves_specific_requests() {
    assert!(dashboard_smoke("test this working or not in this"));
    assert!(dashboard_smoke("Is the dashboard working?"));
    for request in [
        "test this login",
        "test this button",
        "do not run this",
        "test this RUST-1",
        "test dashboard as Sales",
    ] {
        assert!(!dashboard_smoke(request));
    }
}

#[test]
#[ignore = "requires configured ERP and disposable LocalDB"]
fn dashboard_chat_smoke() -> Result<(), String> {
    let path = crate::ai::repo_dotenv_value("QA_ERP_TEST_PROJECT").ok_or("Missing ERP project")?;
    let workspace = crate::workspace::register(Path::new(&path))?;
    let request = serde_json::from_value(
        json!({"workspace_id":workspace.id,"prompt":"test this working or not in this"}),
    )
    .unwrap();
    let output =
        serde_json::to_value(crate::qa_workflow::run(request, &RunProgress::default())?).unwrap();
    eprintln!("Evidence {}", output["directory"]);
    let step = output["steps"].as_array().unwrap().last().unwrap();
    eprintln!("{}", step["checks"]);
    assert_eq!(step["status"], "passed", "{}", step["summary"]);
    assert_eq!(output["verdict"], "Passed");
    Ok(())
}
