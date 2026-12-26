//! Bounded SPIL Mini ERP QA against a disposable LocalDB catalog and staged app bundle.
#![allow(dead_code)]
use crate::{browser, run_progress::RunProgress, runtime};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    fs,
    net::TcpListener,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const ORIGIN: &str = "http://tauri.localhost/";
const USER: &str = "forge-qa-admin";
const CHAT_INPUT: &str = "textarea[placeholder^='Enter command']";
mod read_chat;
mod smoke;
pub(crate) use smoke::dashboard_smoke;

pub(crate) fn configured(root: &Path) -> bool {
    cfg!(windows)
        && std::env::var_os("QA_ERP_TEST_PROJECT")
            .or_else(|| crate::ai::repo_dotenv_value("QA_ERP_TEST_PROJECT").map(Into::into))
            .and_then(|path| fs::canonicalize(path).ok())
            .as_deref()
            == Some(root)
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
pub(crate) struct ErpRunOptions {
    #[serde(default)]
    pub intent: String,
    #[serde(default = "default_true")]
    pub run_ui: bool,
    #[serde(default)]
    pub run_backend_mcp: bool,
    #[serde(default = "default_true")]
    pub scan_backend_logs: bool,
    #[serde(default)]
    pub history_context: String,
    #[serde(default)]
    pub qa_brief: String,
}

impl Default for ErpRunOptions {
    fn default() -> Self {
        Self {
            intent: "auto".into(),
            run_ui: true,
            run_backend_mcp: false,
            scan_backend_logs: true,
            history_context: String::new(),
            qa_brief: String::new(),
        }
    }
}

fn mentions_chat_order(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    if [
        "without creating",
        "do not create",
        "don't create",
        "refuse",
        "reject",
        "cancel order",
        "cannot order",
        "can't order",
    ]
    .iter()
    .any(|phrase| lower.contains(phrase))
    {
        return false;
    }
    if lower.contains("in order to") {
        return lower.contains("create order")
            || lower.contains("make order")
            || lower.contains("place order")
            || lower.contains("do the order");
    }
    lower
        .split(|ch: char| !ch.is_alphanumeric())
        .any(|word| matches!(word, "order" | "orders" | "ordering" | "purchase" | "buy"))
}

pub(crate) fn run(
    root: &Path,
    prompt: &str,
    inventory_grounded: bool,
    options: ErpRunOptions,
    progress: &RunProgress,
) -> Result<Value, String> {
    let started = std::time::Instant::now();
    crate::studio_log::log(
        "WORKER:erp_qa",
        format!(
            "start root={} intent={} run_ui={} run_backend_mcp={} scan_backend_logs={}",
            root.display(),
            options.intent,
            options.run_ui,
            options.run_backend_mcp,
            options.scan_backend_logs
        ),
    );
    if !configured(root) {
        return Err("Configure QA_ERP_TEST_PROJECT to this reviewed SPIL Mini ERP checkout to enable its isolated runtime profile.".into());
    }
    let combined_prompt = if options.history_context.trim().is_empty() {
        prompt.to_string()
    } else {
        format!("{prompt} {}", options.history_context)
    };
    let lower = prompt.to_ascii_lowercase();
    let combined_lower = combined_prompt.to_ascii_lowercase();
    let conversation = matches!(options.intent.as_str(), "chat_order" | "chat_inventory")
        || crate::qa_workflow::requests_conversation(&combined_prompt);
    let chat_order = options.intent == "chat_order"
        || (conversation
            && options.intent != "chat_inventory"
            && mentions_chat_order(&combined_lower));
    let dynamic_scenario = matches!(options.intent.as_str(), "dynamic_scenario" | "auto" | "");
    let smoke = dynamic_scenario && dashboard_smoke(prompt);
    if !smoke
        && (dynamic_scenario || (conversation && !chat_order))
        && progress.navigation_expectations().is_empty()
    {
        progress.check()?;
        crate::workspace::check_qa_model_ready(progress)?;
    }
    let read_plan = if !dynamic_scenario && conversation && !chat_order {
        Some(read_chat::plan(
            &combined_prompt,
            inventory_grounded,
            progress,
        )?)
    } else {
        None
    };
    let profile = root.join("frontend/src-tauri");
    let manifest: Value = serde_json::from_slice(
        &fs::read(profile.join("tauri.conf.json")).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    if manifest["identifier"] != "com.spil.minierp" {
        return Err("The enabled runtime profile requires the SPIL Mini ERP bundle.".into());
    }
    let area = runtime::resolve_qa_data_subdir("visual")?;
    fs::create_dir_all(&area).map_err(|e| e.to_string())?;
    if area.canonicalize().ok().as_ref() != Some(&area) {
        return Err("ERP evidence storage is redirected.".into());
    }
    let id = browser::next_browser_run_id();
    let evidence = area.join(format!("erp-{id}"));
    fs::create_dir(&evidence).map_err(|e| e.to_string())?;
    let stage = evidence.join("runtime");
    let bin = stage.join("bin");
    fs::create_dir_all(&bin).map_err(|e| e.to_string())?;
    let embedded_build = profile.join("target/debug/frontend-qa.exe");
    let app = if embedded_build.is_file() {
        embedded_build
    } else {
        profile.join("target/release/frontend.exe")
    };
    copy(&app, &stage.join("frontend.exe"), root)?;
    let bundle = profile.join("bin");
    for file in fs::read_dir(&bundle).map_err(|e| e.to_string())? {
        let file = file.map_err(|e| e.to_string())?;
        let name = file.file_name();
        let name = name.to_string_lossy();
        if name == "SpilMcpServer.exe"
            || name.ends_with(".dll")
            || name.ends_with(".deps.json")
            || name.ends_with(".runtimeconfig.json")
        {
            copy(&file.path(), &bin.join(file.file_name()), root)?;
        }
    }
    if !bin.join("SpilMcpServer.exe").is_file() {
        return Err("Build and stage SpilMcpServer before running ERP QA.".into());
    }

    let db = format!("QaForge_{}", id.replace('-', "_"));
    let connection = format!(
        r"Server=(localdb)\MSSQLLocalDB;Database={db};Integrated Security=true;Encrypt=false;TrustServerCertificate=true;Connect Timeout=5"
    );
    let absent = sql(
        "master",
        &format!("SELECT CASE WHEN DB_ID(N'{db}') IS NULL THEN 1 ELSE 0 END"),
    )?;
    if absent != "1" {
        return Err("The generated ERP test catalog already exists.".into());
    }
    let settings = json!({
        "ConnectionStrings": {"DefaultConnection": connection},
        "Logging": {
            "LogLevel": {
                "Default": "Information",
                "Microsoft.EntityFrameworkCore": "Warning"
            }
        }
    });
    fs::write(bin.join("appsettings.json"), settings.to_string()).map_err(|e| e.to_string())?;
    progress.phase("Launching the real ERP with a disposable LocalDB catalog")?;
    crate::studio_log::log(
        "WORKER:erp_qa",
        format!(
            "staging exe={} db={} logs={} / {}",
            stage.join("frontend.exe").display(),
            db,
            evidence.join("runtime-stdout.log").display(),
            evidence.join("runtime-stderr.log").display()
        ),
    );
    let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|e| e.to_string())?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let stdout_log = evidence.join("runtime-stdout.log");
    let stderr_log = evidence.join("runtime-stderr.log");
    let stdout_file = fs::File::create(&stdout_log).map_err(|e| e.to_string())?;
    let stderr_file = fs::File::create(&stderr_log).map_err(|e| e.to_string())?;
    let mut command = Command::new(stage.join("frontend.exe"));
    runtime::apply_sanitized_env(&mut command);
    let webview_profile = stage.join("webview");
    command
        .current_dir(&stage)
        .env("ConnectionStrings__DefaultConnection", connection)
        .env("WEBVIEW2_USER_DATA_FOLDER", &webview_profile)
        .env(
            "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
            format!("--remote-debugging-port={port} --remote-debugging-address=127.0.0.1"),
        )
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout_file))
        .stderr(Stdio::from(stderr_file));
    runtime::configure_detached_stdio_and_flags(&mut command);
    drop(listener);
    let mut child = command
        .spawn()
        .map_err(|e| format!("Could not start staged ERP: {e}"))?;
    drop(command);
    let pid = child.id();
    let Some(identity) = runtime::process_start_identity(pid) else {
        let _ = child.kill();
        let _ = child.wait();
        return Err("Could not verify the ERP process identity.".into());
    };

    let mut results = Vec::new();
    let mut artifacts = Vec::new();
    let all = options.intent == "full" || lower.contains("full") || lower.contains("all workflows");
    let print = all || lower.contains("print") || lower.contains("pdf");
    let order = options.intent == "orders_ui_and_backend"
        || print
        || (!conversation
            && ["order", "invoice", "stock", "inventory", "quantity"]
                .iter()
                .any(|word| lower.contains(word)));
    let mentions_backend_or_logs = lower.split(|ch: char| !ch.is_alphanumeric()).any(|w| {
        matches!(
            w,
            "backend" | "mcp" | "server" | "api" | "database" | "sql" | "log" | "logs"
        )
    });
    let run_backend_mcp = if dynamic_scenario {
        smoke || options.run_backend_mcp || mentions_backend_or_logs
    } else {
        options.run_backend_mcp
            || options.intent == "backend_mcp"
            || mentions_backend_or_logs
            || chat_order
            || (order && !lower.contains("login"))
    };
    let run_ui = options.run_ui || options.intent != "backend_mcp";
    let mut network_lab: Option<Value> = None;
    let mut console_issues: Option<Value> = None;
    let checked = (|| {
        let mut cdp = browser::attach_webview2_cdp(
            port,
            ORIGIN,
            "SPIL Mini ERP",
            Instant::now() + Duration::from_secs(20),
        )?;
        browser::enable_cdp_telemetry(&mut cdp, Instant::now() + Duration::from_secs(3));
        let mut ui = Ui {
            cdp: &mut cdp,
            progress,
            ipc_probes: Vec::new(),
        };
        let password = format!("ForgeTest!{id}");
        progress.phase("Setting up and checking login in the isolated ERP")?;
        ui.wait("location.pathname === '/setup' && !!document.querySelector('input[name=confirmPassword]')")?;
        ui.field("input[name=username]", USER)?;
        ui.field("input[name=password]", &password)?;
        ui.field("input[name=confirmPassword]", &password)?;
        ui.click("form button[type=submit]", None)?;
        ui.wait("location.pathname === '/dashboard' && [...document.querySelectorAll('button')].some(button => button.textContent.trim() === 'Logout' && !button.disabled && button.getClientRects().length)")?;
        if dynamic_scenario {
            let accounts = sql(
                &db,
                "SELECT COUNT(*) FROM dbo.Users WHERE Username=N'forge-qa-admin' AND IsActive=1",
            )?;
            if accounts != "1" {
                return Err(
                    "The synthetic admin account was not independently verified in LocalDB.".into(),
                );
            }
            ui.capture(&evidence, "admin-dashboard", &mut artifacts)?;
            let mut setup = case(
                "Initialize synthetic admin session",
                "passed",
                "Completed /setup as forge-qa-admin and verified 1 active Admin row in LocalDB.",
            );
            setup["kind"] = json!("supporting");
            results.push(setup);
            if smoke {
                smoke::dashboard(&mut ui, &evidence, &mut results, &mut artifacts)?;
            } else {
                run_dynamic_erp_scenario(
                    &mut ui,
                    &db,
                    &id,
                    USER,
                    &password,
                    prompt,
                    &options,
                    &evidence,
                    &mut results,
                    &mut artifacts,
                )?;
            }
        } else {
            ui.click("button", Some("Logout"))?;
            ui.wait(
                "location.pathname === '/login' && !!document.querySelector('input[name=password]')",
            )?;
            ui.wait("document.querySelector('form button[type=submit]')?.disabled === true && !document.querySelector('input[name=username]').value && !document.querySelector('input[name=password]').value")?;
            results.push(case(
                "Prevent submission with empty login fields",
                "passed",
                "The login control was disabled and the login page stayed open with both fields empty.",
            ));
            ui.capture(&evidence, "login-form", &mut artifacts)?;
            ui.field("input[name=username]", USER)?;
            ui.field("input[name=password]", "ForgeIntentionalMismatch!")?;
            ui.click("form button[type=submit]", None)?;
            ui.wait("location.pathname === '/login' && document.body.innerText.includes('Invalid username or password')")?;
            results.push(case("Reject invalid login", "passed", "The Sign In control submitted the form, the backend rejected the test password, and the login page stayed active."));
            ui.field("input[name=password]", &password)?;
            ui.click("form button[type=submit]", None)?;
            ui.wait(
                "location.pathname === '/dashboard' && !!document.querySelector('a[href=\"/orders\"]')",
            )?;
            let accounts = sql(
                &db,
                "SELECT COUNT(*) FROM dbo.Users WHERE Username=N'forge-qa-admin' AND IsActive=1",
            )?;
            if accounts != "1" {
                return Err(
                    "The synthetic login account was not independently verified in LocalDB.".into(),
                );
            }
            ui.capture(&evidence, "authenticated-dashboard", &mut artifacts)?;
            results.push(case("Sign in with the synthetic account", "passed", "The login button opened the authenticated dashboard. LocalDB confirmed one active test account."));
        }
        if let Some(probe) = read_plan {
            read_chat::execute(
                &mut ui,
                &db,
                &evidence,
                prompt,
                probe,
                &mut results,
                &mut artifacts,
            )?;
        } else if dynamic_scenario {
            // Executed interactively via run_dynamic_erp_scenario above.
        } else if chat_order && run_ui {
            check_chat_order(&mut ui, &db, &evidence, &mut results, &mut artifacts)?;
            if print {
                results.push(case(
                    "Print from the assistant",
                    "blocked",
                    "The assistant order workflow has no reviewed print step.",
                ));
            }
        } else if order && run_ui {
            progress.phase("Creating and finding a test order, then checking the stock change")?;
            sql(
                &db,
                "INSERT INTO dbo.Inventory (SKU, Name, QuantityAvailable, UnitPrice, IsActive) VALUES (N'QA-FORGE-01', N'QA Test Item', 10, 5.00, 1)",
            )?;
            let product = sql(
                &db,
                "SELECT Id FROM dbo.Inventory WHERE SKU=N'QA-FORGE-01' AND QuantityAvailable=10",
            )?;
            if product.parse::<u32>().ok().filter(|id| *id > 0).is_none() {
                return Err("The stock baseline of 10 was not recorded.".into());
            }
            ui.click("a[href='/orders']", None)?;
            ui.wait("location.pathname === '/orders' && [...document.querySelectorAll('button')].some(b => b.textContent.trim() === 'Create Order')")?;
            ui.click("button", Some("Create Order"))?;
            ui.wait("[...document.querySelectorAll('select option')].some(o => o.textContent.includes('QA-FORGE-01'))")?;
            ui.field("form select", &product)?;
            ui.field("input[placeholder=Qty]", "2")?;
            ui.capture(&evidence, "order-form", &mut artifacts)?;
            ui.click("form button[type=submit]", Some("Confirm & Place Order"))?;
            ui.wait("!document.querySelector('input[placeholder=Qty]') || !!document.querySelector('form span.leading-relaxed')")?;
            let error = ui.eval("document.querySelector('form span.leading-relaxed')?.textContent.trim().slice(0,500) ?? ''")?;
            if let Some(error) = error.as_str().filter(|value| !value.is_empty()) {
                ui.capture(&evidence, "order-submit-error", &mut artifacts)?;
                results.push(case("Submit the order through the app form", "failed", &format!("The app displayed: {}. Review the create_order arguments sent by Orders.jsx against the OrderTools.cs tool contract.", crate::ai::scrub_secret(error, None))));
                let untouched = sql(
                    &db,
                    "SELECT CASE WHEN (SELECT COUNT(*) FROM dbo.Orders)=0 AND (SELECT QuantityAvailable FROM dbo.Inventory WHERE SKU=N'QA-FORGE-01')=10 THEN 1 ELSE 0 END",
                )?;
                if untouched != "1" {
                    return Err("The failed UI submission wrote an order or changed stock.".into());
                }
                results.push(case(
                    "Check state after the rejected form submission",
                    "passed",
                    "LocalDB confirmed no order and the original 10 units after the UI error.",
                ));
                ui.click("form button", Some("Cancel"))?;
                let items = json!([{ "inventoryId": product.parse::<u32>().map_err(|e| e.to_string())?, "quantity": 2 }]).to_string();
                if !ui.create_order_with_complete_mcp_args(&items)? {
                    return Err("The separate ERP MCP create_order case with complete customer fields failed.".into());
                }
                results.push(case("Create the order via the ERP MCP", "passed", "The same authenticated ERP session created one order with the required synthetic customer name and phone. This isolates the form failure and provides a record for downstream cases."));
                ui.click("a[href='/inventory']", None)?;
                ui.wait("location.pathname === '/inventory'")?;
                ui.click("a[href='/orders']", None)?;
                ui.wait("location.pathname === '/orders'")?;
            }
            let number = sql(
                &db,
                "SELECT o.OrderNumber FROM dbo.Orders o JOIN dbo.OrderItems i ON i.OrderId=o.Id WHERE i.Quantity=2 AND o.TotalAmount=10.00",
            )?;
            if number.is_empty() {
                results.push(case(
                    "Verify the persisted order",
                    "failed",
                    "LocalDB contained no matching order for two units and a total of 10.00.",
                ));
                return Ok(());
            }
            let stock = sql(
                &db,
                "SELECT QuantityAvailable FROM dbo.Inventory WHERE SKU=N'QA-FORGE-01'",
            )?;
            if stock != "8" {
                return Err(format!(
                    "Expected stock to fall from 10 to 8. LocalDB returned {stock}."
                ));
            }
            results.push(case("Verify the stock decrement", "passed", "An independent LocalDB query measured 10 before the order and 8 after ordering 2 units."));
            if error.as_str().is_some_and(str::is_empty) {
                results.push(case(
                    "Submit the order through the app form",
                    "passed",
                    "The form closed, the matching order persisted, and its stock decrement was verified.",
                ));
            }
            let search = (|| {
                let has_order = format!(
                    "document.querySelector('tbody')?.innerText.includes({}) === true",
                    json!(number)
                );
                ui.wait(&has_order)?;
                ui.field("input[placeholder^='Search order']", "qa-no-such-order")?;
                ui.wait(&format!("!({has_order}) && document.body.innerText.includes('Try adjusting your search terms')"))?;
                ui.field("input[placeholder^='Search order']", &number)?;
                ui.wait(&has_order)
            })();
            ui.capture(&evidence, "order-search", &mut artifacts)?;
            match search {
                Ok(()) => results.push(case("Find the persisted order", "passed", "The Orders search hid a nonmatching query and found the persisted two-unit order by its identifier. LocalDB confirmed a total of 10.00.")),
                Err(_) => {
                    let text = ui.eval("document.querySelector('main')?.innerText.slice(0,1000) ?? ''")?;
                    let detail = crate::ai::scrub_secret(text.as_str().unwrap_or_default(), None);
                    let observed = if detail.contains("No customer orders recorded yet.") {
                        let direct = ui.call_authenticated_mcp("get_orders", json!({}));
                        let comparison = match direct {
                            Ok(response) if response["orders"].as_array().is_some_and(|orders| orders.iter().any(|order| order["orderNumber"] == number)) =>
                                " The independent authenticated get_orders result included the persisted identifier.",
                            Ok(response) if response["orders"].is_array() =>
                                " The independent authenticated get_orders result also omitted the identifier.",
                            _ => " The independent get_orders probe did not establish whether the backend returned the identifier.",
                        };
                        format!("The Orders page showed no records even though LocalDB contained the test order.{comparison}")
                    } else {
                        format!("The Orders page did not show the expected record. Visible text: {}", detail.split_whitespace().collect::<Vec<_>>().join(" "))
                    };
                    results.push(case("Find the persisted order", "failed", &observed));
                }
            }
            if print {
                let visible = ui.eval("[...document.querySelectorAll('a,button')].some(e => e.getClientRects().length && /\\b(print|pdf)\\b/i.test([e.textContent,e.title,e.ariaLabel].join(' ')))")?;
                let detail = if visible == true {
                    "A print-related control was visible. This profile has no reviewed print action or PDF oracle for it."
                } else {
                    "No visible Print or PDF control was found on the running Orders page. The print workflow needs an implemented or identified entry point."
                };
                results.push(case("Print the invoice", "blocked", detail));
            }
        } else if !run_backend_mcp
            && !dynamic_scenario
            && !["login", "log in", "sign in", "signin", "authenticat"]
                .iter()
                .any(|word| lower.contains(word))
        {
            results.push(case("Verify the requested action", "blocked", "This runtime profile covers login, order creation and search, and stock decrement. The requested control has no reviewed action and expected result in this profile."));
        }
        if run_backend_mcp && dynamic_scenario {
            if smoke && !lower.contains("dashboard") {
                check_backend_mcp(&mut ui, &db, &mut results)?;
                smoke::filter_order(&mut ui, &db, &evidence, &mut results, &mut artifacts)?;
            }
            if smoke || ui.eval("document.body.innerText.includes('forge-qa-admin') && document.body.innerText.includes('Logout')")? == true {
                smoke::backend_reads(&mut ui, &db, &mut results)?;
            } else {
                results.push(case(
                    "Verify backend reads",
                    "blocked",
                    "The synthetic Admin session could not be confirmed for the catalog comparison.",
                ));
            }
        } else if run_backend_mcp {
            check_backend_mcp(&mut ui, &db, &mut results)?;
        }
        if all {
            results.push(case("Verify remaining ERP modules", "blocked", "The runtime profile does not yet exercise user administration, operations, chat, or every inventory management action. See the source-backed draft cases for those modules."));
        }
        let (mut net, cons) = browser::collect_cdp_telemetry(ui.cdp, Duration::from_millis(150));
        crate::dynamic_runner::correlate_runtime_requests(&evidence, &mut net);
        net["ipc_probes"] = json!(ui.ipc_probes);
        if net["failed_requests"].as_u64().unwrap_or(0) > 0 {
            results.push(case(
                "Monitor browser network requests",
                "failed",
                &format!(
                    "Observed {} failed network request(s) in WebView2.",
                    net["failed_requests"]
                ),
            ));
        } else if lower.contains("network") {
            results.push(case(
                "Monitor browser network requests",
                "passed",
                &format!(
                    "Observed {} network request(s) with 0 failures.",
                    net["total_requests"]
                ),
            ));
        }
        if cons["exceptions"].as_u64().unwrap_or(0) > 0 {
            results.push(case(
                "Check browser console for errors",
                "failed",
                &format!(
                    "Observed {} uncaught JS/React exception(s) in browser console.",
                    cons["exceptions"]
                ),
            ));
        } else if lower.contains("console") {
            results.push(case(
                "Check browser console for errors",
                "passed",
                &format!(
                    "Observed 0 uncaught exceptions ({} warnings).",
                    cons["warnings"]
                ),
            ));
        }
        network_lab = Some(net);
        console_issues = Some(cons);
        Ok::<(), String>(())
    })();

    let stopped = runtime::terminate_owned_tree(&mut child, pid, Some(identity));
    let backend_logs = if options.scan_backend_logs {
        let log_report = scan_erp_runtime_logs(&evidence, &stage);
        let unexpected = log_report["unexpected_errors"].as_u64().unwrap_or(0);
        let panics = log_report["panics"].as_u64().unwrap_or(0);
        let http_5xx = log_report["http_5xx"].as_u64().unwrap_or(0);
        let total_events = log_report["total_events"].as_u64().unwrap_or(0);
        let expected_rejections = log_report["expected_rejections"].as_u64().unwrap_or(0);
        if unexpected > 0 || panics > 0 || http_5xx > 0 {
            results.push(case(
                "Verify backend logs are free of unexpected errors",
                "failed",
                &format!(
                    "Scanned {total_events} runtime/backend log events and found {unexpected} unexpected error(s), {http_5xx} HTTP 5xx, and {panics} panic(s)."
                ),
            ));
        } else if mentions_backend_or_logs || run_backend_mcp || dynamic_scenario {
            results.push(case(
                "Verify backend logs are free of unexpected errors",
                "passed",
                &format!(
                    "Scanned {total_events} runtime/backend log events across captured logs with 0 unexpected errors, 0 HTTP 5xx, 0 panics, and {expected_rejections} expected negative-test rejection(s)."
                ),
            ));
        }
        Some(log_report)
    } else {
        None
    };
    let db_cleanup = sql(
        "master",
        &format!(
            "IF DB_ID(N'{db}') IS NOT NULL BEGIN ALTER DATABASE [{db}] SET SINGLE_USER WITH ROLLBACK IMMEDIATE; DROP DATABASE [{db}]; END; SELECT CASE WHEN DB_ID(N'{db}') IS NULL THEN 1 ELSE 0 END"
        ),
    );
    let profile_removed = browser::remove_profile_dir_with_retry(&stage);
    if let Err(error) = checked {
        let status = if progress.is_cancelled() {
            "cancelled"
        } else {
            "error"
        };
        results.push(case("Run the selected ERP flow", status, &error));
    }
    let clean = stopped && profile_removed && db_cleanup.as_deref() == Ok("1");
    let mut cleanup = case(
        "Clean up the ERP runtime and test database",
        if clean { "passed" } else { "blocked" },
        if clean {
            "Closed the owned process tree and discarded the staged runtime and test catalog."
        } else {
            "The ERP process, test catalog, or staged directory could not be confirmed clean."
        },
    );
    cleanup["kind"] = json!("cleanup");
    results.push(cleanup);
    if dynamic_scenario && !smoke {
        for case in &mut results {
            if case["status"] == "failed" {
                continue;
            }
            if matches!(
                case["step_id"].as_str(),
                Some(
                    "Verify backend logs are free of unexpected errors"
                        | "Monitor browser network requests"
                        | "Check browser console for errors"
                )
            ) {
                case["kind"] = json!("supporting");
            }
        }
    }
    let status = crate::dynamic_runner::aggregate_runtime_status(&results);
    crate::studio_log::log(
        "WORKER:erp_qa",
        format!(
            "finished status={} steps={} artifacts={} elapsed={}ms",
            status,
            results.len(),
            artifacts.len(),
            started.elapsed().as_millis()
        ),
    );
    Ok(json!({
        "aggregate_status": status,
        "steps": results,
        "artifacts": artifacts,
        "isolated_catalog": db,
        "application_binary": app,
        "backend_logs": backend_logs,
        "network_lab": network_lab,
        "console_issues": console_issues,
    }))
}

#[test]
#[ignore = "requires the configured isolated ERP checkout and cloud prompts disabled"]
fn erp_model_policy_blocks_before_runtime_start() -> Result<(), String> {
    let root =
        fs::canonicalize(std::env::var_os("QA_ERP_TEST_PROJECT").ok_or("Set QA_ERP_TEST_PROJECT")?)
            .map_err(|error| error.to_string())?;
    let progress = RunProgress::default();
    let options = serde_json::from_value(json!({"intent":"dynamic_scenario"}))
        .map_err(|error| error.to_string())?;
    let error = run(
        &root,
        "Verify the inventory add flow",
        false,
        options,
        &progress,
    )
    .expect_err("The disabled provider must block the ERP run");
    assert!(error.contains("Save provider for codex_acp"), "{error}");
    assert!(progress.snapshot().phases.is_empty());
    assert_eq!(progress.snapshot().model_requests, 0);
    Ok(())
}

#[test]
#[ignore = "requires explicitly approved Codex prompts and the isolated ERP fixture"]
fn live_codex_checks_inventory_creation_through_generic_workflow() -> Result<(), String> {
    let root = std::env::var_os("QA_ERP_TEST_PROJECT").ok_or("Set QA_ERP_TEST_PROJECT")?;
    let workspace = crate::workspace::register(Path::new(&root))?;
    let request = serde_json::from_value(json!({
        "workspace_id": workspace.id,
        "prompt": "Check the Inventory Add Product button in the isolated ERP. Use the actual Inventory page and product form to create a synthetic product with SKU QA-ACP-INV-01, name QA ACP Widget, quantity 7 and unit price 12.50. Before submitting, check that the unique SKU is absent. After submitting, verify the SKU in the Inventory UI and use a read-only database assertion to verify the saved SKU, name, quantity and price together. Report any mismatch."
    }))
    .map_err(|error| error.to_string())?;
    let progress = RunProgress::default();
    let workflow = serde_json::to_value(crate::qa_workflow::run(request, &progress)?)
        .map_err(|error| error.to_string())?;
    eprintln!(
        "ERP Codex verification evidence: {} ({} model requests)",
        workflow["directory"],
        progress.snapshot().model_requests
    );
    let runtime = workflow["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|step| step["tool"] == "project_replay_erp")
        .ok_or("The requested ERP runtime did not run")?;
    assert!(progress.snapshot().model_requests > 0);
    assert_eq!(runtime["status"], "passed", "{runtime}");
    let checks = runtime["checks"]
        .as_array()
        .ok_or("No runtime checks recorded")?;
    let passed_details: Vec<_> = checks
        .iter()
        .filter(|check| check["status"] == "passed")
        .filter_map(|check| check["detail"].as_str())
        .collect();
    for detail in [
        "Read-only SQL verified: 0",
        "Read-only SQL verified: 1",
        "Confirmed visible text 'QA-ACP-INV-01'.",
        "Confirmed visible text 'QA ACP Widget'.",
        "Confirmed visible text '$12.50'.",
    ] {
        assert!(
            passed_details.contains(&detail),
            "Missing {detail}: {runtime}"
        );
    }
    assert!(
        checks
            .iter()
            .any(|check| check["cleanup"] == true && check["status"] == "passed")
    );
    Ok(())
}

fn check_backend_mcp(ui: &mut Ui<'_>, db: &str, results: &mut Vec<Value>) -> Result<(), String> {
    let first = results.len();
    ui.progress
        .phase("Testing backend MCP tool contracts and database invariants")?;
    sql(
        db,
        "INSERT INTO dbo.Inventory (SKU, Name, QuantityAvailable, UnitPrice, IsActive) VALUES (N'QA-MCP-01', N'QA Backend Test Item', 10, 5.00, 1)",
    )?;
    let product = sql(
        db,
        "SELECT Id FROM dbo.Inventory WHERE SKU=N'QA-MCP-01' AND QuantityAvailable=10",
    )?;
    let product_id = product
        .parse::<u32>()
        .ok()
        .filter(|id| *id > 0)
        .ok_or("Could not verify synthetic backend MCP inventory baseline.")?;

    let inv_res = ui.call_authenticated_mcp("get_inventory", json!({}))?;
    let inv_text = inv_res.to_string();
    let inv_ok = inv_res.get("success").and_then(Value::as_bool) != Some(false)
        && inv_text.contains("QA-MCP-01")
        && inv_text.contains("QA Backend Test Item");
    results.push(case(
        "Verify backend MCP get_inventory",
        if inv_ok { "passed" } else { "failed" },
        if inv_ok {
            "Authenticated SpilMcpServer get_inventory returned synthetic SKU QA-MCP-01 matching LocalDB."
        } else {
            "Backend MCP get_inventory did not return the seeded synthetic product."
        },
    ));

    let items_json = json!([{ "inventoryId": product_id, "quantity": 2 }]).to_string();
    let invalid_res =
        ui.call_authenticated_mcp("create_order", json!({"itemsJson": items_json}))?;
    let invalid_rejected = invalid_res.get("success").and_then(Value::as_bool) == Some(false);
    let intact = sql(
        db,
        "SELECT CASE WHEN (SELECT QuantityAvailable FROM dbo.Inventory WHERE SKU=N'QA-MCP-01')=10 AND (SELECT COUNT(*) FROM dbo.Orders WHERE CustomerName=N'QA Backend Customer')=0 THEN 1 ELSE 0 END",
    )?;
    let neg_ok = invalid_rejected && intact == "1";
    results.push(case(
        "Reject incomplete backend MCP create_order",
        if neg_ok { "passed" } else { "failed" },
        if neg_ok {
            "Backend MCP create_order rejected missing customerName/customerPhone and left stock at 10."
        } else {
            "Incomplete backend MCP create_order call mutated state or returned success."
        },
    ));

    let valid_res = ui.call_authenticated_mcp(
        "create_order",
        json!({
            "itemsJson": items_json,
            "customerName": "QA Backend Customer",
            "customerPhone": "2025550199"
        }),
    )?;
    let created_ok = valid_res.get("success").and_then(Value::as_bool) == Some(true);
    let persisted = sql(
        db,
        "SELECT COUNT(*) FROM dbo.Orders o JOIN dbo.OrderItems i ON i.OrderId=o.Id JOIN dbo.Inventory p ON p.Id=i.InventoryId WHERE o.CustomerName=N'QA Backend Customer' AND o.CustomerPhone=N'2025550199' AND p.SKU=N'QA-MCP-01' AND i.Quantity=2 AND o.TotalAmount=10.00",
    )?;
    let stock_after = sql(
        db,
        "SELECT QuantityAvailable FROM dbo.Inventory WHERE SKU=N'QA-MCP-01'",
    )?;
    let pos_ok = created_ok && persisted == "1" && stock_after == "8";
    results.push(case(
        "Create order via backend MCP and verify DB",
        if pos_ok { "passed" } else { "failed" },
        &format!(
            "Backend MCP create_order returned success={created_ok}; LocalDB orders={persisted}, stock={stock_after} (expected 8)."
        ),
    ));
    for check in &mut results[first..] {
        check["kind"] = json!("backend_mcp");
    }
    Ok(())
}

fn scan_erp_runtime_logs(evidence: &Path, stage: &Path) -> Value {
    let mut paths = vec![
        evidence.join("runtime-stdout.log"),
        evidence.join("runtime-stderr.log"),
    ];
    for dir in [stage.to_path_buf(), stage.join("bin"), stage.join("logs")] {
        if let Ok(entries) = fs::read_dir(&dir) {
            for entry in entries.filter_map(Result::ok) {
                let path = entry.path();
                let ext = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(str::to_ascii_lowercase);
                if matches!(ext.as_deref(), Some("log" | "jsonl"))
                    && !paths.contains(&path)
                    && paths.len() < 10
                {
                    paths.push(path);
                }
            }
        }
    }
    let mut scanned_files = Vec::new();
    let mut total_events = 0usize;
    let mut warnings = 0usize;
    let mut http_4xx = 0usize;
    let mut http_5xx = 0usize;
    let mut panics = 0usize;
    let mut tracebacks = 0usize;
    let mut expected_rejections = 0usize;
    let mut unexpected_errors = 0usize;
    let mut incident_groups = Vec::new();

    for path in paths {
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        if !meta.is_file() || meta.len() == 0 {
            continue;
        }
        let Ok(summary) = crate::backend_logs::scan_backend_logs(&path, None, None) else {
            continue;
        };
        scanned_files.push(
            path.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
        );
        total_events += summary.total_events;
        warnings += summary.events_by_severity.get("warn").copied().unwrap_or(0);
        http_4xx += summary.http_4xx_count;
        http_5xx += summary.http_5xx_count;
        panics += summary.panic_count;
        tracebacks += summary.traceback_count;
        for group in summary.incident_groups {
            let msg_lower = group.sample_message.to_ascii_lowercase();
            let expected = msg_lower.contains("invalid username or password")
                || msg_lower.contains("forgeintentionalmismatch")
                || (msg_lower.contains("customername") && msg_lower.contains("required"));
            if expected {
                expected_rejections += group.count;
            } else {
                unexpected_errors += group.count;
                incident_groups.push(group);
            }
        }
    }

    json!({
        "scanned_files": scanned_files,
        "total_events": total_events,
        "warnings": warnings,
        "http_4xx": http_4xx,
        "http_5xx": http_5xx,
        "panics": panics,
        "tracebacks": tracebacks,
        "expected_rejections": expected_rejections,
        "unexpected_errors": unexpected_errors,
        "incident_groups": incident_groups,
    })
}

fn check_chat_order(
    ui: &mut Ui<'_>,
    db: &str,
    evidence: &Path,
    results: &mut Vec<Value>,
    artifacts: &mut Vec<PathBuf>,
) -> Result<(), String> {
    ui.progress
        .phase("Sending a product order request in the application's assistant")?;
    sql(
        db,
        "INSERT INTO dbo.Inventory (SKU, Name, QuantityAvailable, UnitPrice, IsActive) VALUES (N'QA-FORGE-01', N'QA Test Item', 10, 5.00, 1)",
    )?;
    let product = sql(
        db,
        "SELECT Id FROM dbo.Inventory WHERE SKU=N'QA-FORGE-01' AND QuantityAvailable=10",
    )?;
    if product.parse::<u32>().ok().filter(|id| *id > 0).is_none() {
        return Err("The assistant test product and stock baseline could not be verified.".into());
    }
    ui.open_chat()?;
    if let Err(error) = ui.ask_chat("make order") {
        ui.capture(evidence, "assistant-send-control", artifacts)?;
        return Err(error);
    }
    if let Err(error) = ui.wait("location.pathname === '/chat' && [...document.querySelectorAll('form select option')].some(o => o.textContent.includes('QA-FORGE-01'))") {
        ui.capture(evidence, "assistant-response", artifacts)?;
        return Err(format!("The assistant did not offer an order form with the synthetic product. {error}"));
    }
    if sql(db, "SELECT COUNT(*) FROM dbo.Orders")? != "0" {
        return Err(
            "The assistant committed an order before customer and product details were submitted."
                .into(),
        );
    }
    results.push(case("Open an order from the assistant", "passed", "The assistant responded to the order request with its own customer and product form. LocalDB showed zero orders at this point."));
    ui.field("form input[type=text][required]", "QA Synthetic Customer")?;
    ui.field("form input[type=tel][required]", "2025550100")?;
    ui.field("form select[required]", &product)?;
    ui.field("form input[type=number][placeholder=Qty]", "2")?;
    ui.capture(evidence, "assistant-order-form", artifacts)?;
    let submitted = Instant::now();
    ui.click("form button[type=submit]", Some("Create Order"))?;
    let orders = loop {
        ui.progress.check()?;
        let found = sql(
            db,
            "SELECT o.OrderNumber FROM dbo.Orders o JOIN dbo.OrderItems i ON o.Id=i.OrderId JOIN dbo.Inventory p ON p.Id=i.InventoryId WHERE o.CustomerName=N'QA Synthetic Customer' AND o.CustomerPhone=N'2025550100' AND p.SKU=N'QA-FORGE-01' AND i.Quantity=2 AND o.TotalAmount=10.00",
        )?;
        if found.lines().count() > 1 {
            results.push(case(
                "Place an order through the assistant",
                "failed",
                "LocalDB contains multiple matching orders after a single submission.",
            ));
            ui.capture(evidence, "assistant-order-result", artifacts)?;
            return Ok(());
        }
        if !found.is_empty() {
            break found;
        }
        if submitted.elapsed() >= Duration::from_secs(12) {
            ui.capture(evidence, "assistant-order-result", artifacts)?;
            results.push(case("Place an order through the assistant", "inconclusive", "No matching order was observed in LocalDB within the deadline. The submission was not replayed."));
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(500));
    };
    if sql(db, "SELECT COUNT(*) FROM dbo.Orders")? != "1" {
        results.push(case(
            "Place an order through the assistant",
            "failed",
            "LocalDB contains more than the single order expected from this isolated submission.",
        ));
        return Ok(());
    }
    if ui
        .wait(&format!(
            "location.pathname === '/chat' && document.body.innerText.includes({})",
            json!(orders)
        ))
        .is_err()
    {
        ui.progress.check()?;
        ui.capture(evidence, "assistant-order-result", artifacts)?;
        results.push(case("Display the persisted order in assistant chat", "inconclusive", "LocalDB confirmed a matching order, but the corresponding order identifier was not observed in chat before the deadline."));
        return Ok(());
    }
    ui.capture(evidence, "assistant-order-receipt", artifacts)?;
    results.push(case("Place an order through the assistant", "passed", "Submitting the assistant's form produced a chat receipt with the same identifier as the one matching order in LocalDB."));
    if sql(
        db,
        "SELECT QuantityAvailable FROM dbo.Inventory WHERE SKU=N'QA-FORGE-01'",
    )? != "8"
    {
        return Err("The assistant order did not reduce stock from 10 to 8.".into());
    }
    results.push(case(
        "Verify the assistant order reduced stock",
        "passed",
        "The two-unit order reduced stock from 10 to 8, verified independently in LocalDB.",
    ));
    Ok(())
}

fn case(title: &str, status: &str, detail: &str) -> Value {
    json!({"step_id":title,"status":status,"detail":detail})
}

fn copy(from: &Path, to: &Path, root: &Path) -> Result<(), String> {
    let canonical = from
        .canonicalize()
        .map_err(|e| format!("Missing ERP build input {}: {e}", from.display()))?;
    if canonical != from || !canonical.starts_with(root) || !canonical.is_file() {
        return Err(
            "ERP executable and runtime bundle must be regular files within the reviewed project."
                .into(),
        );
    }
    fs::copy(canonical, to).map_err(|e| e.to_string())?;
    Ok(())
}

fn sql(db: &str, statement: &str) -> Result<String, String> {
    let mut command = Command::new("sqlcmd");
    runtime::apply_sanitized_env(&mut command);
    runtime::hide_console(&mut command);
    let output = command
        .args([
            "-S",
            r"(localdb)\MSSQLLocalDB",
            "-E",
            "-C",
            "-X",
            "-b",
            "-l",
            "5",
            "-t",
            "6",
            "-h",
            "-1",
            "-W",
            "-d",
            db,
            "-Q",
            &format!("SET NOCOUNT ON; {statement}"),
        ])
        .output()
        .map_err(|e| format!("SQL LocalDB probe could not start: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "SQL LocalDB operation failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().into())
}

struct Ui<'a> {
    cdp: &'a mut browser::cdp::CdpClient,
    progress: &'a RunProgress,
    ipc_probes: Vec<Value>,
}

struct ErpDriver<'a, 'b> {
    ui: &'a mut Ui<'b>,
    db: &'a str,
}

impl crate::dynamic_runner::ScenarioDriver for ErpDriver<'_, '_> {
    fn origin(&self) -> &str {
        ORIGIN
    }

    fn progress(&self) -> &RunProgress {
        self.ui.progress
    }

    fn eval_raw(&mut self, expr: &str, timeout: Duration) -> Result<Value, String> {
        self.ui.progress.check()?;
        let res = self.ui.cdp.send_command(
            "Runtime.evaluate",
            json!({"expression": expr, "returnByValue": true}),
            Instant::now() + timeout,
        )?;
        if res.get("exceptionDetails").is_some() {
            return Err("ERP browser script evaluation threw an exception.".into());
        }
        Ok(res.pointer("/result/value").cloned().unwrap_or(Value::Null))
    }

    fn click_point(&mut self, x: f64, y: f64) -> Result<(), String> {
        self.ui
            .cdp
            .dispatch_left_click(x, y, Instant::now() + Duration::from_secs(3))
    }

    fn press_enter_key(&mut self) -> Result<(), String> {
        let deadline = Instant::now() + Duration::from_secs(3);
        for event in ["keyDown", "keyUp"] {
            self.ui.cdp.send_command(
                "Input.dispatchKeyEvent",
                json!({"type": event, "key": "Enter", "code": "Enter", "windowsVirtualKeyCode": 13}),
                deadline,
            )?;
        }
        Ok(())
    }

    fn capture_png(
        &mut self,
        evidence_dir: &Path,
        name: &str,
        artifacts: &mut Vec<PathBuf>,
    ) -> Result<(), String> {
        self.ui.capture(evidence_dir, name, artifacts)
    }

    fn query_readonly_sql(&mut self, query: &str) -> Result<String, String> {
        crate::workspace::profile::validate_readonly_sql(query)?;
        sql(self.db, query)
    }
}

#[allow(clippy::too_many_arguments)]
fn run_dynamic_erp_scenario(
    ui: &mut Ui<'_>,
    db: &str,
    run_id_seed: &str,
    admin_user: &str,
    admin_pass: &str,
    prompt: &str,
    options: &ErpRunOptions,
    evidence: &Path,
    results: &mut Vec<Value>,
    artifacts: &mut Vec<PathBuf>,
) -> Result<(), String> {
    let lower = prompt.to_ascii_lowercase();
    let needs_order_baseline = !crate::dynamic_runner::targeted_control(prompt)
        && ["order", "orders", "stock", "buy", "purchase", "sell"]
            .iter()
            .any(|w| lower.contains(w))
        && !lower.contains("create product")
        && !lower.contains("add product")
        && !lower.contains("create item")
        && !lower.contains("add item")
        && !lower.contains("add inventory")
        && !lower.contains("create inventory");
    if needs_order_baseline && sql(db, "SELECT COUNT(*) FROM dbo.Inventory")?.trim() == "0" {
        sql(
            db,
            "INSERT INTO dbo.Inventory (SKU, Name, QuantityAvailable, UnitPrice, IsActive) VALUES (N'QA-SYN-01', N'QA Relay Widget', 10, 5.00, 1)",
        )?;
    }

    let targeted = crate::dynamic_runner::targeted_control(prompt);
    let schema = if targeted {
        String::new()
    } else {
        sql(
        db,
        "SELECT TABLE_NAME, STRING_AGG(COLUMN_NAME, ', ') WITHIN GROUP (ORDER BY ORDINAL_POSITION) FROM INFORMATION_SCHEMA.COLUMNS WHERE TABLE_SCHEMA='dbo' GROUP BY TABLE_NAME ORDER BY TABLE_NAME",
    )
    .unwrap_or_default()
    };
    let inventory_sample = if targeted {
        String::new()
    } else {
        sql(
        db,
        "SELECT TOP 5 CONCAT(SKU, ' | ', Name, ' | qty=', QuantityAvailable, ' | price=', UnitPrice) FROM dbo.Inventory WHERE IsActive=1 ORDER BY Id",
    )
    .unwrap_or_default()
    };
    let mut db_hint = String::new();
    if !schema.is_empty() {
        db_hint.push_str("Tables:\n");
        db_hint.push_str(&schema);
    }
    if !inventory_sample.is_empty() {
        db_hint.push_str("\nSeeded active inventory:\n");
        db_hint.push_str(&inventory_sample);
    }

    crate::studio_log::log(
        "WORKER:erp_qa",
        format!(
            "running closed-loop AI dynamic_scenario for goal={}",
            crate::studio_log::summarize_text(prompt, 120)
        ),
    );
    let mut driver = ErpDriver { ui, db };
    crate::dynamic_runner::run_scenario(
        &mut driver,
        crate::dynamic_runner::ScenarioConfig {
            goal: prompt,
            qa_brief: &options.qa_brief,
            history_context: &options.history_context,
            db_schema_hint: &db_hint,
            synthetic_seed_id: run_id_seed,
            admin_username: Some(admin_user),
            admin_password: Some(admin_pass),
        },
        evidence,
        results,
        artifacts,
    )
}

#[cfg(test)]
#[test]
#[ignore = "requires an approved ERP release, interactive WebView2, and disposable SQL LocalDB access"]
fn isolated_erp_order_form_oracle() -> Result<(), String> {
    let path = std::env::var_os("QA_ERP_TEST_PROJECT").ok_or("Set QA_ERP_TEST_PROJECT")?;
    let workspace = crate::workspace::register(Path::new(&path))?;
    let root = crate::workspace::resolve_registered(&workspace.id)?;
    let options = ErpRunOptions {
        intent: "orders_ui_and_backend".into(),
        ..ErpRunOptions::default()
    };
    let result = run(
        &root,
        "Create an order through the Orders form",
        false,
        options,
        &RunProgress::default(),
    )?;
    let steps = result["steps"].as_array().ok_or("Expected ERP cases")?;
    for step in steps {
        eprintln!("{} {} {}", step["step_id"], step["status"], step["detail"]);
    }
    eprintln!("ERP screenshots: {}", result["artifacts"]);
    eprintln!("ERP bridge timings: {}", result["network_lab"]["timings"]);
    eprintln!(
        "ERP operation-specific IPC timings: {}",
        result["network_lab"]["ipc_probes"]
    );
    if let Some(path) = result["artifacts"]
        .as_array()
        .into_iter()
        .flatten()
        .find_map(Value::as_str)
        .and_then(|path| Path::new(path).parent())
    {
        let report = serde_json::to_vec_pretty(&result).map_err(|error| error.to_string())?;
        crate::cli::write_atomic(&path.join("order-form-oracle.json"), &report)?;
    }
    if !steps
        .iter()
        .any(|step| step["kind"] == "cleanup" && step["status"] == "passed")
    {
        return Err("The isolated ERP run did not confirm cleanup.".into());
    }
    if let Some(step) = steps
        .iter()
        .find(|step| step["step_id"] == "Submit the order through the app form")
    {
        if step["status"] == "passed" {
            return Ok(());
        }
        return Err(format!(
            "The Order form failed its application assertion: {}",
            step["detail"]
        ));
    }
    Err("No terminal Order form assertion was recorded.".into())
}

#[cfg(test)]
#[test]
#[ignore = "requires an approved ERP release, interactive WebView2, and disposable SQL LocalDB access"]
fn isolated_erp_targeted_order_control() -> Result<(), String> {
    let path = std::env::var_os("QA_ERP_TEST_PROJECT").ok_or("Set QA_ERP_TEST_PROJECT")?;
    let workspace = crate::workspace::register(Path::new(&path))?;
    let progress = RunProgress::default();
    let request = serde_json::from_value(json!({
        "workspace_id": workspace.id,
        "prompt": "Check the Order button.",
    }))
    .map_err(|error| error.to_string())?;
    let result = serde_json::to_value(crate::qa_workflow::run(request, &progress)?)
        .map_err(|error| error.to_string())?;
    eprintln!("ERP targeted evidence directory: {}", result["directory"]);
    let runtime = result["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|step| step["tool"] == "project_replay_erp")
        .ok_or("No ERP runtime verdict was recorded.")?;
    if runtime["status"] != "passed" || progress.snapshot().model_requests != 0 {
        return Err(format!(
            "Expected deterministic Order navigation evidence. {}",
            runtime["summary"]
        ));
    }
    Ok(())
}

#[cfg(test)]
#[test]
#[ignore = "requires an approved ERP release, interactive WebView2, and disposable SQL LocalDB access"]
fn isolated_erp_workflow_from_qa_chat_dispatch() -> Result<(), String> {
    let path = std::env::var_os("QA_ERP_TEST_PROJECT").ok_or("Set QA_ERP_TEST_PROJECT")?;
    let workspace = crate::workspace::register(Path::new(&path))?;
    let request = serde_json::from_value(json!({
        "workspace_id": workspace.id,
        "prompt": "Check login, create and search for an order or invoice, verify that stock quantity decreased, and check invoice printing with screenshots.",
    })).map_err(|e| e.to_string())?;
    let output = serde_json::to_value(crate::qa_workflow::run(request, &RunProgress::default())?)
        .map_err(|e| e.to_string())?;
    let directory = output["directory"]
        .as_str()
        .ok_or("Expected an evidence directory")?;
    let path = Path::new(directory).join("mcp-evidence.json");
    let evidence: Value = serde_json::from_slice(&fs::read(&path).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    eprintln!("ERP QA evidence directory: {directory}");
    let steps = evidence["mcp_results"]
        .as_array()
        .ok_or("Expected recorded tools")?;
    let scoped = steps
        .first()
        .filter(|record| record["tool"] == "project_plan_cases")
        .ok_or("Cases must be generated before execution")?;
    if scoped["result"]["total_draft_cases"]
        .as_u64()
        .unwrap_or_default()
        == 0
    {
        return Err("Source discovery returned zero draft cases".into());
    }
    let replay = steps
        .iter()
        .find(|item| item["tool"] == "project_replay_erp")
        .ok_or_else(|| format!("ERP replay was blocked: {}", output["steps"]))?;
    let results = replay["result"]["steps"]
        .as_array()
        .ok_or("Expected ERP step results")?;
    eprintln!("ERP step results: {}", replay["result"]["steps"]);
    for title in [
        "Reject invalid login",
        "Sign in with the synthetic account",
        "Verify the stock decrement",
        "Clean up the ERP runtime and test database",
    ] {
        if !results
            .iter()
            .any(|case| case["step_id"] == title && case["status"] == "passed")
        {
            return Err(format!("Missing passing result for {title}"));
        }
    }
    for title in [
        "Submit the order through the app form",
        "Find the persisted order",
        "Print the invoice",
    ] {
        if !results.iter().any(|case| case["step_id"] == title) {
            return Err(format!("Missing observed result for {title}"));
        }
    }
    if !output["captures"].as_array().is_some_and(|captures| {
        captures.len() >= 3
            && captures.iter().all(|capture| {
                capture[1]
                    .as_str()
                    .is_some_and(|v| v.starts_with("data:image/png;base64,"))
            })
    }) {
        return Err("Missing screenshot in chat response".into());
    }
    Ok(())
}

impl Ui<'_> {
    fn open_chat(&mut self) -> Result<(), String> {
        self.click("a[href='/chat']", Some("AI Assistant"))?;
        self.wait("location.pathname === '/chat' && !!document.querySelector('textarea[placeholder^=\"Enter command\"]')")
    }

    fn ask_chat(&mut self, prompt: &str) -> Result<(), String> {
        self.field(CHAT_INPUT, prompt)?;
        self.wait("Array.from(document.querySelectorAll('button[title=\"Send instruction\"]')).some(button => !button.disabled && button.getClientRects().length)")?;
        self.submit_chat_message(CHAT_INPUT)
    }
    fn submit_chat_message(&mut self, selector: &str) -> Result<(), String> {
        let focused = self.eval(&format!("(() => {{const nodes = [...document.querySelectorAll({})].filter(node => node.getClientRects().length && !node.disabled && !node.readOnly); if(nodes.length!==1) return false; nodes[0].focus(); return document.activeElement===nodes[0];}})()", json!(selector)))?;
        if focused != true {
            return Err("The assistant message field could not receive focus.".into());
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        for event in ["keyDown", "keyUp"] {
            self.cdp.send_command(
                "Input.dispatchKeyEvent",
                json!({"type":event,"key":"Enter","code":"Enter","windowsVirtualKeyCode":13}),
                deadline,
            )?;
        }
        Ok(())
    }

    fn call_authenticated_mcp(&mut self, name: &str, arguments: Value) -> Result<Value, String> {
        crate::studio_log::log(
            "WORKER:erp_mcp",
            format!(
                "call name={} args={}",
                name,
                crate::studio_log::summarize_text(&arguments.to_string(), 140)
            ),
        );
        let args = json!({"name": name, "arguments": arguments});
        let expression = format!(
            "(async () => {{ if (!location.href.startsWith({})) return {{success:false,error:'wrong origin'}}; try {{ return await window.__TAURI_INTERNALS__.invoke('call_authenticated_tool', {args}); }} catch (err) {{ return {{success:false,error:String(err)}}; }} }})()",
            json!(ORIGIN)
        );
        let started = Instant::now();
        let output = self.cdp.send_command(
            "Runtime.evaluate",
            json!({"expression":expression,"awaitPromise":true,"returnByValue":true}),
            Instant::now() + Duration::from_secs(8),
        );
        let value = output
            .as_ref()
            .ok()
            .and_then(|reply| reply.pointer("/result/value"));
        self.ipc_probes.push(json!({
            "transport": "tauri_ipc",
            "command": "call_authenticated_tool",
            "operation": name,
            "round_trip_ms": started.elapsed().as_secs_f64() * 1_000.0,
            "application_success": value.and_then(|result| result["success"].as_bool()),
            "timed_out": output.as_ref().err().is_some_and(|error| error.to_ascii_lowercase().contains("timed out")),
        }));
        Ok(output?
            .pointer("/result/value")
            .cloned()
            .unwrap_or(Value::Null))
    }

    fn create_order_with_complete_mcp_args(&mut self, items_json: &str) -> Result<bool, String> {
        self.progress
            .phase("Checking the authenticated ERP MCP with all required customer fields")?;
        if self.eval("location.pathname")? != "/orders" {
            return Ok(false);
        }
        let result = self.call_authenticated_mcp("create_order",
            json!({"itemsJson":items_json,"customerName":"QA Synthetic Customer","customerPhone":"2025550100"}))?;
        Ok(result["success"] == true)
    }

    fn eval(&mut self, expression: &str) -> Result<Value, String> {
        self.progress.check()?;
        let result = self.cdp.send_command("Runtime.evaluate", json!({"expression":format!("(() => {{ if (!location.href.startsWith({})) return null; return ({expression}); }})()", json!(ORIGIN)), "returnByValue":true}), Instant::now() + Duration::from_secs(2))?;
        if result.get("exceptionDetails").is_some() {
            return Err("The isolated ERP browser check could not evaluate the control.".into());
        }
        Ok(result.pointer("/result/value").cloned().unwrap_or_default())
    }

    fn wait(&mut self, expression: &str) -> Result<(), String> {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if self.eval(expression)? == true {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(100));
        }
        Err(format!(
            "Timed out waiting for the expected ERP UI state: {expression}"
        ))
    }

    fn click(&mut self, selector: &str, text: Option<&str>) -> Result<(), String> {
        let point = self.eval(&format!("(() => {{ const elements = [...document.querySelectorAll({})].filter(e => e.getClientRects().length && !e.disabled && ({} === null || e.textContent.trim() === {})); if (elements.length !== 1) return null; const e = elements[0]; e.scrollIntoView({{block:'center'}}); const r=e.getBoundingClientRect(); const x=r.x+r.width/2,y=r.y+r.height/2; return e.contains(document.elementFromPoint(x,y)) ? {{x,y}} : null; }})()",json!(selector),json!(text),json!(text)))?;
        let (Some(x), Some(y)) = (point["x"].as_f64(), point["y"].as_f64()) else {
            return Err(format!(
                "ERP control {selector} {text:?} was absent, ambiguous, disabled, or obscured."
            ));
        };
        let deadline = Instant::now() + Duration::from_secs(2);
        for action in ["mousePressed", "mouseReleased"] {
            self.cdp.send_command(
                "Input.dispatchMouseEvent",
                json!({"type":action,"x":x,"y":y,"button":"left","clickCount":1}),
                deadline,
            )?;
        }
        Ok(())
    }

    fn field(&mut self, selector: &str, value: &str) -> Result<(), String> {
        if self.eval(&format!("(() => {{const nodes=[...document.querySelectorAll({})].filter(n => n.getClientRects().length && !n.disabled && !n.readOnly); if(nodes.length!==1) return false; const e=nodes[0]; const select=e instanceof HTMLSelectElement; const prototype=select ? HTMLSelectElement.prototype : e instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype; const set=Object.getOwnPropertyDescriptor(prototype,'value').set; set.call(e,{}); e.dispatchEvent(new Event(select?'change':'input',{{bubbles:true}})); return true;}})()",json!(selector),json!(value)))? == true { return Ok(()); }
        Err(format!(
            "ERP field {selector} was absent, ambiguous, or disabled."
        ))
    }

    fn capture(
        &mut self,
        directory: &Path,
        name: &str,
        artifacts: &mut Vec<PathBuf>,
    ) -> Result<(), String> {
        if self
            .eval("[...document.querySelectorAll('input[type=password]')].every(e => !e.value)")?
            != true
        {
            return Err("Screenshot suppressed while a password field contains data.".into());
        }
        let image = self.cdp.send_command(
            "Page.captureScreenshot",
            json!({"format":"png","captureBeyondViewport":false,"fromSurface":true}),
            Instant::now() + Duration::from_secs(3),
        )?;
        let data = image["data"]
            .as_str()
            .filter(|v| v.len() <= 2_000_000)
            .ok_or("ERP screenshot was empty or too large")?;
        let bytes = STANDARD.decode(data).map_err(|e| e.to_string())?;
        if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            return Err("Invalid ERP screenshot.".into());
        }
        let path = directory.join(format!("{name}.png"));
        crate::cli::write_atomic_bytes(&path, &bytes)?;
        artifacts.push(path);
        Ok(())
    }
}
