use super::*;

struct StudioHost {
    child: Option<std::process::Child>,
    start_id: u64,
}

impl StudioHost {
    fn close(&mut self) -> bool {
        let Some(mut child) = self.child.take() else {
            return true;
        };
        let pid = child.id();
        runtime::terminate_owned_tree(&mut child, pid, Some(self.start_id))
    }
}

impl Drop for StudioHost {
    fn drop(&mut self) {
        self.close();
    }
}

#[test]
#[ignore = "requires a built Studio executable and an interactive Windows desktop"]
fn studio_webview2_project_setup_is_simple() -> Result<(), String> {
    run_studio_smoke(|cdp, deadline| {
        wait_for_dom_text(cdp, "project-chat", "Choose a project", deadline)?;
        assert_ui(
            cdp,
            r#"Array.from(document.querySelectorAll('.forge-workspace-tabs button'), b=>b.textContent.trim()).join('|')==='Chat|Tests|Files'"#,
            deadline,
        )?;
        evaluate(
            cdp,
            r#"Array.from(document.querySelectorAll('button')).find(b=>b.textContent.trim()==='Import repository').click()"#,
            deadline,
        )?;
        assert_ui(
            cdp,
            "!!document.querySelector('#chat-import-url')",
            deadline,
        )?;
        click_testid(cdp, "nav-test-runs", deadline)?;
        assert_ui(
            cdp,
            "!!document.querySelector('[data-testid=workspace-specialists]')",
            deadline,
        )?;
        click_testid(cdp, "workspace-examples", deadline)?;
        wait_for_dom_text(cdp, "studio-app-ready", "Invoice Print", deadline)?;
        Ok(())
    })
}

#[test]
#[ignore = "requires the separately built Studio Debug executable and an interactive Windows desktop"]
fn studio_webview2_chat_replays_the_approved_web_fixture() -> Result<(), String> {
    run_studio_smoke(exercise_studio_replay)
}

#[test]
#[ignore = "requires built Studio, the approved ERP release, and interactive WebView2"]
fn studio_webview2_erp_control_and_timing_followup() -> Result<(), String> {
    let target = std::env::var_os("QA_ERP_TEST_PROJECT").ok_or("Set QA_ERP_TEST_PROJECT")?;
    let workspace = crate::workspace::register(Path::new(&target))?;
    run_studio_smoke_with_erp(Some(Path::new(&target)), |cdp, deadline| {
        evaluate(
            cdp,
            &format!(
                "localStorage.setItem('qa-forge.code-workspace', {})",
                json!(workspace.id)
            ),
            deadline,
        )?;
        cdp.send_command("Page.reload", json!({}), deadline)?;
        assert_ui(
            cdp,
            "(() => { const c=document.querySelector('[data-testid=project-chat]'); return c?.querySelector('header p')?.textContent.includes('spil-mini-erp') && [...c.querySelectorAll('button')].some(b => b.textContent.trim()==='New chat' && !b.disabled); })()",
            deadline,
        )?;
        evaluate(
            cdp,
            "[...document.querySelectorAll('[data-testid=project-chat] button')].find(b=>b.textContent.trim()==='New chat')?.click()",
            deadline,
        )?;
        wait_for_dom_text(cdp, "project-chat", "What should I verify?", deadline)?;
        for (index, (question, expected)) in [
            ("check the add oreder button", "and verified navigation"),
            ("ok then check that", "and verified navigation"),
            ("Why did it fail?", "recorded no failed assertion"),
            ("Which function caused it?", "source"),
            (
                "Generate a bug report",
                "Reproduction and expected behavior",
            ),
            (
                "Show me that screenshot",
                "Screenshots from the previous check",
            ),
            ("try againg", "restored the previous QA objective"),
        ]
        .into_iter()
        .enumerate()
        {
            set_react_input_value(cdp, "project-chat-input", question, deadline)?;
            assert_ui(
                cdp,
                "document.querySelector('[data-testid=project-chat-send]')?.disabled === false",
                deadline,
            )?;
            click_testid(cdp, "project-chat-send", deadline)?;
            let check = format!(
                "(() => {{const replies = [...document.querySelectorAll('[data-testid=project-chat-reply]')]; return replies.length === {} && replies.at(-1).textContent.includes({}) && !document.querySelector('[data-testid=project-chat-progress]');}})()",
                index + 1,
                json!(expected)
            );
            loop {
                if evaluate(cdp, &check, deadline)? == json!(true) {
                    break;
                }
                if Instant::now() >= deadline {
                    return Err(format!(
                        "The ERP chat did not finish turn {} with {}",
                        index + 1,
                        expected
                    ));
                }
                thread::sleep(Duration::from_millis(100));
            }
        }
        assert_ui(
            cdp,
            "document.querySelectorAll('[data-testid=project-chat-workflow]').length === 2 && document.querySelectorAll('[data-testid=project-chat-tokens]').length === 2 && [...document.querySelectorAll('[data-testid=project-chat-tokens]')].every(node => node.textContent.includes('0 model tokens')) && document.querySelector('[data-testid=project-chat-input]').value.toLowerCase().startsWith('check the')",
            deadline,
        )?;
        snapshot(cdp, "erp-contextual-followups", deadline)
    })
}

#[test]
#[ignore = "requires built Studio, the approved ERP release, and interactive WebView2"]
fn studio_webview2_erp_assistant_strategy_and_retry() -> Result<(), String> {
    let target = std::env::var_os("QA_ERP_TEST_PROJECT").ok_or("Set QA_ERP_TEST_PROJECT")?;
    let workspace = crate::workspace::register(Path::new(&target))?;
    run_studio_smoke_with_erp(Some(Path::new(&target)), |cdp, deadline| {
        evaluate(
            cdp,
            &format!(
                "localStorage.setItem('qa-forge.code-workspace', {})",
                json!(workspace.id)
            ),
            deadline,
        )?;
        cdp.send_command("Page.reload", json!({}), deadline)?;
        assert_ui(
            cdp,
            "(() => {const c = document.querySelector('[data-testid=project-chat]'); return c?.querySelector('header p')?.textContent.includes('spil-mini-erp') && [...c.querySelectorAll('button')].some(b => b.textContent.trim() === 'New chat' && !b.disabled);})()",
            deadline,
        )?;
        evaluate(
            cdp,
            "[...document.querySelectorAll('[data-testid=project-chat] button')].find(b => b.textContent.trim() === 'New chat')?.click()",
            deadline,
        )?;
        wait_for_dom_text(cdp, "project-chat", "What should I verify?", deadline)?;
        for (index, question) in [
            "create order",
            "then create order using the ai assistant chat",
            "try againg",
        ]
        .into_iter()
        .enumerate()
        {
            set_react_input_value(cdp, "project-chat-input", question, deadline)?;
            assert_ui(
                cdp,
                "document.querySelector('[data-testid=project-chat-send]')?.disabled === false",
                deadline,
            )?;
            click_testid(cdp, "project-chat-send", deadline)?;
            let done = format!(
                "document.querySelectorAll('[data-testid=project-chat-reply]').length === {} && !document.querySelector('[data-testid=project-chat-progress]')",
                index + 1
            );
            while evaluate(cdp, &done, deadline)? != json!(true) {
                if Instant::now() >= deadline {
                    return Err(format!(
                        "Assistant strategy turn {} did not finish.",
                        index + 1
                    ));
                }
                thread::sleep(Duration::from_millis(100));
            }
        }
        assert_ui(
            cdp,
            "(() => {const replies = [...document.querySelectorAll('[data-testid=project-chat-reply]')]; return document.querySelectorAll('[data-testid=project-chat-workflow]').length === 2 && replies[1]?.textContent.includes('Reviewed target assistant workflow') && replies[2]?.textContent.includes('restored the previous QA objective') && document.querySelector('[data-testid=project-chat-input]')?.value === 'then create order using the ai assistant chat';})()",
            deadline,
        )?;
        snapshot(cdp, "erp-assistant-strategy-and-retry", deadline)
    })
}

#[test]
#[ignore = "requires the separately built Studio and interactive WebView2"]
fn studio_webview2_recent_git_diffs_work_with_cloud_off() -> Result<(), String> {
    exercise_recent_git_diffs(false)
}

#[test]
#[ignore = "sends a synthetic Git fixture to the explicitly configured OpenCode Go account"]
fn studio_webview2_recent_git_diffs_use_opencode_go() -> Result<(), String> {
    exercise_recent_git_diffs(true)
}

fn exercise_recent_git_diffs(live_go: bool) -> Result<(), String> {
    let fixture = runtime::resolve_qa_data_subdir("studio-smoke")?
        .join(format!("git-history-{}-{live_go}", std::process::id()));
    fs::create_dir(&fixture).map_err(|error| error.to_string())?;
    let git = |args: &[&str]| {
        let result = Command::new("git")
            .args([
                "-c",
                "user.name=QA Synthetic",
                "-c",
                "user.email=qa@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=NUL",
            ])
            .args(args)
            .current_dir(&fixture)
            .output()
            .map_err(|error| error.to_string())?;
        if result.status.success() {
            Ok(())
        } else {
            Err(format!(
                "Synthetic fixture Git command failed: {}",
                String::from_utf8_lossy(&result.stderr)
            ))
        }
    };
    git(&["init"])?;
    for (name, content, subject) in [
        ("README.md", "Synthetic fixture\n", "Fixture baseline"),
        (
            "orders.rs",
            "pub fn synthetic_order_count() -> u32 { 1 }\n",
            "Add synthetic order setup",
        ),
        (
            "checkout.md",
            "Calculate a quote locally\n",
            "Document checkout calculation",
        ),
    ] {
        fs::write(fixture.join(name), content).map_err(|error| error.to_string())?;
        git(&["add", "--", name])?;
        if name == "README.md" {
            fs::write(fixture.join("OrderPanel.jsx"), "export function OrderPanel() {\n  function handleCreateOrder() { return true; }\n  return <button onClick={handleCreateOrder}>Create Order</button>;\n}\n")
                .map_err(|error| error.to_string())?;
            git(&["add", "--", "OrderPanel.jsx"])?;
        }
        git(&["commit", "-m", subject])?;
    }
    let workspace = crate::workspace::register(&fixture)?;
    run_studio_smoke(|cdp, deadline| {
        wait_for_dom_text(cdp, "project-chat", "QA Chat", deadline)?;
        evaluate(
            cdp,
            &format!(
                "localStorage.setItem('qa-forge.code-workspace', {})",
                json!(workspace.id)
            ),
            deadline,
        )?;
        cdp.send_command("Page.reload", json!({}), deadline)?;
        wait_for_dom_text(cdp, "project-chat", "What should I verify?", deadline)?;
        let settings = if live_go {
            json!({"provider":"opencode_go","model":"subq-savant-1.4-free","reasoning":null,"allowCloud":true})
        } else {
            json!({"provider":"codex_acp","model":null,"reasoning":null,"allowCloud":false})
        };
        let provider = cdp.send_command("Runtime.evaluate", json!({
            "expression": format!("window.__TAURI_INTERNALS__.invoke('ipc_set_provider_policy', {settings})"),
            "awaitPromise": true,
            "returnByValue": true,
        }), deadline)?;
        if provider.pointer("/result/value/egress_allowed") != Some(&json!(live_go)) {
            return Err("The smoke window did not use the requested cloud policy.".into());
        }
        set_react_input_value(
            cdp,
            "project-chat-input",
            if live_go {
                "Check the last two diffs. Use the inspect_changed_file tool on orders.rs in the first comparison before explaining them."
            } else {
                "can explain last diffs differents"
            },
            deadline,
        )?;
        click_testid(cdp, "project-chat-send", deadline)?;
        if live_go {
            let text = wait_for_dom_text(cdp, "project-chat-reply", "", deadline)?;
            let lower = text.to_ascii_lowercase();
            if lower.contains("local git comparison")
                || !lower.contains("order")
                || !lower.contains("inspect_changed_file")
                || !(lower.contains("documentation") || lower.contains("checkout.md"))
            {
                return Err(format!(
                    "Expected Go synthesis of both synthetic commits: {text}"
                ));
            }
            return Ok(());
        }
        wait_for_dom_text(
            cdp,
            "project-chat-reply",
            "Document checkout calculation",
            deadline,
        )?;
        assert_ui(
            cdp,
            r#"(() => {
                const reply = document.querySelector('[data-testid=project-chat-reply]');
                const intro = reply?.querySelector('p');
                return intro?.textContent === 'The earlier commit includes source code changes. The latest commit updates documentation only.'
                    && parseFloat(getComputedStyle(intro).fontSize) >= 16
                    && reply.querySelector('h2')?.textContent === 'Local Git comparison'
                    && reply.textContent.includes('Add synthetic order setup')
                    && reply.textContent.includes('synthetic_order_count')
                    && reply.textContent.includes('0 model tokens')
                    && reply.querySelector('[data-testid=git-chat-evidence]')?.open === false
                    && !reply.querySelector('pre, [data-testid=project-chat-workflow]');
            })()"#,
            deadline,
        )?;
        for width in [390, 1280] {
            cdp.send_command(
                "Emulation.setDeviceMetricsOverride",
                json!({"width": width, "height": 820, "deviceScaleFactor": 1, "mobile": false}),
                deadline,
            )?;
            assert_ui(
                cdp,
                "(() => { const chat = document.querySelector('[data-testid=project-chat]'); const reply = chat?.querySelector('[data-testid=project-chat-reply]'); return !!reply && chat.scrollWidth <= chat.clientWidth + 1 && reply.scrollWidth <= reply.clientWidth + 1; })()",
                deadline,
            )?;
        }
        evaluate(
            cdp,
            "document.querySelector('[data-testid=project-chat-reply]').scrollIntoView({block:'center'})",
            deadline,
        )?;
        snapshot(cdp, "git-chat-summary", deadline)?;
        evaluate(
            cdp,
            r#"(() => {
                const details = document.querySelector('[data-testid=git-chat-evidence]');
                window.__gitSmokeRanges = details.querySelector('ul').textContent;
                details.querySelector('summary').click();
                details.querySelector('button').click();
            })()"#,
            deadline,
        )?;
        assert_ui(
            cdp,
            "document.querySelector('dialog[open] pre')?.textContent.includes('pub fn synthetic_order_count') === true",
            deadline,
        )?;
        evaluate(
            cdp,
            "document.querySelector('dialog[open]').close()",
            deadline,
        )?;

        git(&[
            "commit",
            "--allow-empty",
            "-m",
            "Advance the synthetic branch",
        ])?;
        set_react_input_value(
            cdp,
            "project-chat-input",
            "What was affected by those changes?",
            deadline,
        )?;
        click_testid(cdp, "project-chat-send", deadline)?;
        assert_ui(
            cdp,
            r#"(() => {
                const replies = document.querySelectorAll('[data-testid=project-chat-reply]');
                const followUp = replies[1];
                return followUp?.textContent.includes('Document checkout calculation')
                    && followUp.querySelector('[data-testid=git-chat-evidence] ul')?.textContent === window.__gitSmokeRanges
                    && !followUp.textContent.includes('Advance the synthetic branch');
            })()"#,
            deadline,
        )?;
        set_react_input_value(
            cdp,
            "project-chat-input",
            "can you explain how the order button is wroking",
            deadline,
        )?;
        click_testid(cdp, "project-chat-send", deadline)?;
        wait_for_dom_text(
            cdp,
            "project-chat",
            "The Create Order button is defined",
            deadline,
        )?;
        assert_ui(
            cdp,
            "(() => { const reply = [...document.querySelectorAll('[data-testid=project-chat-reply]')].at(-1); return reply.textContent.includes('handleCreateOrder') && reply.textContent.includes('0 model tokens'); })()",
            deadline,
        )
    })
}

#[test]
#[ignore = "requires the rebuilt Studio and an interactive Windows WebView2 session"]
fn studio_webview2_chat_session_lifecycle() -> Result<(), String> {
    run_studio_smoke(|cdp, deadline| {
        wait_for_dom_text(cdp, "project-chat", "QA Chat", deadline)?;
        let button = |label: &str| {
            format!(
                "[...document.querySelectorAll('button')].find(b => b.textContent.trim() === {})",
                json!(label)
            )
        };
        let click = |cdp: &mut CdpClient, label: &str| {
            evaluate(cdp, &format!("{}?.click()", button(label)), deadline)
        };
        let selected = "document.querySelector('[data-chat-id][aria-current=true]')";
        assert_ui(
            cdp,
            &format!("{}?.disabled === false", button("New chat")),
            deadline,
        )?;
        let original = evaluate(cdp, &format!("{selected}?.dataset.chatId ?? ''"), deadline)?;
        click(cdp, "New chat")?;
        assert_ui(
            cdp,
            &format!(
                "!!{selected} && {selected}.dataset.chatId !== {original} && {}?.disabled === false",
                button("New chat")
            ),
            deadline,
        )?;
        let first = evaluate(cdp, &format!("{selected}.dataset.chatId"), deadline)?;
        set_react_input_value(cdp, "project-chat-input", "try againg", deadline)?;
        click_testid(cdp, "project-chat-send", deadline)?;
        wait_for_dom_text(
            cdp,
            "project-chat-reply",
            "This chat has no previous QA run to continue.",
            deadline,
        )?;

        let open_menu = |cdp: &mut CdpClient, id: &Value| {
            evaluate(
                cdp,
                &format!(
                    r#"(() => {{
                const button = [...document.querySelectorAll('[data-chat-id]')].find(b => b.dataset.chatId === {id})?.nextElementSibling;
                button?.focus(); button?.dispatchEvent(new KeyboardEvent('keydown', {{ key: 'Enter', bubbles: true }}));
            }})()"#
                ),
                deadline,
            )
        };
        let choose_action = |cdp: &mut CdpClient, id: &Value, label: &str| -> Result<(), String> {
            open_menu(cdp, id)?;
            let item = format!(
                "[...document.querySelectorAll('[role=menuitem]')].find(el => el.textContent.trim() === {})",
                json!(label)
            );
            assert_ui(cdp, &format!("!!({item})"), deadline)?;
            evaluate(cdp, &format!("({item})?.click()"), deadline)?;
            Ok(())
        };
        choose_action(cdp, &first, "Rename chat")?;
        assert_ui(
            cdp,
            "document.querySelector('[role=dialog]')?.textContent.includes('Rename chat') === true",
            deadline,
        )?;
        evaluate(
            cdp,
            r#"(() => {const input=document.querySelector('[aria-label="Conversation title"]'); Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set.call(input,'Synthetic session alpha'); input.dispatchEvent(new Event('input',{bubbles:true}));})()"#,
            deadline,
        )?;
        click(cdp, "Save title")?;
        assert_ui(
            cdp,
            &format!("{selected}?.textContent.trim() === 'Synthetic session alpha'"),
            deadline,
        )?;
        choose_action(cdp, &first, "Pin chat")?;
        assert_ui(
            cdp,
            &format!(
                "{selected}?.closest('li')?.parentElement?.previousElementSibling?.textContent === 'Pinned'"
            ),
            deadline,
        )?;

        click(cdp, "New chat")?;
        assert_ui(
            cdp,
            &format!(
                "!!{selected} && {selected}.dataset.chatId !== {first} && {}?.disabled === false",
                button("New chat")
            ),
            deadline,
        )?;
        let second = evaluate(cdp, &format!("{selected}.dataset.chatId"), deadline)?;
        cdp.send_command("Page.reload", json!({}), deadline)?;
        assert_ui(
            cdp,
            &format!(
                "{selected}?.dataset.chatId === {second} && !document.querySelector('[data-testid=project-chat-reply]')"
            ),
            deadline,
        )?;
        let choose = |id: &Value| {
            format!(
                "[...document.querySelectorAll('[data-chat-id]')].find(b => b.dataset.chatId === {id})?.click()"
            )
        };
        evaluate(cdp, &choose(&first), deadline)?;
        wait_for_dom_text(
            cdp,
            "project-chat-reply",
            "This chat has no previous QA run to continue.",
            deadline,
        )?;
        snapshot(cdp, "conversation-sidebar", deadline)?;
        evaluate(
            cdp,
            r#"document.querySelector('[aria-label="Toggle light and dark theme"]')?.click()"#,
            deadline,
        )?;
        assert_ui(
            cdp,
            "document.documentElement.dataset.theme === 'light'",
            deadline,
        )?;
        cdp.send_command(
            "Emulation.setDeviceMetricsOverride",
            json!({"width":1000,"height":720,"deviceScaleFactor":1.25,"mobile":false}),
            deadline,
        )?;
        snapshot(cdp, "conversation-sidebar-light", deadline)?;
        cdp.send_command("Emulation.clearDeviceMetricsOverride", json!({}), deadline)?;
        evaluate(
            cdp,
            r#"document.querySelector('[aria-label="Toggle light and dark theme"]')?.click()"#,
            deadline,
        )?;
        choose_action(cdp, &first, "Delete chat")?;
        assert_ui(
            cdp,
            "document.querySelectorAll('[role=alertdialog]').length === 1 && document.querySelector('[role=alertdialog]').textContent.includes('Synthetic session alpha')",
            deadline,
        )?;
        snapshot(cdp, "conversation-delete-dialog", deadline)?;
        click(cdp, "Cancel")?;
        assert_ui(
            cdp,
            "!!document.querySelector('[data-testid=project-chat-reply]') && !document.querySelector('[role=alertdialog]')",
            deadline,
        )?;
        for id in [&first, &second] {
            choose_action(cdp, id, "Delete chat")?;
            assert_ui(
                cdp,
                "document.querySelectorAll('[role=alertdialog]').length === 1",
                deadline,
            )?;
            evaluate(
                cdp,
                "[...document.querySelector('[role=alertdialog]').querySelectorAll('button')].find(b => b.textContent.trim() === 'Delete chat')?.click()",
                deadline,
            )?;
            assert_ui(
                cdp,
                &format!(
                    "![...document.querySelectorAll('[data-chat-id]')].some(b => b.dataset.chatId === {id})"
                ),
                deadline,
            )?;
        }
        if original.as_str().is_some_and(|id| !id.is_empty()) {
            evaluate(cdp, &choose(&original), deadline)?;
            assert_ui(
                cdp,
                &format!("{selected}?.dataset.chatId === {original}"),
                deadline,
            )?;
        }
        assert_ui(
            cdp,
            "!document.querySelector('[data-testid=project-chat]').textContent.includes('Clear history')",
            deadline,
        )?;
        let fixture = crate::workspace::register(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/web"),
        )?;
        evaluate(
            cdp,
            &format!(
                "localStorage.setItem('qa-forge.code-workspace', {})",
                json!(fixture.id)
            ),
            deadline,
        )?;
        cdp.send_command("Page.reload", json!({}), deadline)?;
        assert_ui(
            cdp,
            "document.querySelector('[data-testid=project-chat] header p')?.textContent.includes('fixtures') === true",
            deadline,
        )?;
        evaluate(
            cdp,
            "[...document.querySelectorAll('.forge-sidebar nav button.studio-nav-item')].find(b => (b.getAttribute('aria-label') || b.textContent.trim()) === 'Settings')?.click()",
            deadline,
        )?;
        assert_ui(
            cdp,
            "(() => { const btn = [...document.querySelectorAll('[aria-label=\"Settings categories\"] button')].find(b => b.textContent.includes('Advanced')); if (!btn) return false; btn.click(); return true; })()",
            deadline,
        )?;
        assert_ui(
            cdp,
            "document.querySelector('[data-testid=clear-project-cache]')?.disabled === false",
            deadline,
        )?;
        click_testid(cdp, "clear-project-cache", deadline)?;
        assert_ui(
            cdp,
            "document.querySelector('[role=alertdialog]')?.textContent.includes('Clear project cache?') === true",
            deadline,
        )?;
        snapshot(cdp, "project-cache-dialog", deadline)?;
        click(cdp, "Cancel")?;
        assert_ui(
            cdp,
            "!document.querySelector('[role=alertdialog]')",
            deadline,
        )?;
        click_testid(cdp, "clear-project-cache", deadline)?;
        click(cdp, "Clear cache")?;
        assert_ui(
            cdp,
            "!document.querySelector('[role=alertdialog]')",
            deadline,
        )?;
        Ok(())
    })
}

#[test]
#[ignore = "requires a rebuilt Studio, WebView2, and an approved synthetic ACP prompt for the live portion"]
fn studio_webview2_project_chat_rehabilitation() -> Result<(), String> {
    let mode = std::env::var("QA_STUDIO_REHAB_PROVIDER").ok();
    run_studio_smoke(|cdp, deadline| {
        wait_for_dom_text(cdp, "project-chat", "QA Chat", deadline)?;
        let start = Instant::now();
        set_react_input_value(cdp, "project-chat-input", "Hello.", deadline)?;
        assert_ui(
            cdp,
            "document.querySelector('[data-testid=project-chat-send]')?.disabled === false",
            deadline,
        )?;
        click_testid(cdp, "project-chat-send", deadline)?;
        assert_ui(
            cdp,
            "[...document.querySelectorAll('[data-testid=project-chat-reply]')].at(-1)?.textContent.includes('Hi! How can I help?') === true",
            deadline,
        ).map_err(|error| format!("Initial greeting: {error}"))?;
        assert_ui(
            cdp,
            "!document.querySelector('[data-testid=project-chat-tokens], [data-testid=project-chat-workflow]')",
            deadline,
        )?;
        eprintln!("Studio greeting elapsed_ms={}", start.elapsed().as_millis());
        snapshot(cdp, "rehabilitation-greeting", deadline)?;

        let Some(provider) = mode else {
            cdp.send_command("Page.reload", json!({}), deadline)?;
            assert_ui(
                cdp,
                "[...document.querySelectorAll('[data-testid=project-chat-reply]')].at(-1)?.textContent.includes('Hi! How can I help?') === true",
                deadline,
            ).map_err(|error| format!("Greeting restored after reload: {error}"))?;
            return Ok(());
        };
        let select = cdp.send_command("Runtime.evaluate", json!({
            "expression": format!("window.__TAURI_INTERNALS__.invoke('ipc_set_provider_policy', {{provider: {}, model: '', reasoning: null, allowCloud: true}}).then(() => true)", json!(provider)),
            "awaitPromise": true,
            "returnByValue": true,
        }), deadline)?;
        if select.pointer("/result/value") != Some(&json!(true)) {
            return Err("The smoke window could not select its test ACP provider.".into());
        }
        let listen = cdp.send_command("Runtime.evaluate", json!({
            "expression": "window.__qaProgress = []; window.__TAURI__.event.listen('qa-run-progress', ({payload}) => window.__qaProgress.push({id:payload.run_id, revision:payload.snapshot.revision, preview:!!payload.snapshot.message_preview, kinds:payload.snapshot.events.map(event => event.kind)})).then(() => true)",
            "awaitPromise": true,
            "returnByValue": true,
        }), deadline)?;
        if listen.pointer("/result/value") != Some(&json!(true)) {
            return Err("The WebView2 progress listener could not subscribe.".into());
        }
        for (index, prompt) in [
            "What is Rust ownership?",
            "Show a short example of that idea in a fenced Rust code block and include a small Markdown table.",
        ].into_iter().enumerate() {
            let start = Instant::now();
            set_react_input_value(cdp, "project-chat-input", prompt, deadline)?;
            click_testid(cdp, "project-chat-send", deadline)?;
            let probe = format!("(() => {{ const replies = document.querySelectorAll('[data-testid=project-chat-reply]'); const reply = replies[{}]; return reply ? {{ text: reply.textContent, code: !!reply.querySelector('pre code'), table: !!reply.querySelector('table'), qa: !!reply.querySelector('[data-testid=project-chat-workflow]') }} : null; }})()", index + 1);
            loop {
                let reply = evaluate(cdp, &probe, deadline)?;
                if let Some(text) = reply["text"].as_str() {
                    if !text.to_ascii_lowercase().contains("ownership") && index == 0 {
                        let _ = snapshot(cdp, "rehabilitation-provider-error", deadline);
                        return Err(format!("The selected provider did not return an ownership explanation. Visible reply: {}", crate::studio_log::summarize_text(text, 200)));
                    }
                    if reply["qa"] != false || index == 1 && (reply["code"] != true || reply["table"] != true) {
                        return Err("The chat response did not render the requested Markdown or entered QA.".into());
                    }
                    eprintln!("Studio technical turn {} elapsed_ms={}", index + 1, start.elapsed().as_millis());
                    break;
                }
                if Instant::now() >= deadline {
                    return Err("The Studio chat request did not finish by the smoke deadline.".into());
                }
                thread::sleep(Duration::from_millis(50));
            }
        }
        assert_ui(
            cdp,
            "window.__qaProgress.some(event => event.preview) && window.__qaProgress.some(event => event.kinds.includes('finished')) && window.__qaProgress.every(event => !event.kinds.includes('tool_started'))",
            deadline,
        )?;
        snapshot(cdp, "rehabilitation-technical-chat", deadline)?;
        cdp.send_command("Page.reload", json!({}), deadline)?;
        assert_ui(
            cdp,
            "document.querySelectorAll('[data-testid=project-chat-reply]').length === 3",
            deadline,
        )?;
        Ok(())
    })
}

#[test]
#[ignore = "requires rebuilt Studio and interactive WebView2 and Chrome fixtures"]
fn studio_webview2_project_gateway_and_cancellation() -> Result<(), String> {
    run_studio_smoke(|cdp, deadline| {
        wait_for_dom_text(cdp, "project-chat", "QA Chat", deadline)?;
        let fixture = crate::workspace::register(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/web"),
        )?;
        evaluate(
            cdp,
            &format!(
                "localStorage.setItem('qa-forge.code-workspace', {})",
                json!(fixture.id)
            ),
            deadline,
        )?;
        cdp.send_command("Page.reload", json!({}), deadline)?;
        assert_ui(
            cdp,
            "(() => { const chat = document.querySelector('[data-testid=project-chat]'); const sub = chat?.querySelector('header p')?.textContent || ''; return !!chat && sub.includes('web') && !chat.textContent.includes('Restoring conversations'); })()",
            deadline,
        )?;
        evaluate(
            cdp,
            "[...document.querySelectorAll('[data-testid=project-chat] button')].find(button => button.textContent.trim() === 'New chat')?.click()",
            deadline,
        )?;
        wait_for_dom_text(cdp, "project-chat", "What should I verify?", deadline)?;
        exercise_project_stop(cdp, deadline)?;

        set_react_input_value(cdp, "project-chat-input", "Run WEB-FORM-001", deadline)?;
        click_testid(cdp, "project-chat-send", deadline)?;
        wait_for_dom_text(
            cdp,
            "project-chat",
            "Approved fixture replay WEB-FORM-001 completed",
            deadline,
        )?;
        assert_ui(
            cdp,
            "(() => { const workflow = [...document.querySelectorAll('[data-testid=project-chat-workflow]')].at(-1); const reply = workflow?.closest('[data-testid=project-chat-reply]'); return reply?.textContent.includes('1 passed') && reply.textContent.includes('approved_web_replay') && reply.textContent.includes('0 model tokens') && !!workflow.querySelector('img'); })()",
            deadline,
        )?;
        set_react_input_value(cdp, "project-chat-input", "Show the screenshot", deadline)?;
        click_testid(cdp, "project-chat-send", deadline)?;
        assert_ui(
            cdp,
            "(() => { const replies = document.querySelectorAll('[data-testid=project-chat-reply]'); const screenshot = replies[replies.length - 1]?.querySelector('img'); return replies.length >= 3 && screenshot?.complete && screenshot.naturalWidth > 0 && !document.querySelector('[data-testid=project-chat-progress]'); })()",
            deadline,
        )?;
        snapshot(cdp, "rehabilitation-qa-evidence", deadline)?;
        cdp.send_command("Page.reload", json!({}), deadline)?;
        wait_for_dom_text(
            cdp,
            "project-chat",
            "Approved fixture replay WEB-FORM-001 completed",
            deadline,
        )?;
        let before_followup = evaluate(
            cdp,
            "document.querySelectorAll('[data-testid=project-chat-workflow]').length",
            deadline,
        )?;
        assert!(before_followup.as_u64().is_some_and(|count| count > 0));
        set_react_input_value(
            cdp,
            "project-chat-input",
            "Explain this to the developer",
            deadline,
        )?;
        assert_ui(
            cdp,
            "document.querySelector('[data-testid=project-chat-send]')?.disabled === false",
            deadline,
        )?;
        click_testid(cdp, "project-chat-send", deadline)?;
        wait_for_dom_text(
            cdp,
            "project-chat",
            "Reproduction and expected behavior",
            deadline,
        )?;
        assert_ui(
            cdp,
            &format!(
                "(() => {{ const replies = [...document.querySelectorAll('[data-testid=project-chat-reply]')]; const last = replies.at(-1); return last?.textContent.includes('Reproduction and expected behavior') && last.textContent.includes('Run WEB-FORM-001') && document.querySelectorAll('[data-testid=project-chat-workflow]').length === {before_followup}; }})()"
            ),
            deadline,
        )?;
        snapshot(cdp, "continuous-chat-developer-followup", deadline)
    })
}

#[test]
#[ignore = "requires the rebuilt Studio, WebView2, and access to the public OpenCode catalog"]
fn studio_webview2_loads_opencode_models() -> Result<(), String> {
    run_studio_smoke(|cdp, deadline| {
        wait_for_dom_text(cdp, "project-chat", "QA Chat", deadline)?;
        evaluate(
            cdp,
            "[...document.querySelectorAll('.forge-sidebar nav button.studio-nav-item')].find(button => (button.getAttribute('aria-label') || button.textContent.trim()) === 'Settings')?.click()",
            deadline,
        )?;
        assert_ui(
            cdp,
            "(() => { const btn = [...document.querySelectorAll('[aria-label=\"Settings categories\"] button')].find(b => b.textContent.includes('AI Provider')); if (!btn) return false; btn.click(); return true; })()",
            deadline,
        )?;
        wait_for_dom_text(cdp, "settings-provider-picker", "OpenCode", deadline)?;
        evaluate(
            cdp,
            "(() => { const picker = document.querySelector('[data-testid=settings-provider-picker]'); picker.value = 'opencode'; picker.dispatchEvent(new Event('change', { bubbles:true })); })()",
            deadline,
        )?;
        wait_for_dom_text(
            cdp,
            "load-opencode-models",
            "Load available models",
            deadline,
        )?;
        assert_ui(
            cdp,
            "(() => { const field = document.querySelector('[data-testid=settings-api-key]'); return field?.type === 'password' && field.value === '' && document.getElementById('settings-api-key-help')?.textContent.includes('OPENCODE_API_KEY'); })()",
            deadline,
        )?;
        let rejected = cdp.send_command("Runtime.evaluate", json!({
            "expression": "window.__TAURI_INTERNALS__.invoke('ipc_save_provider_api_key', {provider:'opencode',apiKey:'invalid test value'}).then(() => false, error => String(error).includes('invalid character'))",
            "awaitPromise": true,
            "returnByValue": true,
        }), deadline)?;
        if rejected.pointer("/result/value") != Some(&json!(true)) {
            return Err("Studio did not reject the intentionally malformed API key.".into());
        }
        click_testid(cdp, "load-opencode-models", deadline)?;
        wait_for_dom_text(cdp, "opencode-model-catalog", "Kimi K3", deadline)?;
        Ok(())
    })
}

#[test]
#[ignore = "requires the rebuilt Studio and interactive WebView2"]
fn studio_webview2_accepts_manual_opencode_go_model() -> Result<(), String> {
    run_studio_smoke(|cdp, deadline| {
        wait_for_dom_text(cdp, "project-chat", "QA Chat", deadline)?;
        assert_ui(
            cdp,
            "(() => { const button = [...document.querySelectorAll('.forge-sidebar nav button.studio-nav-item')].find(button => (button.getAttribute('aria-label') || button.textContent.trim()) === 'Settings'); if (!button) return false; button.click(); return true; })()",
            deadline,
        )?;
        assert_ui(
            cdp,
            "(() => { const btn = [...document.querySelectorAll('[aria-label=\"Settings categories\"] button')].find(b => b.textContent.includes('AI Provider')); if (!btn) return false; btn.click(); return true; })()",
            deadline,
        )?;
        wait_for_dom_text(cdp, "settings-provider-picker", "OpenCode Go", deadline)?;
        assert_ui(
            cdp,
            "document.body.textContent.includes('Active:')",
            deadline,
        )?;
        evaluate(
            cdp,
            "(() => { const picker = document.querySelector('[data-testid=settings-provider-picker]'); picker.value = 'opencode_go'; picker.dispatchEvent(new Event('change', { bubbles:true })); })()",
            deadline,
        )?;
        set_react_input_value(cdp, "provider-model-input", "beam-contributor", deadline)?;
        assert_ui(
            cdp,
            "document.querySelector('[data-testid=provider-model-input]').value === 'beam-contributor'",
            deadline,
        )?;
        assert_ui(
            cdp,
            "(() => { const btn = [...document.querySelectorAll('[aria-label=\"Settings categories\"] button')].find(b => b.textContent.includes('Data & Privacy')); if (!btn) return false; btn.click(); return true; })()",
            deadline,
        )?;
        evaluate(
            cdp,
            "(() => { const cloud = document.querySelector('#settings-cloud'); if (cloud.getAttribute('aria-checked') === 'true') cloud.click(); })()",
            deadline,
        )?;
        assert_ui(
            cdp,
            "document.querySelector('#settings-cloud').getAttribute('aria-checked') === 'false'",
            deadline,
        )?;
        evaluate(
            cdp,
            "document.querySelector('#settings-cloud').closest('form').querySelector('button[type=submit]').click()",
            deadline,
        )?;
        assert_ui(
            cdp,
            "(() => { const btn = [...document.querySelectorAll('[aria-label=\"Settings categories\"] button')].find(b => b.textContent.includes('AI Provider')); if (!btn) return false; btn.click(); return true; })()",
            deadline,
        )?;
        assert_ui(
            cdp,
            "document.body.textContent.includes('Active: opencode_go')",
            deadline,
        )
    })
}

#[test]
#[ignore = "requires built Studio, both installed ACP adapters, and an interactive Windows desktop"]
fn studio_webview2_loads_available_acp_models() -> Result<(), String> {
    run_studio_smoke(|cdp, deadline| {
        wait_for_dom_text(cdp, "project-chat", "QA Chat", deadline)?;
        let navigation = cdp.send_command(
            "Runtime.evaluate",
            json!({
                "expression": "(() => { const settings = [...document.querySelectorAll('.forge-sidebar nav button.studio-nav-item')].filter(button => (button.getAttribute('aria-label') || button.textContent.trim()) === 'Settings'); if (settings.length !== 1) return false; settings[0].click(); return true; })()",
                "returnByValue": true,
            }),
            deadline,
        )?;
        if navigation.pointer("/result/value").and_then(Value::as_bool) != Some(true) {
            return Err("Studio Settings navigation was unavailable.".into());
        }
        assert_ui(
            cdp,
            "(() => { const btn = [...document.querySelectorAll('[aria-label=\"Settings categories\"] button')].find(b => b.textContent.includes('AI Provider')); if (!btn) return false; btn.click(); return true; })()",
            deadline,
        )?;
        wait_for_dom_text(cdp, "settings-provider-picker", "Antigravity", deadline)?;
        evaluate(
            cdp,
            "(() => { const picker = document.querySelector('[data-testid=settings-provider-picker]'); picker.value = 'agy_acp'; picker.dispatchEvent(new Event('change', { bubbles:true })); })()",
            deadline,
        )?;
        wait_for_dom_text(cdp, "load-acp-models", "Load available models", deadline)?;
        click_testid(cdp, "load-acp-models", deadline)?;
        wait_for_acp_model_and_reasoning(cdp, "Antigravity", deadline)?;
        let selected = cdp.send_command(
            "Runtime.evaluate",
            json!({
                "expression": r#"(() => {
                    const reasoning = document.querySelector('select[data-testid="provider-reasoning-select"]');
                    const choice = [...reasoning.options].find(option => !option.disabled && option.value);
                    if (!choice) return null;
                    reasoning.value = choice.value;
                    reasoning.dispatchEvent(new Event('change', {bubbles: true}));
                    return choice.value;
                })()"#,
                "returnByValue": true,
            }),
            deadline,
        )?;
        let choice = selected
            .pointer("/result/value")
            .and_then(Value::as_str)
            .ok_or("No reasoning level was selectable in Studio.")?;
        cdp.send_command(
            "Runtime.evaluate",
            json!({
                "expression": "document.querySelector('#settings-provider').form.querySelector('button[type=submit]').click()",
                "returnByValue": true,
            }),
            deadline,
        )?;
        loop {
            let result = cdp.send_command(
                "Runtime.evaluate",
                json!({
                    "expression": "window.__TAURI_INTERNALS__.invoke('ipc_get_snapshot').then(snapshot => snapshot.provider.reasoning)",
                    "awaitPromise": true,
                    "returnByValue": true,
                }),
                deadline,
            )?;
            if result.pointer("/result/value").and_then(Value::as_str) == Some(choice) {
                break;
            }
            if Instant::now() >= deadline {
                return Err("Studio did not save the selected ACP reasoning level.".into());
            }
            thread::sleep(Duration::from_millis(100));
        }
        set_select(cdp, "settings-provider-picker", "codex_acp", deadline)?;
        wait_for_dom_text(cdp, "load-acp-models", "Load available models", deadline)?;
        click_testid(cdp, "load-acp-models", deadline)?;
        wait_for_acp_model_and_reasoning(cdp, "Codex", deadline)
    })
}

fn wait_for_acp_model_and_reasoning(
    cdp: &mut CdpClient,
    provider: &str,
    deadline: Instant,
) -> Result<(), String> {
    loop {
        let result = cdp.send_command(
            "Runtime.evaluate",
            json!({
                "expression": r#"(() => {
                    const models = document.querySelector('select[data-testid="provider-model-input"]');
                    const reasoning = document.querySelector('select[data-testid="provider-reasoning-select"]');
                    return (models?.options.length ?? 0) > 1 && (reasoning?.options.length ?? 0) > 1;
                })()"#,
                "returnByValue": true,
            }),
            deadline,
        )?;
        if result.pointer("/result/value").and_then(Value::as_bool) == Some(true) {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "Studio did not populate {provider} model and reasoning choices."
            ));
        }
        thread::sleep(Duration::from_millis(100));
    }
}

#[test]
#[ignore = "requires built Studio and the interactive Windows and Chrome save dialogs"]
fn studio_webview2_invoice_chat_reports_print_fault_and_repaired_rerun() -> Result<(), String> {
    run_studio_smoke(exercise_invoice_chat)
}

#[test]
#[ignore = "requires built Studio and an interactive Windows desktop"]
fn studio_webview2_platform_ipc_uses_frontend_contracts() -> Result<(), String> {
    run_studio_smoke(exercise_platform_ipc)
}

#[test]
#[ignore = "requires built Studio and an interactive Windows desktop"]
fn studio_webview2_library_lookup_runs_offline() -> Result<(), String> {
    run_studio_smoke(|cdp, deadline| {
        wait_for_dom_text(cdp, "project-chat", "QA Chat", deadline)?;
        let response = cdp.send_command(
            "Runtime.evaluate",
            json!({
                "awaitPromise": true,
                "returnByValue": true,
                "expression": r#"(async () => {
                    const result = await window.__TAURI_INTERNALS__.invoke(
                        'ipc_orchestrate_turn', { prompt: '/library INV-01' }
                    );
                    return result.agents.includes('knowledge')
                        && result.reply.length > 0
                        && result.tool_trace.some(call => call.tool_name === 'search_knowledge' && call.ok);
                })()"#
            }),
            deadline,
        )?;
        if response.pointer("/result/value") != Some(&json!(true)) {
            return Err(format!("Unexpected Studio library response: {response:?}"));
        }
        Ok(())
    })
}

#[test]
#[ignore = "requires built Studio and an interactive Windows desktop"]
fn studio_webview2_pdf_upload_reports_quality_and_page_provenance() -> Result<(), String> {
    let fixture = crate::gitops::clone::DisposableCloneDir::create(None)
        .map_err(|error| error.to_string())?;
    let pdf = fixture.path().join("Synthetic Returns.pdf");
    fs::write(
        &pdf,
        include_bytes!("../fixtures/pdf/synthetic-returns.pdf"),
    )
    .map_err(|error| format!("Could not stage synthetic PDF: {error}"))?;
    let test_report = fixture.path().join("Synthetic Test Results.txt");
    fs::write(&test_report, "Synthetic test result: RAVEN715 passed.")
        .map_err(|error| format!("Could not stage synthetic results: {error}"))?;
    let workspace = crate::workspace::register(fixture.path())?;
    run_studio_smoke(|cdp, deadline| {
        wait_for_dom_text(cdp, "project-chat", "QA Chat", deadline)?;
        evaluate(
            cdp,
            &format!(
                "localStorage.setItem('qa-forge.code-workspace', {})",
                json!(workspace.id)
            ),
            deadline,
        )?;
        cdp.send_command("Page.reload", json!({}), deadline)?;
        wait_for_dom_text(cdp, "project-chat", "Report knowledge", deadline)?;
        assert_ui(
            cdp,
            r#"(() => {
                const panel = document.querySelector('[data-testid=project-chat] details');
                if (!panel?.querySelector('summary')?.textContent.includes('Report knowledge')) return false;
                panel.open = true;
                return true;
            })()"#,
            deadline,
        )?;
        let document = cdp.send_command("DOM.getDocument", json!({}), deadline)?;
        let root = document
            .pointer("/root/nodeId")
            .and_then(Value::as_u64)
            .ok_or_else(|| format!("Missing Studio DOM root: {document}"))?;
        let matching = cdp.send_command(
            "DOM.querySelectorAll",
            json!({
                "nodeId": root,
                "selector": "[data-testid=project-chat] input[type=file][name=report][accept*='.pdf']",
            }),
            deadline,
        )?;
        let node_id = match matching.get("nodeIds").and_then(Value::as_array) {
            Some(ids) if ids.len() == 1 => &ids[0],
            _ => return Err(format!("Expected one Studio PDF file input: {matching}")),
        };
        cdp.send_command(
            "DOM.setFileInputFiles",
            json!({"nodeId": node_id, "files": [pdf, test_report]}),
            deadline,
        )?;
        assert_ui(
            cdp,
            r#"(() => {
                const file = document.querySelector('[data-testid=project-chat] input[name=report]');
                const form = file?.form;
                const submit = form?.querySelector('button[type=submit]');
                const type = form?.querySelector('select[aria-label="Type for Synthetic Test Results.txt"]');
                if (!file?.multiple || file.files.length !== 2 || !type || !submit || submit.disabled
                    || [...form.querySelectorAll('input[name=gemini]')].some(input => input.checked)) return false;
                type.value = 'test_report';
                type.dispatchEvent(new Event('change', { bubbles: true }));
                setTimeout(() => submit.click(), 0);
                return true;
            })()"#,
            deadline,
        )?;
        let quality = cdp.send_command(
            "Runtime.evaluate",
            json!({
                "awaitPromise": true,
                "returnByValue": true,
                "expression": r#"new Promise(resolve => {
                    const panel = document.querySelector('[data-testid=project-chat] details');
                    const observer = new MutationObserver(read);
                    observer.observe(panel, {subtree: true, childList: true, characterData: true});
                    function read() {
                        const quality = panel.querySelector('[data-testid=import-quality-report]');
                        const status = panel.querySelector(':scope > div > [role=status]');
                        if (!quality) return;
                        observer.disconnect();
                        resolve({quality: quality?.innerText, status: status?.innerText});
                    }
                    read();
                })"#,
            }),
            deadline,
        )?;
        let quality_text = quality
            .pointer("/result/value/quality")
            .and_then(Value::as_str)
            .unwrap_or_default();
        for expected in [
            "Document: Synthetic Returns.pdf",
            "Status: Partial",
            "Pages: 2/3 extracted",
            "Review required: 1",
            "Requirements: 2",
            "Page 3 appears to be scanned or image-only",
        ] {
            if !quality_text.contains(expected) {
                return Err(format!(
                    "Studio PDF quality report missing {expected:?}: {quality}"
                ));
            }
        }
        let search = cdp.send_command(
            "Runtime.evaluate",
            json!({
                "awaitPromise": true,
                "returnByValue": true,
                "expression": format!(
                    "window.__TAURI_INTERNALS__.invoke('ipc_search_knowledge_reports', {{id: {}, question: 'AMBER921 receipt verification', gemini: false}})",
                    json!(workspace.id)
                ),
            }),
            deadline,
        )?;
        if !search
            .pointer("/result/value")
            .and_then(Value::as_array)
            .is_some_and(|hits| {
                hits.iter().any(|hit| {
                    hit["text"]
                        .as_str()
                        .is_some_and(|text| text.contains("BR-202") && text.contains("AMBER921"))
                        && hit["source_ref"]
                            .as_str()
                            .is_some_and(|source| source.starts_with("Synthetic Returns.pdf p.2:"))
                })
            })
        {
            return Err(format!(
                "Missing PDF page 2 provenance in Studio search: {search}"
            ));
        }
        wait_for_dom_text(cdp, "report-documents", "Documents (2)", deadline)?;
        assert_ui(
            cdp,
            r#"(() => {
                const library = document.querySelector('[data-testid=report-documents]');
                const row = [...library.querySelectorAll('li')].find(item => item.textContent.includes('Synthetic Test Results.txt'));
                if (!row?.textContent.includes('Test report')) return false;
                row.querySelector('button').click();
                return true;
            })()"#,
            deadline,
        )?;
        assert_ui(
            cdp,
            r#"(() => {
                const input = document.querySelector('input[aria-label="Document name"]');
                if (!input) return false;
                Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(input, 'Renamed Test Results.txt');
                input.dispatchEvent(new Event('input', { bubbles: true }));
                setTimeout(() => input.form.requestSubmit(), 0);
                return true;
            })()"#,
            deadline,
        )?;
        wait_for_dom_text(
            cdp,
            "report-documents",
            "Renamed Test Results.txt",
            deadline,
        )?;
        assert_ui(
            cdp,
            r#"(() => {
                const library = document.querySelector('[data-testid=report-documents]');
                const row = [...library.querySelectorAll('li')].find(item => item.textContent.includes('Renamed Test Results.txt'));
                const replace = [...row.querySelectorAll('button')].find(item => item.textContent === 'Replace file');
                replace.click();
                return true;
            })()"#,
            deadline,
        )?;
        assert_ui(
            cdp,
            r#"(() => {
                const replacement = document.querySelector('input[aria-label="Replacement file"]');
                if (!replacement) return false;
                const files = new DataTransfer();
                files.items.add(new File(['Updated synthetic test: JASPER308 passed.'], 'updated-results.txt'));
                replacement.files = files.files;
                replacement.dispatchEvent(new Event('change', { bubbles: true }));
                setTimeout(() => replacement.form.requestSubmit(), 0);
                return true;
            })()"#,
            deadline,
        )?;
        wait_for_dom_text(cdp, "report-documents", "2 versions", deadline)?;
        cdp.send_command("Page.reload", json!({}), deadline)?;
        wait_for_dom_text(cdp, "project-chat", "Report knowledge", deadline)?;
        assert_ui(
            cdp,
            r#"(() => {
                const library = document.querySelector('[data-testid=report-documents]');
                if (!library) return false;
                library.closest('details').open = true;
                return true;
            })()"#,
            deadline,
        )?;
        wait_for_dom_text(
            cdp,
            "report-documents",
            "Renamed Test Results.txt",
            deadline,
        )?;
        assert_ui(
            cdp,
            r#"(() => {
                const library = document.querySelector('[data-testid=report-documents]');
                const row = [...library.querySelectorAll('li')].find(item => item.textContent.includes('Renamed Test Results.txt'));
                const remove = [...row.querySelectorAll('button')].find(item => item.textContent === 'Delete');
                remove.click();
                return true;
            })()"#,
            deadline,
        )?;
        assert_ui(
            cdp,
            r#"(() => {
                const dialog = document.querySelector('[role=alertdialog]');
                const button = [...dialog.querySelectorAll('button')].find(item => item.textContent === 'Delete document');
                button.click();
                return true;
            })()"#,
            deadline,
        )?;
        wait_for_dom_text(cdp, "report-documents", "Documents (1)", deadline)?;
        assert_ui(
            cdp,
            r#"(() => {
                const library = document.querySelector('[data-testid=report-documents]');
                return library.textContent.includes('Synthetic Returns.pdf') && !library.textContent.includes('Renamed Test Results.txt');
            })()"#,
            deadline,
        )?;
        Ok(())
    })
}

#[test]
#[ignore = "requires built Studio and an interactive Windows desktop"]
fn studio_webview2_report_knowledge_and_responsive_chat() -> Result<(), String> {
    let fixture = crate::gitops::clone::DisposableCloneDir::create(None)
        .map_err(|error| error.to_string())?;
    let a = fixture.path().join("report-a");
    let b = fixture.path().join("report-b");
    fs::create_dir_all(&a).map_err(|error| error.to_string())?;
    fs::create_dir_all(&b).map_err(|error| error.to_string())?;
    fs::write(a.join("README.md"), "# Synthetic report intake fixture")
        .map_err(|error| error.to_string())?;
    let git = |args: &[&str]| {
        let output = crate::gitops::func_diff::run_sanitized_git(
            &a,
            &args.iter().map(|arg| (*arg).into()).collect::<Vec<_>>(),
            4096,
        )?;
        if output.exit_code == Some(0) {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&output.stderr).into_owned())
        }
    };
    git(&["init", "--initial-branch=main"])?;
    let commit = |subject| {
        git(&[
            "-c",
            "user.name=Synthetic QA",
            "-c",
            "user.email=qa@example.invalid",
            "-c",
            "commit.gpgSign=false",
            "-c",
            "core.hooksPath=NUL",
            "commit",
            "-m",
            subject,
        ])
    };
    git(&["add", "README.md"])?;
    commit("Baseline report fixture")?;
    git(&["checkout", "-b", "candidate"])?;
    fs::write(
        a.join("App.tsx"),
        r#"export const App = () => <button data-testid="quote">Violet quote</button>;"#,
    )
    .map_err(|error| error.to_string())?;
    git(&["add", "App.tsx"])?;
    commit("Add violet quote control")?;
    let a = crate::workspace::register(&a)?.id;
    let b = crate::workspace::register(&b)?.id;
    run_studio_smoke(|cdp, deadline| {
        let response = cdp.send_command(
            "Runtime.evaluate",
            json!({
                "awaitPromise": true,
                "returnByValue": true,
                "expression": format!(r#"(async () => {{
                    const a = {};
                    const b = {};
                    const ipc = (method, args) => window.__TAURI_INTERNALS__.invoke(method, args);
                    const drafts = await ipc('ipc_index_project_reports', {{ id: a }});
                    const receipt = await ipc('ipc_import_knowledge_report', {{
                        id: a, name: 'Checkout.md', kind: 'business_analysis',
                        text: 'Synthetic invoices require a violet reference.', geminiTestData: false
                    }});
                    const receiptB = await ipc('ipc_import_knowledge_report', {{
                        id: b, name: 'refund.md', kind: 'business_analysis',
                        text: 'Asterplum purchases qualify for a refund through day 21. Code AMBER921.', geminiTestData: false
                    }});
                    const [hits, other] = await Promise.all(
                        [a, b].map(id => ipc('ipc_search_knowledge_reports', {{ id, question: 'violet reference', gemini: false }}))
                    );
                    const codex = await ipc('ipc_set_provider_policy', {{ provider: 'codex_acp', model: null, allowCloud: false }});
                    const api = await ipc('ipc_set_provider_policy', {{ provider: 'gemini', model: null, allowCloud: false }});
                    localStorage.setItem('qa-forge.code-workspace', a);
                    return drafts.length === 2 && hits.some(hit => hit.sha256 === receipt.sha256
                        && hit.start_line === 1 && hit.text.includes('violet reference')) && other.length === 0
                        && !!receiptB.sha256
                        && codex.provider === 'codex_acp' && api.provider === 'gemini';
                }})()"#, json!(a), json!(b))
            }),
            deadline,
        )?;
        if response.pointer("/result/value") != Some(&json!(true)) {
            return Err(format!("Unexpected Studio report response: {response:?}"));
        }
        cdp.send_command("Page.reload", json!({}), deadline)?;
        wait_for_dom_text(cdp, "project-chat", "Report knowledge", deadline)?;
        for width in [390, 768, 1024, 1440] {
            cdp.send_command(
                "Emulation.setDeviceMetricsOverride",
                json!({"width": width, "height": 900, "deviceScaleFactor": 1, "mobile": false}),
                deadline,
            )?;
            assert_ui(
                cdp,
                r#"(() => {
                const chat = document.querySelector('[data-testid=project-chat]');
                const panel = chat?.querySelector('details');
                if (!panel) return false;
                panel.open = true;
                const input = chat.querySelector('[data-testid=project-chat-input]');
                return !!input && input.getBoundingClientRect().width > 200 && chat.scrollWidth <= chat.clientWidth + 1;
            })()"#,
                deadline,
            )?;
        }
        set_react_input_value(
            cdp,
            "project-chat-input",
            "What are the business requirements for violet invoices?",
            deadline,
        )?;
        click_testid(cdp, "project-chat-send", deadline)?;
        wait_for_dom_text(
            cdp,
            "project-chat",
            "Synthetic invoices require a violet reference.",
            deadline,
        )?;
        wait_for_dom_text(cdp, "project-chat", "Checkout.md", deadline)?;
        cdp.send_command("Page.reload", json!({}), deadline)?;
        wait_for_dom_text(
            cdp,
            "project-chat",
            "Synthetic invoices require a violet reference.",
            deadline,
        )?;
        // B6: Draft in Alpha, switch to Beta, verify 21 days (AMBER921), then return to Alpha.
        set_react_input_value(
            cdp,
            "project-chat-input",
            "Draft tests for that rule",
            deadline,
        )?;
        click_testid(cdp, "project-chat-send", deadline)?;
        wait_for_dom_text(cdp, "project-chat", "[R1]", deadline)?;
        let _ = cdp.send_command(
            "Runtime.evaluate",
            json!({
                "returnByValue": true,
                "expression": format!("localStorage.setItem('qa-forge.code-workspace', {}); true", json!(b))
            }),
            deadline,
        )?;
        cdp.send_command("Page.reload", json!({}), deadline)?;
        wait_for_dom_text(cdp, "project-chat", "Report knowledge", deadline)?;
        set_react_input_value(
            cdp,
            "project-chat-input",
            "How long do I have to return an Asterplum purchase?",
            deadline,
        )?;
        click_testid(cdp, "project-chat-send", deadline)?;
        wait_for_dom_text(cdp, "project-chat", "AMBER921", deadline)?;
        let _ = cdp.send_command(
            "Runtime.evaluate",
            json!({
                "returnByValue": true,
                "expression": format!("localStorage.setItem('qa-forge.code-workspace', {}); true", json!(a))
            }),
            deadline,
        )?;
        cdp.send_command("Page.reload", json!({}), deadline)?;
        wait_for_dom_text(
            cdp,
            "project-chat",
            "Synthetic invoices require a violet reference.",
            deadline,
        )?;
        set_react_input_value(
            cdp,
            "project-chat-input",
            "Test candidate commit from main to candidate",
            deadline,
        )?;
        click_testid(cdp, "project-chat-send", deadline)?;
        wait_for_dom_text(cdp, "project-chat", "Copy QA report path", deadline)?;
        wait_for_dom_text(cdp, "project-chat", "Add violet quote control", deadline)?;
        wait_for_dom_text(cdp, "project-chat", "Candidate execution", deadline)?;
        Ok(())
    })
}

#[test]
#[ignore = "requires isolated embedded Studio test binary in QA_STUDIO_SMOKE_EXE and an interactive Windows desktop"]
fn studio_webview2_partial_agent_replies() -> Result<(), String> {
    use std::io::{BufRead, BufReader, Read, Write};
    let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|e| e.to_string())?;
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let endpoint = listener.local_addr().map_err(|e| e.to_string())?;
    run_studio_smoke_config(None, Some(endpoint), |cdp, deadline| {
        wait_for_dom_text(cdp, "project-chat", "QA Chat", deadline)?;
        click_testid(cdp, "nav-test-runs", deadline)?;
        click_testid(cdp, "workspace-specialists", deadline)?;
        for (specialist, reason) in [(true, "HTTP 400"), (false, "no answer")] {
            if specialist {
                assert_ui(
                    cdp,
                    "!!document.querySelector('[data-testid=specialist-input]')",
                    deadline,
                )?;
                set_react_input_value(
                    cdp,
                    "specialist-input",
                    "@qe Find the approved rules",
                    deadline,
                )?;
                click_testid(cdp, "specialist-send", deadline)?;
            } else {
                click_testid(cdp, "nav-test-runs", deadline)?;
                click_testid(cdp, "workspace-examples", deadline)?;
                wait_for_dom_text(cdp, "studio-app-ready", "Invoice Print", deadline)?;
                set_select(cdp, "invoice-target-picker", "web-fixture", deadline)?;
                wait_for_dom_text(cdp, "chat-panel", "QA Chat", deadline)?;
                send_chat(cdp, "Find the approved rules", deadline)?;
            }
            for followup in [false, true] {
                let stop = deadline.min(Instant::now() + Duration::from_secs(7));
                let mut stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(e)
                            if e.kind() == std::io::ErrorKind::WouldBlock
                                && Instant::now() < stop =>
                        {
                            thread::sleep(Duration::from_millis(15))
                        }
                        _ => {
                            return Err(format!(
                                "Missing loopback request specialist={specialist} followup={followup}"
                            ));
                        }
                    }
                };
                let io = |e: std::io::Error| e.to_string();
                stream.set_nonblocking(false).map_err(io)?;
                stream
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .map_err(io)?;
                let mut reader = BufReader::new(&stream);
                let mut length = None;
                for line in reader.by_ref().lines() {
                    let line = line.map_err(io)?;
                    if line.is_empty() {
                        break;
                    }
                    if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = n.trim().parse::<usize>().ok();
                    }
                }
                let mut buf = vec![
                    0;
                    length
                        .filter(|n| *n <= 256 * 1024)
                        .ok_or("Missing or oversized body")?
                ];
                reader.read_exact(&mut buf).map_err(io)?;
                let request: Value = serde_json::from_slice(&buf).map_err(|e| e.to_string())?;
                let (status, body) = if !followup {
                    if !request["tools"].as_array().is_some_and(|tools| {
                        tools
                            .iter()
                            .any(|t| t["function"]["name"] == "search_knowledge")
                    }) {
                        return Err("Approved lookup missing from request".into());
                    }
                    (
                        "200 OK",
                        json!({"choices":[{"message":{"tool_calls":[{"type":"function","id":"rule-7","function":{"name":"search_knowledge","arguments":r#"{"query":"invoice-fixture"}"#}}]}}]}),
                    )
                } else {
                    let result = request["messages"]
                        .as_array()
                        .and_then(|rows| rows.last())
                        .ok_or("Missing follow-up")?;
                    let evidence = result["content"].as_str().unwrap_or_default();
                    if result["tool_call_id"] != "rule-7"
                        || !evidence.contains("INV-01")
                        || evidence.contains("INV-02")
                    {
                        return Err("Incorrect approved evidence".into());
                    }
                    if specialist {
                        ("400 Bad Request", json!({"error":"DO_NOT_SHOW_RESPONSE"}))
                    } else {
                        ("200 OK", json!({"choices":[{"message":{"content":""}}]}))
                    }
                };
                let body = body.to_string();
                write!(stream,"HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).map_err(io)?;
            }
            let container = if specialist {
                ".forge-specialist-log"
            } else {
                "[data-testid=chat-messages]"
            };
            assert_ui(
                cdp,
                &format!(
                    r#"(() => {{
                const log=document.querySelector('{container}');
                const get=id=>log?.querySelector('[data-testid='+id+']')?.innerText || '';
                return get('agent-failure').includes('Provider failure') && get('agent-failure').includes('{reason}')
                  && get('agent-partial').includes('Partial evidence') && get('agent-partial').includes('INV-01')
                  && ['rule-7','Matches found','Approved'].every(x=>get('agent-trace').includes(x))
                  && !/invoice-fixture|DO_NOT_SHOW_RESPONSE|INV-02|No matches|Passed|arguments/.test(log.innerHTML);
            }})()"#
                ),
                deadline,
            )?;
            eprintln!(
                "R2 specialist={specialist} failure={reason} requests=2 partial=true approved=true id=true safe=true"
            );
        }
        thread::sleep(Duration::from_millis(250));
        if listener.accept().is_ok() {
            return Err("Unexpected automatic replay".into());
        }
        Ok(())
    })
}

fn run_studio_smoke(
    check: impl FnOnce(&mut CdpClient, Instant) -> Result<(), String>,
) -> Result<(), String> {
    run_studio_smoke_with_erp(None, check)
}

fn run_studio_smoke_with_erp(
    isolated_erp: Option<&Path>,
    check: impl FnOnce(&mut CdpClient, Instant) -> Result<(), String>,
) -> Result<(), String> {
    run_studio_smoke_config(isolated_erp, None, check)
}

fn run_studio_smoke_config(
    isolated_erp: Option<&Path>,
    loopback: Option<std::net::SocketAddr>,
    check: impl FnOnce(&mut CdpClient, Instant) -> Result<(), String>,
) -> Result<(), String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    if loopback.is_some() && std::env::var_os("QA_STUDIO_SMOKE_EXE").is_none() {
        return Err("Set QA_STUDIO_SMOKE_EXE to the isolated test binary".into());
    }
    let exe = std::env::var_os("QA_STUDIO_SMOKE_EXE")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("studio/src-tauri/target/debug/qa-forge-studio.exe"));
    if !exe.is_file() {
        return Err(
            "build Studio with embedded frontend assets before running the smoke test".into(),
        );
    }
    let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|err| err.to_string())?;
    let port = listener.local_addr().map_err(|err| err.to_string())?.port();
    let nonce = format!("Studio-Smoke-{}-{port}", std::process::id());
    let title = format!("QA Forge Studio {nonce}");
    let profile_root = runtime::resolve_qa_data_subdir("studio-smoke")?;
    fs::create_dir_all(&profile_root).map_err(|err| err.to_string())?;
    let profile = fs::canonicalize(profile_root)
        .map_err(|err| err.to_string())?
        .join(&nonce);
    fs::create_dir(&profile).map_err(|err| err.to_string())?;

    let mut command = Command::new(exe);
    runtime::apply_sanitized_env(&mut command);
    if let Some(address) = loopback {
        command
            .args([
                "--ignored",
                "--exact",
                "r2_loopback_studio",
                "--test-threads=1",
            ])
            .env("QA_LOCAL_API_BASE", format!("http://{address}/v1"))
            .env("QA_AI_ALLOW_CLOUD", "false");
    } else {
        if std::env::var_os("QA_STUDIO_REHAB_PROVIDER").is_some() {
            command.env("QA_AI_ALLOWED_DATA_CLASSES", "conversation,synthetic");
            if let Some(log) = std::env::var_os("QA_STUDIO_REHAB_LOG") {
                command
                    .env("QA_STUDIO_LOGS", "1")
                    .env("QA_STUDIO_LOG_FILE", log);
            }
        }
        if std::env::var_os("QA_STUDIO_VERIFY_AGENT_REPLAY").is_some()
            && std::env::var_os("QA_STUDIO_VERIFY_GEMINI").is_some()
        {
            command.env("QA_AI_ALLOW_CLOUD", "true");
        }
        if let Some(project) = std::env::var_os("QA_STUDIO_VERIFY_ERP_RUNTIME") {
            command.env("QA_AI_ALLOW_CLOUD", "true");
            if std::env::var_os("QA_STUDIO_VERIFY_ERP_LOGIN").is_none() {
                command.env("QA_ERP_TEST_PROJECT", project);
            }
        }
        if let Some(project) = isolated_erp {
            command
                .env("QA_ERP_TEST_PROJECT", project)
                .env("QA_AI_ALLOW_CLOUD", "false");
        }
    }
    command
        .env("QA_STUDIO_CDP_PORT", port.to_string())
        .env("QA_STUDIO_SMOKE_NONCE", &nonce)
        .env("WEBVIEW2_USER_DATA_FOLDER", &profile)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    runtime::configure_detached_stdio_and_flags(&mut command);
    drop(listener);
    let mut child = command.spawn().map_err(|err| {
        let _ = fs::remove_dir(&profile);
        err.to_string()
    })?;
    let Some(start_id) = runtime::process_start_identity(child.id()) else {
        let _ = child.kill();
        let _ = child.wait();
        return Err("Studio process creation identity unavailable".into());
    };
    let mut host = StudioHost {
        child: Some(child),
        start_id,
    };

    let deadline = Instant::now() + Duration::from_secs(70);
    let result = (|| {
        let mut cdp =
            browser::attach_webview2_cdp(port, "http://tauri.localhost/", &title, deadline)?;
        check(&mut cdp, deadline)
    })();

    let closed = host.close();
    let cleanup_error = if !closed {
        Some("Studio process tree cleanup could not be verified")
    } else if !remove_studio_smoke_profile(&profile) {
        Some("Studio smoke profile cleanup could not be verified")
    } else {
        None
    };
    match (result, cleanup_error) {
        (Err(error), Some(cleanup)) => Err(format!("{error}; {cleanup}")),
        (Ok(()), Some(cleanup)) => Err(cleanup.into()),
        (result, None) => result,
    }
}

fn remove_studio_smoke_profile(profile: &Path) -> bool {
    // WebView2 can retain profile file handles after process termination.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match fs::canonicalize(profile) {
            Ok(path) if path == profile => {
                if browser::remove_profile_dir_with_retry(profile) {
                    return true;
                }
            }
            Ok(_) => return false,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return matches!(fs::symlink_metadata(profile), Err(err) if err.kind() == std::io::ErrorKind::NotFound);
            }
            Err(_) => {}
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(80));
    }
}

fn exercise_platform_ipc(cdp: &mut CdpClient, deadline: Instant) -> Result<(), String> {
    wait_for_dom_text(cdp, "project-chat", "QA Chat", deadline)?;
    assert_ui(
        cdp,
        "document.querySelector('[data-testid=invoice-target-picker]') === null",
        deadline,
    )?;
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/web");
    let folder = serde_json::to_value(crate::workspace::register(&fixture)?)
        .map_err(|err| err.to_string())?;
    let folder_id = folder["id"].to_string();
    if let Some(project) = std::env::var_os("QA_STUDIO_VERIFY_ERP_RUNTIME") {
        let project = crate::workspace::register(Path::new(&project))?;
        evaluate(
            cdp,
            &format!(
                "localStorage.setItem('qa-forge.code-workspace', {})",
                json!(project.id)
            ),
            deadline,
        )?;
        cdp.send_command("Page.reload", json!({}), deadline)?;
        wait_for_dom_text(cdp, "project-chat", "What should I verify?", deadline)?;
        if std::env::var_os("QA_STUDIO_VERIFY_ERP_INVENTORY").is_some() {
            set_react_input_value(
                cdp,
                "project-chat-input",
                "Check the chatbot can check the inventory details",
                deadline,
            )?;
            click_testid(cdp, "project-chat-send", deadline)?;
            wait_for_dom_text(
                cdp,
                "project-chat-workflow",
                "Plan and execution details",
                deadline,
            )?;
            assert_ui(
                cdp,
                "(() => {const panel = document.querySelector('[data-testid=project-chat-workflow]'); const text = panel?.textContent ?? ''; return text.includes('BA evidence MCP tool `get_inventory`') && text.includes('The chat result matched all four values') && text.includes('Verify inventory was unchanged') && !text.includes('Place an order through the assistant') && !!panel.querySelector('img[alt*=inventory]');})()",
                deadline,
            )?;
            return Ok(());
        }
        if std::env::var_os("QA_STUDIO_VERIFY_ERP_CHAT").is_some() {
            set_react_input_value(
                cdp,
                "project-chat-input",
                "Check the chatbot can order a product",
                deadline,
            )?;
            click_testid(cdp, "project-chat-send", deadline)?;
            wait_for_dom_text(
                cdp,
                "project-chat-workflow",
                "Plan and execution details",
                deadline,
            )?;
            assert_ui(
                cdp,
                "(() => {const panel = document.querySelector('[data-testid=project-chat-workflow]'); const rows = panel?.querySelector('[aria-label=\"Executed checks\"]')?.textContent ?? ''; return rows.includes('Place an order through the assistantpassed') && rows.includes('Verify the assistant order reduced stockpassed') && !rows.includes('Submit the order through the app form') && !rows.includes('Find the persisted order') && !!panel.querySelector('img[alt*=receipt]');})()",
                deadline,
            )?;
            return Ok(());
        }
        if std::env::var_os("QA_STUDIO_VERIFY_ERP_LOGIN").is_some() {
            set_react_input_value(
                cdp,
                "project-chat-input",
                "Can you tell me the password and username for forge-qa-admin?",
                deadline,
            )?;
            click_testid(cdp, "project-chat-send", deadline)?;
            wait_for_dom_text(
                cdp,
                "project-chat-reply",
                "temporary test username",
                deadline,
            )?;
            assert_ui(
                cdp,
                "(() => {const reply = document.querySelector('[data-testid=project-chat-reply]'); return reply && !reply.querySelector('[data-testid=project-chat-tokens], [data-testid=project-chat-workflow]');})()",
                deadline,
            )?;
            set_react_input_value(
                cdp,
                "project-chat-input",
                "Check the login button",
                deadline,
            )?;
            click_testid(cdp, "project-chat-send", deadline)?;
            wait_for_dom_text(
                cdp,
                "project-chat-workflow",
                "Sign in with the synthetic account",
                deadline,
            )?;
            assert_ui(
                cdp,
                "(() => {const panel = document.querySelector('[data-testid=project-chat-workflow]'); const reply = panel?.closest('[data-testid=project-chat-reply]'); const rows = panel?.querySelectorAll('ul[aria-label=\"Executed checks\"] > li'); return reply?.textContent.includes('gemini-3.5-flash-lite') && reply.textContent.includes('3 passed') && rows?.length === 3 && rows[0].textContent.includes('empty login fields') && panel.textContent.includes('AI-01') && panel.querySelectorAll('img').length === 2 && !panel.querySelector('details[open]') && !reply.querySelector('[data-testid=project-chat-code]')?.closest('details').open; })()",
                deadline,
            )?;
            evaluate(
                cdp,
                "[...document.querySelectorAll('[data-testid=project-chat-workflow] summary')].find(summary => summary.textContent.startsWith('Screenshots')).click()",
                deadline,
            )?;
            assert_ui(
                cdp,
                "[...document.querySelectorAll('[data-testid=project-chat-workflow] img')].some(image => image.closest('details').open && image.naturalWidth > 0)",
                deadline,
            )?;
            return Ok(());
        }
        set_react_input_value(
            cdp,
            "project-chat-input",
            "Check login, create and search for an order or invoice, verify that stock quantity decreased, and check invoice printing with screenshots.",
            deadline,
        )?;
        click_testid(cdp, "project-chat-send", deadline)?;
        wait_for_dom_text(
            cdp,
            "project-chat-workflow",
            "Verify the stock decrement",
            deadline,
        )?;
        assert_ui(
            cdp,
            "(() => { const panel = document.querySelector('[data-testid=project-chat-workflow]'); const text = panel?.textContent ?? ''; const rows = [...panel.querySelectorAll('ul[aria-label=\"Executed checks\"] > li')]; return text.includes('Draft test cases') && rows[0]?.textContent.includes('Submit the order through the app form') && rows[0].textContent.includes('failed') && rows.some(row => row.textContent.includes('Verify the stock decrement') && row.textContent.includes('passed')) && text.includes('Print the invoice') && panel.querySelectorAll('img').length >= 3; })()",
            deadline,
        )?;
        return Ok(());
    }
    let response = cdp.send_command(
        "Runtime.evaluate",
        json!({
            "awaitPromise": true,
            "returnByValue": true,
            "expression": r#"(async () => {
                const invoke = (name, args = {}) => window.__TAURI_INTERNALS__.invoke(name, args);
                try {
                    const folderId = FOLDER_ID;
                    const [folder, quality, badFolder] = await Promise.all([
                        invoke('ipc_restore_code_folder', { id: folderId }),
                        invoke('ipc_code_quality_overview', { target: folderId }),
                        invoke('ipc_restore_code_folder', { id: '../unregistered' }).then(
                            () => false, error => String(error).includes('Invalid workspace ID'))
                    ]);
                    const [config, skills, catalog, telemetry, route, refusal] = await Promise.all([
                        invoke('ipc_mcp_config_snippet', { scope: 'support' }),
                        invoke('ipc_skills_list'),
                        invoke('ipc_mcp_tools_catalog'),
                        invoke('ipc_overview_telemetry'),
                        invoke('ipc_smart_route_prompt', { prompt: '@qe inspect the repository' }),
                        invoke('ipc_confirm_notify', { token: '18446744073709551615' }).then(
                            () => false, error => String(error).includes('REFUSED_UNCONFIRMED'))
                    ]);
                    return {
                        config: JSON.parse(config).mcpServers['qa-forge'].args.join(' '),
                        skills: skills.length > 0,
                        catalog: catalog.some(tool => tool.name === 'sec_git_secret_scan'),
                        telemetry: Number.isInteger(telemetry.defects_total),
                        route: route.destination === 'workspace' && route.agents.includes('qe'),
                        folder: folder.id === folderId && folder.inventory.packages.some(p => p.manifest === 'package.json')
                            && folder.analysis.structure.includes('src/main.tsx')
                            && folder.analysis.ba.includes('Workflow evidence in source'),
                        folderQuality: quality.files_scanned > 0 && !quality.gate_passed,
                        folderPicker: Array.from(document.querySelectorAll('button')).some(b => b.textContent.includes('Open Folder')),
                        badFolder,
                        refusal
                    };
                } catch (error) { return { error: String(error) }; }
            })()"#.replace("FOLDER_ID", &folder_id)
        }),
        deadline,
    )?;
    let result = response.pointer("/result/value");
    let expected = json!({
        "config": "mcp full --scope support",
        "skills": true,
        "catalog": true,
        "telemetry": true,
        "route": true,
        "folder": true,
        "folderQuality": true,
        "folderPicker": true,
        "badFolder": true,
        "refusal": true
    });
    if result != Some(&expected) {
        return Err(format!("Unexpected platform IPC result: {result:?}"));
    }
    exercise_studio_appearance(cdp, deadline)?;
    cdp.send_command("Emulation.clearDeviceMetricsOverride", json!({}), deadline)?;
    evaluate(
        cdp,
        &format!("localStorage.setItem('qa-forge.code-workspace', {folder_id})"),
        deadline,
    )?;
    cdp.send_command("Page.reload", json!({}), deadline)?;
    assert_ui(
        cdp,
        "(() => { const chat = document.querySelector('[data-testid=project-chat]'); const sub = chat?.querySelector('header p')?.textContent || ''; return !!chat && sub.includes('web') && !chat.textContent.includes('Restoring conversations'); })()",
        deadline,
    )?;
    evaluate(
        cdp,
        "(() => { const chat = document.querySelector('[data-testid=project-chat]'); if (chat && !chat.textContent.includes('What should I verify?')) { [...chat.querySelectorAll('button')].find(b => b.textContent.trim() === 'New chat')?.click(); } })()",
        deadline,
    )?;
    wait_for_dom_text(cdp, "project-chat", "What should I verify?", deadline)?;
    evaluate(
        cdp,
        "Array.from(document.querySelectorAll('.forge-sidebar nav button.studio-nav-item')).find(button => (button.getAttribute('aria-label') || button.textContent.trim()) === 'Overview').click()",
        deadline,
    )?;
    evaluate(
        cdp,
        "Array.from(document.querySelectorAll('.forge-view button')).find(button => button.textContent.trim() === 'Compare functions').click()",
        deadline,
    )?;
    assert_ui(
        cdp,
        "document.querySelector('[data-testid=project-chat-input]')?.value.includes('qe-function-diff') && !document.querySelector('.forge-specialist')",
        deadline,
    )?;
    click_testid(cdp, "workspace-project-files", deadline)?;
    wait_for_dom_text(cdp, "project-overview", "Project QA", deadline)?;
    wait_for_dom_text(cdp, "project-analysis", "file-structure.json", deadline)?;
    wait_for_dom_text(
        cdp,
        "project-analysis",
        "Workflow evidence in source",
        deadline,
    )?;
    assert_ui(
        cdp,
        "document.querySelector('#project-goal') !== null",
        deadline,
    )?;
    evaluate(
        cdp,
        r#"(() => {
        const goal = document.querySelector('#project-goal');
        Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value').set.call(goal, 'Show the inventory of the selected project.');
        goal.dispatchEvent(new Event('input', { bubbles: true }));
    })()"#,
        deadline,
    )?;
    click_testid(cdp, "project-run", deadline)?;
    wait_for_dom_text(cdp, "project-report", "test-cases.json", deadline)?;
    assert_ui(
        cdp,
        "document.querySelector('[data-testid=project-report]').textContent.includes('Show the inventory of the selected project.')",
        deadline,
    )?;
    evaluate(
        cdp,
        "document.querySelector('[data-testid=project-report]').parentElement.scrollIntoView({block:'nearest'})",
        deadline,
    )?;
    if std::env::var_os("QA_STUDIO_VERIFY_AGENT_REPLAY").is_some() {
        evaluate(
            cdp,
            "Array.from(document.querySelectorAll('.forge-sidebar nav button.studio-nav-item')).find(button => (button.getAttribute('aria-label') || button.textContent.trim()) === 'Test Runs').click()",
            deadline,
        )?;
        wait_for_dom_text(cdp, "project-chat", "What should I verify?", deadline)?;
        set_react_input_value(
            cdp,
            "project-chat-input",
            "Explain App and run WEB-FORM-001 with a screenshot and QA report",
            deadline,
        )?;
        click_testid(cdp, "project-chat-send", deadline)?;
        let until = deadline.min(Instant::now() + Duration::from_secs(35));
        loop {
            let result = evaluate(
                cdp,
                "(() => { const section = [...document.querySelectorAll('[data-testid=project-chat-workflow]')].at(-1); return { text: section?.textContent || '', image: !!section?.querySelector('img') }; })()",
                until,
            )?;
            let text = result["text"].as_str().unwrap_or("");
            if text.contains("approved_web_replay") {
                if !text.contains("synthetic fixture result")
                    || !text.contains("passed")
                    || result["image"] != true
                    || !text.contains("project_explain_source")
                {
                    return Err(format!(
                        "Agent replay did not produce its expected report and screenshot: {result}"
                    ));
                }
                return Ok(());
            }
            if Instant::now() >= until {
                return Err("Agent replay never returned a QA report.".into());
            }
            thread::sleep(Duration::from_millis(80));
        }
    }
    exercise_project_button_review(cdp, deadline)?;
    exercise_project_stop(cdp, deadline)?;
    set_react_input_value(cdp, "project-chat-input", "then explain App", deadline)?;
    click_testid(cdp, "project-chat-send", deadline)?;
    assert_ui(
        cdp,
        "[...document.querySelectorAll('[data-testid=project-chat-code]')].at(-1)?.textContent.includes('src/App.tsx') === true",
        deadline,
    )?;
    set_react_input_value(cdp, "project-chat-input", "then explain the code", deadline)?;
    click_testid(cdp, "project-chat-send", deadline)?;
    assert_ui(
        cdp,
        "(() => { const results = document.querySelectorAll('[data-testid=project-chat-code]'); return results.length >= 2 && [...results].at(-1).textContent.includes('src/App.tsx'); })()",
        deadline,
    )?;
    snapshot(cdp, "studio-project-ba", deadline)?;
    if let Some(project) = std::env::var_os("QA_STUDIO_VERIFY_LOCAL_PROJECT") {
        let registered = serde_json::to_value(crate::workspace::register(Path::new(&project))?)
            .map_err(|error| error.to_string())?;
        let id = registered["id"].to_string();
        let response = cdp.send_command("Runtime.evaluate", json!({
            "awaitPromise": true,
            "returnByValue": true,
            "expression": r#"(async () => {
                const id = PROJECT_ID;
                const invoke = window.__TAURI_INTERNALS__.invoke;
                try {
                    const [quality, git, refs] = await Promise.all([
                        invoke('ipc_code_quality_overview', { target: id }),
                        invoke('ipc_gitops_func_diff', { repoTarget: id, baseRev: 'HEAD~1', headRev: 'HEAD' }),
                        invoke('ipc_repo_lib_branches', { repoTarget: id })
                    ]);
                    return { sourceFiles: quality.files_scanned, lockfiles: quality.lockfiles_verified, refs: refs.length,
                        changedFiles: git.diff.changed_paths.length, changedFunctions: git.diff.functions.length,
                        authors: git.commits.filter(commit => commit.author && commit.authored_at).length, hasPatch: git.patch.startsWith('diff --git') };
                } catch (error) { return { error: String(error) }; }
            })()"#.replace("PROJECT_ID", &id)
        }), deadline)?;
        let result = response
            .pointer("/result/value")
            .ok_or("Selected-project checks returned no result")?;
        if result["sourceFiles"].as_u64().unwrap_or(0) == 0
            || result["lockfiles"].as_u64().unwrap_or(0) == 0
            || !result["changedFiles"].is_u64()
            || result["refs"].as_u64().unwrap_or(0) == 0
            || result["authors"].as_u64().unwrap_or(0) == 0
            || result["hasPatch"].as_bool() != Some(true)
        {
            return Err(format!("Unexpected selected-project results: {result}"));
        }
        eprintln!("Selected-project checks: {result}");
        if Path::new(&project).ends_with("spil-mini-erp") {
            let response = cdp.send_command("Runtime.evaluate", json!({
                "awaitPromise": true,
                "returnByValue": true,
                "expression": r#"(async () => {
                    const evidence = await window.__TAURI_INTERNALS__.invoke('ipc_explain_project',
                        { id: PROJECT_ID, question: 'Explain extract_parameters', focus: [] });
                    const fn = evidence.functions[0];
                    return {src: fn?.path, orderBranch: fn?.behavior.some(item => item.detail.includes('create_order') && item.detail.includes('quantity')),
                        calls: fn?.calls.length, tests: fn?.test_drafts.length};
                })()"#.replace("PROJECT_ID", &id)
            }), deadline)?;
            let result = response
                .pointer("/result/value")
                .ok_or("ERP explanation returned no result")?;
            if result["orderBranch"] != true
                || result["calls"].as_u64().unwrap_or(0) == 0
                || result["tests"].as_u64().unwrap_or(0) == 0
            {
                return Err(format!(
                    "ERP source explanation missed its branch evidence: {result}"
                ));
            }
            eprintln!("ERP source walkthrough: {result}");
            evaluate(
                cdp,
                &format!("localStorage.setItem('qa-forge.code-workspace', {id})"),
                deadline,
            )?;
            cdp.send_command("Page.reload", json!({}), deadline)?;
            wait_for_dom_text(cdp, "project-chat", "What should I verify?", deadline)?;
            set_react_input_value(cdp, "project-chat-input", "Review code quality", deadline)?;
            click_testid(cdp, "project-chat-send", deadline)?;
            wait_for_dom_text(cdp, "project-chat-code", "itemsJson", deadline)?;
            assert_ui(
                cdp,
                "(() => { const reply = document.querySelector('[data-testid=project-chat-reply]'); return reply?.textContent.includes('Parser coverage gap') && reply.textContent.includes('extract_parameters') && reply.textContent.includes('quantity'); })()",
                deadline,
            )?;
        }
    }
    if let Ok(imports) = std::env::var("QA_STUDIO_VERIFY_PUBLIC_IMPORT") {
        evaluate(
            cdp,
            "Array.from(document.querySelectorAll('.forge-sidebar nav button.studio-nav-item')).find(button => (button.getAttribute('aria-label') || button.textContent.trim()) === 'Chat').click()",
            deadline,
        )?;
        click_testid(cdp, "workspace-project-files", deadline)?;
        verify_project_import(
            cdp,
            "https://github.com/octocat/Hello-World",
            "repository-Hello-World",
            deadline,
        )?;
        if imports == "all" {
            verify_project_import(
                cdp,
                "https://dev.azure.com/jansenmarco95/Master/_git/ContributionGrading",
                "repository-ContributionGrading",
                deadline,
            )?;
        }
    }
    Ok(())
}

fn exercise_project_stop(cdp: &mut CdpClient, deadline: Instant) -> Result<(), String> {
    use std::io::{Read, Write};
    use std::sync::mpsc::channel;

    let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|error| error.to_string())?;
    listener
        .set_nonblocking(true)
        .map_err(|error| error.to_string())?;
    let url = format!(
        "http://{}/stop",
        listener.local_addr().map_err(|error| error.to_string())?
    );
    let (arrived, arrival) = channel();
    let (release, released) = channel();
    let server = thread::spawn(move || -> Result<(), String> {
        let accept_deadline = Instant::now() + Duration::from_secs(5);
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(error)
                    if error.kind() == std::io::ErrorKind::WouldBlock
                        && Instant::now() < accept_deadline =>
                {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(error) => return Err(error.to_string()),
            }
        };
        stream
            .set_nonblocking(false)
            .map_err(|error| error.to_string())?;
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .map_err(|error| error.to_string())?;
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") && request.len() < 4096 {
            let mut byte = [0];
            stream
                .read_exact(&mut byte)
                .map_err(|error| error.to_string())?;
            request.push(byte[0]);
        }
        if !request.starts_with(b"GET /stop HTTP/1.1\r\n") {
            return Err("Unexpected request to cancellation fixture.".into());
        }
        arrived.send(()).map_err(|error| error.to_string())?;
        released
            .recv_timeout(Duration::from_secs(5))
            .map_err(|error| error.to_string())?;
        stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .map_err(|error| error.to_string())
    });
    let result = (|| {
        set_react_input_value(
            cdp,
            "project-chat-input",
            &format!("Check the local page at {url}"),
            deadline,
        )?;
        click_testid(cdp, "project-chat-send", deadline)?;
        arrival
            .recv_timeout(Duration::from_secs(4))
            .map_err(|error| error.to_string())?;
        wait_for_dom_text(
            cdp,
            "project-chat-progress",
            "Checking the supplied local page",
            deadline,
        )?;
        click_testid(cdp, "project-chat-stop", deadline)?;
        wait_for_dom_text(cdp, "project-chat-progress", "Stopping", deadline)?;
        release.send(()).map_err(|error| error.to_string())?;
        assert_ui(
            cdp,
            "(() => { const reply = [...document.querySelectorAll('[data-testid=project-chat-reply]')].at(-1); return reply?.textContent.includes('Stopped.') && reply.textContent.includes('0 model tokens') && !reply.textContent.includes('Saving QA artifacts') && !reply.textContent.includes('Rendering the page'); })()",
            deadline,
        )
    })();
    drop(release);
    let served = server.join().map_err(|_| "Cancellation fixture panicked")?;
    result?;
    served
}

fn exercise_project_button_review(cdp: &mut CdpClient, deadline: Instant) -> Result<(), String> {
    use std::io::{Read, Write};

    let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|err| err.to_string())?;
    listener
        .set_nonblocking(true)
        .map_err(|err| err.to_string())?;
    let url = format!(
        "http://{}/page",
        listener.local_addr().map_err(|err| err.to_string())?
    );
    let server = thread::spawn(move || -> std::io::Result<()> {
        let timeout = Instant::now() + Duration::from_secs(12);
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(err)
                    if err.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < timeout =>
                {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(err) => return Err(err),
            }
        };
        stream.set_nonblocking(false)?;
        stream.set_read_timeout(Some(Duration::from_secs(3)))?;
        let mut headers = Vec::new();
        while !headers.ends_with(b"\r\n\r\n") && headers.len() < 4096 {
            let mut byte = [0];
            stream.read_exact(&mut byte)?;
            headers.push(byte[0]);
        }
        if !headers.starts_with(b"GET /page HTTP/1.1\r\n") {
            return Err(std::io::Error::other(
                "The browser review sent an unexpected request.",
            ));
        }
        let html = "<button>Save draft</button><button></button>";
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            html.len(),
            html
        )
    });

    let result = (|| {
        evaluate(
            cdp,
            "Array.from(document.querySelectorAll('.forge-sidebar nav button.studio-nav-item')).find(button => (button.getAttribute('aria-label') || button.textContent.trim()) === 'Test Runs').click()",
            deadline,
        )?;
        wait_for_dom_text(cdp, "project-chat", "What should I verify?", deadline)?;
        let request = format!("Check button names at {url}");
        set_react_input_value(cdp, "project-chat-input", &request, deadline)?;
        click_testid(cdp, "project-chat-send", deadline)?;
        // Historical turns use the same reply test ID. Bind all evidence to this request.
        let probe = format!(
            r#"(() => {{
                const turns = [...document.querySelectorAll('article')]
                    .filter(turn => turn.firstElementChild?.textContent === {});
                if (turns.length !== 1) return false;
                const replies = turns[0].querySelectorAll(':scope > [data-testid=project-chat-reply]');
                if (replies.length !== 1) return false;
                const report = replies[0];
                const text = report.textContent;
                if (!text.includes('2 of 2 buttons inspected. 1 without an accessible name.')
                    || !text.includes('Save draft')
                    || !(text.includes('not run') || text.includes('Status unavailable'))
                    || !text.includes('QA.md')
                    || !report.querySelector('img')?.src.startsWith('data:image/png;base64,')) return false;
                report.scrollIntoView({{block:'nearest'}});
                return true;
            }})()"#,
            json!(request)
        );
        loop {
            if Instant::now() >= deadline {
                return Err(
                    "Timed out waiting for the button accessibility report and its evidence."
                        .into(),
                );
            }
            if evaluate(cdp, &probe, deadline)? == json!(true) {
                break;
            }
            thread::sleep(Duration::from_millis(80));
        }
        Ok::<_, String>(())
    })();
    let served = server
        .join()
        .map_err(|_| "Project button test server panicked.")?;
    result?;
    served.map_err(|err| err.to_string())
}

fn verify_project_import(
    cdp: &mut CdpClient,
    url: &str,
    folder: &str,
    deadline: Instant,
) -> Result<(), String> {
    evaluate(
        cdp,
        "document.querySelector('#project-repo-url').closest('details').open = true",
        deadline,
    )?;
    set_react_input_value(cdp, "project-repo-url", url, deadline)?;
    click_testid(cdp, "project-import", deadline)?;
    wait_for_dom_text(cdp, "project-selected-folder", folder, deadline)?;
    Ok(())
}

fn exercise_studio_appearance(cdp: &mut CdpClient, deadline: Instant) -> Result<(), String> {
    let expected_headings = [
        "QA Chat New conversation",
        "Overview",
        "QA Chat New conversation",
        "Bugs",
        "GitOps Diff & Branch Graph",
        "Code Quality",
        "Repo Library",
        "Agents & MCP",
        "Rules & Automation",
        "Settings",
    ];
    for (width, height) in [(1280, 800), (400, 720)] {
        cdp.send_command(
            "Emulation.setDeviceMetricsOverride",
            json!({"width": width, "height": height, "deviceScaleFactor": 1, "mobile": false}),
            deadline,
        )?;
        for (theme, canvas) in [("light", "rgb(249, 249, 248)"), ("dark", "rgb(17, 18, 20)")] {
            let expression = format!(
                r#"(async () => {{
                    const flush = () => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
                    const theme = {theme:?};
                    const canvas = {canvas:?};
                    const mobile = innerWidth < 1024;
                    if (document.documentElement.dataset.theme !== theme) {{
                        document.querySelector('[aria-label="Toggle light and dark theme"]').click();
                        await flush();
                    }}
                    const expected = {headings};
                    for (let i = 0; i < expected.length; i++) {{
                        if (mobile) {{
                            document.querySelector('[aria-label="Open navigation menu"]').click();
                            await flush();
                        }}
                        const nav = document.querySelector(mobile ? '.forge-mobile-nav nav' : '.forge-sidebar nav');
                        const advBtn = nav.querySelector('button.studio-nav-label');
                        if (advBtn && advBtn.getAttribute('aria-expanded') === 'false') {{
                            advBtn.click();
                            await flush();
                        }}
                        const buttons = [...nav.querySelectorAll('button.studio-nav-item')];
                        if (buttons.length !== expected.length) return {{ navCount: buttons.length, theme }};
                        buttons[i].click();
                        await flush();
                        const view = document.querySelector('.forge-view');
                        const heading = [...view.querySelectorAll('h1')].find(node => node.getClientRects().length);
                        const style = getComputedStyle(view.closest('.forge-app'));
                        const canScrollSideways = view.scrollWidth > view.clientWidth + 1 ||
                          document.documentElement.scrollWidth > innerWidth;
                        const surfaces = [...view.querySelectorAll('button')].filter(node => node.getClientRects().length);
                        if (heading?.textContent !== expected[i] || style.backgroundColor !== canvas ||
                            canScrollSideways || surfaces.some(node => getComputedStyle(node).backgroundImage !== 'none'))
                            return {{ theme, heading: heading?.textContent, expected: expected[i], canvas: style.backgroundColor, canScrollSideways }};
                        if (i === 0 && document.querySelector('[data-testid=invoice-target-picker]')?.getClientRects().length)
                            return {{ theme, unexpected: "demo fixture visible in Project QA" }};
                    }}
                    return true;
                }})()"#,
                headings =
                    serde_json::to_string(&expected_headings).map_err(|err| err.to_string())?
            );
            let response = cdp.send_command(
                "Runtime.evaluate",
                json!({"expression": expression, "awaitPromise": true, "returnByValue": true}),
                deadline,
            )?;
            if response.pointer("/result/value") != Some(&json!(true)) {
                return Err(format!("Studio appearance at width {width}: {response}"));
            }
            if width == 1280 {
                let (route, name) = if theme == "light" {
                    ("Overview", "studio-overview-light")
                } else {
                    ("Test Runs", "studio-lab-dark")
                };
                evaluate(
                    cdp,
                    &format!(
                        "Array.from(document.querySelectorAll('.forge-sidebar nav button.studio-nav-item')).find(button => button.textContent.trim() === {route:?}).click()"
                    ),
                    deadline,
                )?;
                assert_ui(
                    cdp,
                    &format!(
                        "document.querySelector('.forge-view h1:not([hidden] h1)')?.textContent === {:?}",
                        if route == "Test Runs" {
                            "QA Chat New conversation"
                        } else {
                            route
                        }
                    ),
                    deadline,
                )?;
                if route == "Overview" {
                    assert_ui(
                        cdp,
                        r#"(() => {
                            const cards = [...document.querySelectorAll('.forge-view .tabular-nums')];
                            return ['Open defects', 'Verified QA rules', 'MCP tools', 'Specialists and skills']
                                .every(label => cards.some(value =>
                                    value.parentElement.firstElementChild.firstElementChild.textContent === label
                                    && /[0-9]/.test(value.textContent)));
                        })()"#,
                        deadline,
                    )?;
                }
                snapshot(cdp, name, deadline)?;
            } else if theme == "dark" {
                evaluate(
                    cdp,
                    "document.querySelector('[aria-label=\"Open navigation menu\"]').click()",
                    deadline,
                )?;
                assert_ui(
                    cdp,
                    "document.activeElement?.getAttribute('aria-label') === 'Close navigation' && document.querySelector('#forge-mobile-history [aria-label=\"Search conversations\"]')?.getBoundingClientRect().width > 0",
                    deadline,
                )?;
                snapshot(cdp, "studio-mobile-history", deadline)?;
                evaluate(
                    cdp,
                    "document.querySelector('[aria-label=\"Open navigation menu\"]').focus()",
                    deadline,
                )?;
                for event in ["keyDown", "keyUp"] {
                    cdp.send_command(
                        "Input.dispatchKeyEvent",
                        json!({"type":event,"key":"Tab","code":"Tab","windowsVirtualKeyCode":9}),
                        deadline,
                    )?;
                }
                assert_ui(
                    cdp,
                    "document.activeElement?.getAttribute('aria-label') === 'Close navigation'",
                    deadline,
                )?;
                for event in ["keyDown", "keyUp"] {
                    cdp.send_command(
                        "Input.dispatchKeyEvent",
                        json!({"type":event,"key":"Escape","code":"Escape","windowsVirtualKeyCode":27}),
                        deadline,
                    )?;
                }
                assert_ui(
                    cdp,
                    "!document.querySelector('.forge-mobile-nav') && document.activeElement?.getAttribute('aria-label') === 'Open navigation menu'",
                    deadline,
                )?;
            }
        }
    }
    Ok(())
}

fn exercise_invoice_chat(cdp: &mut CdpClient, deadline: Instant) -> Result<(), String> {
    wait_for_dom_text(cdp, "project-chat", "QA Chat", deadline)?;
    click_testid(cdp, "nav-test-runs", deadline)?;
    click_testid(cdp, "workspace-examples", deadline)?;
    wait_for_dom_text(cdp, "studio-app-ready", "Invoice Print", deadline)?;
    assert_ui(
        cdp,
        "document.activeElement?.id === 'invoice-composer'",
        deadline,
    )?;
    snapshot(cdp, "invoice-restored", deadline)?;
    set_react_input_value(cdp, "chat-input", "Invoice", deadline)?;
    key(cdp, "Tab", 9, deadline)?;
    assert_ui(
        cdp,
        "document.activeElement?.dataset.testid === 'chat-send-btn'",
        deadline,
    )?;
    set_select(cdp, "invoice-profile", "first_page", deadline)?;
    wait_for_dom_text(cdp, "studio-app-ready", "Seed missing pages", deadline)?;
    send_chat(cdp, "Test whether Print saves my entire invoice.", deadline)?;
    wait_for_dom_text(cdp, "invoice-confirm", "P02", deadline)?;
    let before = latest_visible_run(cdp, deadline)?;
    click_testid(cdp, "invoice-confirm-button", deadline)?;
    let failed = wait_for_result(cdp, "Invoice incomplete", &before, deadline)?;
    snapshot(cdp, "invoice-failed", deadline)?;
    send_chat(cdp, "Which lines are missing?", deadline)?;
    wait_for_dom_text(cdp, "invoice-transcript", "L048.", deadline)?;
    send_chat(cdp, "Show me the evidence", deadline)?;
    wait_for_dom_text(cdp, "invoice-inspector", &failed, deadline)?;
    wait_for_image(cdp, "invoice-page-preview", deadline)?;
    snapshot(cdp, "invoice-inspector", deadline)?;
    assert_ui(
        cdp,
        "document.activeElement?.id === 'inspector-title'",
        deadline,
    )?;
    click_testid(cdp, "invoice-close-inspector", deadline)?;
    assert_ui(
        cdp,
        "document.activeElement?.id === 'invoice-composer'",
        deadline,
    )?;
    set_select(cdp, "invoice-profile", "good", deadline)?;
    wait_for_dom_text(cdp, "studio-app-ready", "Complete invoice", deadline)?;
    send_chat(cdp, "Rerun after the fix.", deadline)?;
    wait_for_dom_text(cdp, "invoice-confirm", "P01", deadline)?;
    click_testid(cdp, "invoice-confirm-button", deadline)?;
    let passed = wait_for_result(cdp, "Invoice verified", &failed, deadline)?;
    if crate::invoice::load(&passed)?.previous_run.as_deref() != Some(&failed) {
        return Err("The rerun did not bind to the failed result".into());
    }
    for (width, height, dpr) in [(800, 720, 1), (400, 720, 1)] {
        cdp.send_command(
            "Emulation.setDeviceMetricsOverride",
            json!({"width": width, "height": height, "deviceScaleFactor": dpr, "mobile": false}),
            deadline,
        )?;
        assert_ui(
            cdp,
            "document.documentElement.scrollWidth <= document.documentElement.clientWidth && document.querySelector('#invoice-composer').getBoundingClientRect().width > 0",
            deadline,
        )?;
    }
    cdp.send_command("Emulation.clearDeviceMetricsOverride", json!({}), deadline)?;
    click_testid(cdp, "studio-rules", deadline)?;
    wait_for_dom_text(cdp, "workspace-review", "Interface zoom", deadline)?;
    set_select(cdp, "studio-zoom", "200", deadline)?;
    assert_ui(
        cdp,
        "sessionStorage.getItem('studio-zoom') === '200' && innerWidth <= 720 && document.documentElement.scrollWidth <= document.documentElement.clientWidth",
        deadline,
    )?;
    snapshot(cdp, "invoice-zoom-200", deadline)?;
    key(cdp, "Escape", 27, deadline)?;
    assert_ui(
        cdp,
        "document.activeElement?.dataset.testid === 'studio-rules'",
        deadline,
    )?;
    eprintln!("Studio invoice failed {failed}; post-fix passed {passed}");
    Ok(())
}

fn key(cdp: &mut CdpClient, key: &str, code: u32, deadline: Instant) -> Result<(), String> {
    for kind in ["rawKeyDown", "keyUp"] {
        cdp.send_command(
            "Input.dispatchKeyEvent",
            json!({"type": kind, "key": key, "code": key, "windowsVirtualKeyCode": code}),
            deadline,
        )?;
    }
    Ok(())
}

fn snapshot(cdp: &mut CdpClient, name: &str, deadline: Instant) -> Result<(), String> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let dir = runtime::resolve_qa_data_subdir("studio-smoke")?.join("evidence");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let result = cdp.send_command(
        "Page.captureScreenshot",
        json!({"format":"png","captureBeyondViewport":false}),
        deadline,
    )?;
    let image = result
        .get("data")
        .and_then(Value::as_str)
        .ok_or("WebView2 screenshot missing")?;
    let bytes = STANDARD.decode(image).map_err(|e| e.to_string())?;
    crate::cli::write_atomic_bytes(&dir.join(format!("{name}.png")), &bytes)
}

fn send_chat(cdp: &mut CdpClient, message: &str, deadline: Instant) -> Result<(), String> {
    set_react_input_value(cdp, "chat-input", message, deadline)?;
    assert_ui(
        cdp,
        "(() => { const b = document.querySelector('[data-testid=chat-send-btn]'); return !!b && !b.disabled; })()",
        deadline,
    )?;
    click_testid(cdp, "chat-send-btn", deadline)
}

fn evaluate(cdp: &mut CdpClient, expression: &str, deadline: Instant) -> Result<Value, String> {
    let result = cdp.send_command(
        "Runtime.evaluate",
        json!({"expression": expression, "returnByValue": true}),
        deadline,
    )?;
    Ok(result
        .pointer("/result/value")
        .cloned()
        .unwrap_or(Value::Null))
}

fn assert_ui(cdp: &mut CdpClient, expression: &str, deadline: Instant) -> Result<(), String> {
    let stop = deadline.min(Instant::now() + Duration::from_secs(3));
    while Instant::now() < stop {
        if evaluate(cdp, expression, stop)? == json!(true) {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(80));
    }
    Err(format!("Studio UI condition did not hold: {expression}"))
}

fn wait_for_image(cdp: &mut CdpClient, id: &str, deadline: Instant) -> Result<(), String> {
    assert_ui(
        cdp,
        &format!(
            "(() => {{ const image = document.querySelector('[data-testid={id}]'); return image?.complete && image.naturalWidth > 0; }})()"
        ),
        deadline,
    )
}

fn latest_visible_run(cdp: &mut CdpClient, deadline: Instant) -> Result<String, String> {
    evaluate(cdp, "Array.from(document.querySelectorAll('[data-testid=invoice-result]')).at(-1)?.dataset.runId || ''", deadline)
        .map(|value| value.as_str().unwrap_or_default().to_string())
}

fn wait_for_result(
    cdp: &mut CdpClient,
    label: &str,
    previous: &str,
    deadline: Instant,
) -> Result<String, String> {
    let expression = "(() => { const run = Array.from(document.querySelectorAll('[data-testid=invoice-result]')).at(-1); return [run?.dataset.runId, run?.textContent]; })()";
    while Instant::now() < deadline {
        let result = evaluate(cdp, expression, deadline)?;
        if result[0].as_str() == Some(previous) {
            thread::sleep(Duration::from_millis(100));
            continue;
        }
        if let (Some(id), Some(text)) = (result[0].as_str(), result[1].as_str())
            && text.contains(label)
        {
            return Ok(id.into());
        }
        if result[1]
            .as_str()
            .is_some_and(|text| text.contains("Print check blocked") && !text.contains("Stale"))
        {
            return Err(format!("Studio printed a blocked result: {}", result[1]));
        }
        thread::sleep(Duration::from_millis(100));
    }
    Err(format!("Studio did not display the invoice result {label}"))
}

fn exercise_studio_replay(cdp: &mut CdpClient, deadline: Instant) -> Result<(), String> {
    wait_for_dom_text(cdp, "project-chat", "QA Chat", deadline)?;
    click_testid(cdp, "nav-test-runs", deadline)?;
    click_testid(cdp, "workspace-examples", deadline)?;
    wait_for_dom_text(cdp, "studio-app-ready", "Invoice Print", deadline)?;
    set_select(cdp, "invoice-target-picker", "web-fixture", deadline)?;
    wait_for_dom_text(cdp, "chat-panel", "QA Chat", deadline)?;
    set_react_input_value(cdp, "chat-input", "Replay WEB-FORM-001", deadline)?;
    click_testid(cdp, "chat-send-btn", deadline)?;
    wait_for_dom_text(cdp, "replay-confirm-card", "WEB-FORM-001", deadline)?;
    click_testid(cdp, "confirm-replay-btn", deadline)?;
    wait_for_dom_text(cdp, "live-replay-steps", "s1_reset", deadline)?;
    let verdict = wait_for_dom_text(cdp, "replay-verdict", "passed", deadline)?;
    let card = resolve_unique_node_object_id(cdp, "replay-verdict", deadline)?;
    let aggregate = cdp.send_command(
        "Runtime.callFunctionOn",
        json!({
            "objectId": card,
            "functionDeclaration": "function () { return this.querySelector('.verdict-pill')?.textContent?.trim(); }",
            "returnByValue": true
        }),
        deadline,
    )?;
    if aggregate.pointer("/result/value").and_then(Value::as_str) != Some("passed") {
        return Err("Studio displayed a non-passing aggregate verdict".into());
    }
    if !verdict.contains("zero_ai: true") || !verdict.contains("cleanup: true") {
        return Err("Studio replay is missing offline or cleanup evidence".into());
    }
    loop {
        if let Ok(object) = resolve_unique_node_object_id(cdp, "replay-preview", deadline) {
            let result = cdp.send_command(
                "Runtime.callFunctionOn",
                json!({
                    "objectId": object,
                    "functionDeclaration": "function () { return this.complete && this.naturalWidth > 0; }",
                    "returnByValue": true
                }),
                deadline,
            )?;
            if result.pointer("/result/value").and_then(Value::as_bool) == Some(true) {
                return Ok(());
            }
        }
        if Instant::now() >= deadline {
            return Err("Studio did not load the redacted replay screenshot".into());
        }
        thread::sleep(Duration::from_millis(100));
    }
}

fn set_select(
    cdp: &mut CdpClient,
    test_id: &str,
    value: &str,
    deadline: Instant,
) -> Result<(), String> {
    let object = resolve_unique_node_object_id(cdp, test_id, deadline)?;
    cdp.send_command("Runtime.callFunctionOn", json!({
        "objectId": object,
        "functionDeclaration": "function (value) { this.value = value; this.dispatchEvent(new Event('change', {bubbles: true})); }",
        "arguments": [{"value": value}],
    }), deadline)?;
    Ok(())
}
