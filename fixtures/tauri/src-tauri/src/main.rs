#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod oracle;
mod target_agent;

use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};
use target_agent::TargetMcpAgent;

struct AppState {
    agent: Mutex<Option<TargetMcpAgent>>,
    state_path: PathBuf,
}

fn default_state_path() -> PathBuf {
    if let Ok(p) = std::env::var("QA_TARGET_STATE_PATH")
        && !p.trim().is_empty()
    {
        return PathBuf::from(p);
    }
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    std::env::temp_dir().join(format!(
        "qa_forge_tauri_state_{}_{ts}.json",
        std::process::id()
    ))
}

fn resolve_run_id() -> String {
    std::env::var("QA_FORGE_RUN_ID")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("tauri-run-{}", std::process::id()))
}

#[cfg(debug_assertions)]
fn resolve_debug_cdp_port() -> Option<u16> {
    std::env::var("QA_TAURI_CDP_PORT")
        .ok()
        .and_then(|v| v.trim().parse::<u16>().ok())
        .filter(|&p| p >= 1024)
}

#[cfg(not(debug_assertions))]
fn resolve_debug_cdp_port() -> Option<u16> {
    None
}

pub fn is_debug_cdp_bridge_enabled() -> bool {
    cfg!(debug_assertions)
}

#[tauri::command]
fn ipc_login(
    state: tauri::State<'_, AppState>,
    username: String,
    password: String,
    step_id: Option<String>,
    trace_id: Option<String>,
) -> Result<Value, String> {
    let mut guard = state
        .agent
        .lock()
        .map_err(|_| "agent lock poisoned".to_string())?;
    let agent = guard
        .as_mut()
        .ok_or_else(|| "target MCP agent unavailable".to_string())?;
    agent.call_tool(
        "target_login",
        json!({ "username": username, "password": password }),
        step_id.as_deref(),
        trace_id.as_deref(),
    )
}

#[tauri::command]
fn ipc_search(
    state: tauri::State<'_, AppState>,
    query: String,
    department: Option<String>,
    step_id: Option<String>,
    trace_id: Option<String>,
) -> Result<Value, String> {
    let mut guard = state
        .agent
        .lock()
        .map_err(|_| "agent lock poisoned".to_string())?;
    let agent = guard
        .as_mut()
        .ok_or_else(|| "target MCP agent unavailable".to_string())?;
    let mut args = json!({ "query": query });
    if let Some(d) = department {
        args["department"] = json!(d);
    }
    agent.call_tool(
        "target_search",
        args,
        step_id.as_deref(),
        trace_id.as_deref(),
    )
}

#[tauri::command]
fn ipc_submit_form(
    state: tauri::State<'_, AppState>,
    customer_name: String,
    department: String,
    amount_minor: i64,
    seed_wrong_total: Option<bool>,
    operation_id: Option<String>,
    step_id: Option<String>,
    trace_id: Option<String>,
) -> Result<Value, String> {
    let mut guard = state
        .agent
        .lock()
        .map_err(|_| "agent lock poisoned".to_string())?;
    let agent = guard
        .as_mut()
        .ok_or_else(|| "target MCP agent unavailable".to_string())?;
    let effective_seed_wrong_total = if cfg!(debug_assertions) {
        seed_wrong_total.unwrap_or(false)
    } else {
        false
    };
    agent.call_tool(
        "target_submit_form",
        json!({
            "customer_name": customer_name,
            "department": department,
            "amount_minor": amount_minor,
            "seed_wrong_total": effective_seed_wrong_total,
            "operation_id": operation_id
        }),
        step_id.as_deref(),
        trace_id.as_deref(),
    )
}

#[tauri::command]
fn ipc_native_dialog(window: tauri::WebviewWindow, title: String, message: String) -> Result<Value, String> {
    let safe_title = if title.trim().is_empty() {
        "QA Forge Native Dialog".to_string()
    } else {
        title
    };
    let safe_msg = if message.trim().is_empty() {
        "Synthetic Tauri native dialog check".to_string()
    } else {
        message
    };
    let owner_hwnd = window.hwnd().map(|h| h.0 as usize).unwrap_or(0);

    let title_for_thread = safe_title.clone();
    std::thread::spawn(move || {
        use windows_sys::Win32::Foundation::HWND;
        use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONINFORMATION, MB_OK, MessageBoxW};
        let wide_title: Vec<u16> = title_for_thread.encode_utf16().chain(Some(0)).collect();
        let wide_msg: Vec<u16> = safe_msg.encode_utf16().chain(Some(0)).collect();
        // Safety: null-terminated UTF-16 strings and valid owner HWND passed to Win32 MessageBoxW.
        unsafe {
            MessageBoxW(
                owner_hwnd as HWND,
                wide_msg.as_ptr(),
                wide_title.as_ptr(),
                MB_OK | MB_ICONINFORMATION,
            );
        }
    });

    Ok(json!({
        "shown": true,
        "title": safe_title
    }))
}

#[cfg(debug_assertions)]
#[tauri::command]
fn ipc_seed_fault(
    state: tauri::State<'_, AppState>,
    mode: String,
    step_id: Option<String>,
    trace_id: Option<String>,
) -> Result<Value, String> {
    let mut guard = state
        .agent
        .lock()
        .map_err(|_| "agent lock poisoned".to_string())?;
    let agent = guard
        .as_mut()
        .ok_or_else(|| "target MCP agent unavailable".to_string())?;
    agent.call_tool(
        "target_seed_fault",
        json!({ "mode": mode }),
        step_id.as_deref(),
        trace_id.as_deref(),
    )
}

#[tauri::command]
fn ipc_get_component_status(state: tauri::State<'_, AppState>) -> Result<Value, String> {
    let mut guard = state
        .agent
        .lock()
        .map_err(|_| "agent lock poisoned".to_string())?;
    let (pid, alive) = match guard.as_mut() {
        Some(agent) => (Some(agent.pid()), agent.is_child_alive()?.is_none()),
        None => (None, false),
    };
    Ok(json!({
        "target_mcp_pid": pid,
        "target_mcp_alive": alive,
        "state_path": state.state_path.display().to_string(),
        "debug_cdp_bridge_enabled": is_debug_cdp_bridge_enabled(),
        "cdp_port": resolve_debug_cdp_port()
    }))
}

fn main() {
    let state_path = default_state_path();
    let run_id = resolve_run_id();
    let agent = match TargetMcpAgent::spawn_and_handshake(state_path.clone(), &run_id) {
        Ok(a) => Some(a),
        Err(err) => {
            eprintln!("[tauri-host] failed starting target MCP agent: {err}");
            None
        }
    };

    let app_state = AppState {
        agent: Mutex::new(agent),
        state_path,
    };

    let builder = tauri::Builder::default()
        .manage(app_state)
        .setup(|app| {
            #[allow(unused_mut)]
            let mut win = tauri::WebviewWindowBuilder::new(
                app,
                "main",
                tauri::WebviewUrl::App("index.html".into()),
            )
            .title("QA Forge Tauri Fixture")
            .inner_size(920.0, 700.0)
            .resizable(true);

            #[cfg(debug_assertions)]
            if let Some(port) = resolve_debug_cdp_port() {
                win = win.additional_browser_args(&format!("--remote-debugging-port={port}"));
            }

            // Tauri creates its data directory before WebView2 reads its own override.
            if let Some(path) = std::env::var_os("WEBVIEW2_USER_DATA_FOLDER") {
                let dir = PathBuf::from(path);
                if dir == std::env::temp_dir().join("webview") {
                    win = win.data_directory(dir);
                }
            }
            win.build()?;
            Ok(())
        });

    #[cfg(debug_assertions)]
    let builder = builder.invoke_handler(tauri::generate_handler![
        ipc_login,
        ipc_search,
        ipc_submit_form,
        ipc_native_dialog,
        ipc_seed_fault,
        ipc_get_component_status,
    ]);

    #[cfg(not(debug_assertions))]
    let builder = builder.invoke_handler(tauri::generate_handler![
        ipc_login,
        ipc_search,
        ipc_submit_form,
        ipc_native_dialog,
        ipc_get_component_status,
    ]);

    builder
        .run(tauri::generate_context!())
        .expect("error while running qa-forge-tauri-fixture");
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct TempStateGuard {
        path: PathBuf,
    }
    impl Drop for TempStateGuard {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.path);
        }
    }

    #[test]
    fn target_mcp_agent_handshake_login_search_form_and_readonly_oracle() {
        let state_path = std::env::temp_dir().join(format!(
            "qa_forge_s6_t01_oracle_test_{}.json",
            std::process::id()
        ));
        let _ = fs::remove_file(&state_path);
        let _guard = TempStateGuard {
            path: state_path.clone(),
        };

        let mut agent = TargetMcpAgent::spawn_and_handshake(state_path.clone(), "s6-t01-test-1")
            .expect("spawn target C# MCP and handshake");

        let tools = agent.list_tools().expect("tools/list");
        let mut expected = vec!["target_login", "target_search", "target_submit_form"];
        if cfg!(debug_assertions) {
            expected.push("target_seed_fault");
        }
        assert_eq!(tools, expected);

        // Invalid login rejected without crashing.
        let bad_login = agent.call_tool(
            "target_login",
            json!({ "username": "qa_user", "password": "WRONG" }),
            Some("step_bad_login"),
            Some("tr-1"),
        );
        assert!(bad_login.is_err());

        // Valid login persists authenticated state.
        let ok_login = agent
            .call_tool(
                "target_login",
                json!({ "username": "qa_user", "password": "SYNTHETIC_VALID_PASS_2026" }),
                Some("step_login"),
                Some("tr-1"),
            )
            .expect("valid login");
        assert_eq!(ok_login["authenticated"], true);

        // Search returns deterministic synthetic customers.
        let search = agent
            .call_tool(
                "target_search",
                json!({ "query": "Alpha", "department": "qa" }),
                Some("step_search"),
                Some("tr-1"),
            )
            .expect("search");
        assert_eq!(search["count"], 1);
        assert_eq!(search["items"][0]["name"], "Customer Alpha");

        // Submit form with 10,000 minor units -> 10% discount -> saved total 9,000.
        let order = agent
            .call_tool(
                "target_submit_form",
                json!({
                    "customer_name": "Customer Alpha",
                    "department": "qa",
                    "amount_minor": 10000
                }),
                Some("step_submit"),
                Some("tr-1"),
            )
            .expect("submit form");
        assert_eq!(order["discount_minor"], 1000);
        assert_eq!(order["display_total_minor"], 9000);

        // Narrow read-only oracle independently verifies durable persisted state.
        let persisted =
            oracle::read_persisted_state_readonly(agent.state_path()).expect("read-only oracle");
        assert!(persisted.authenticated);
        assert_eq!(persisted.authenticated_user.as_deref(), Some("qa_user"));
        assert_eq!(persisted.orders.len(), 1);
        assert_eq!(persisted.orders[0].saved_total_minor, 9000);
    }

    #[test]
    #[cfg(debug_assertions)]
    fn target_mcp_agent_catches_seeded_persistence_defect_and_server_crash() {
        let state_path = std::env::temp_dir().join(format!(
            "qa_forge_s6_t01_fault_test_{}.json",
            std::process::id()
        ));
        let _ = fs::remove_file(&state_path);
        let _guard = TempStateGuard {
            path: state_path.clone(),
        };

        let mut agent = TargetMcpAgent::spawn_and_handshake(state_path.clone(), "s6-t01-test-2")
            .expect("spawn target C# MCP");

        // Seed wrong persisted total despite UI display_total_minor == 9000.
        let ui_res = agent
            .call_tool(
                "target_submit_form",
                json!({
                    "customer_name": "Customer Alpha",
                    "department": "qa",
                    "amount_minor": 10000,
                    "seed_wrong_total": true
                }),
                Some("step_defect"),
                Some("tr-2"),
            )
            .expect("submit form with seeded defect");
        assert_eq!(ui_res["display_total_minor"], 9000);

        let persisted = oracle::read_persisted_state_readonly(&state_path).expect("oracle");
        assert_eq!(persisted.orders[0].saved_total_minor, 10000);
        assert_eq!(
            persisted.last_broken_mode.as_deref(),
            Some("persistence_defect")
        );

        // Seeded target MCP crash exits with code 42 and is observed by agent.
        let crash_res = agent.call_tool(
            "target_seed_fault",
            json!({ "mode": "crash" }),
            Some("step_crash"),
            Some("tr-2"),
        );
        assert!(crash_res.is_err());

        std::thread::sleep(std::time::Duration::from_millis(100));
        let exit_code = agent.is_child_alive().expect("check child");
        assert_eq!(exit_code, Some(42));
    }

    #[test]
    fn release_mode_excludes_debug_cdp_bridge_and_fault_hooks() {
        assert_eq!(is_debug_cdp_bridge_enabled(), cfg!(debug_assertions));
    }

    #[test]
    fn target_agent_drains_oversized_stderr_without_unbounded_allocation_or_deadlock() {
        use std::io::Cursor;
        // 1) A single > 64 KiB line with secret marker, followed by 550 normal lines.
        let mut payload = format!("password=SYNTHETIC_VALID_PASS_2026 {}\n", "A".repeat(70 * 1024));
        for i in 0..550 {
            payload.push_str(&format!("line-{i}\n"));
        }
        let mut emitted = Vec::new();
        let stats = target_agent::drain_bounded_stderr(
            Cursor::new(payload.as_bytes()),
            "run-overflow",
            1234,
            |msg| emitted.push(msg.to_string()),
        );
        assert_eq!(stats.total_lines_seen, 551);
        assert_eq!(stats.emitted_lines, 500);
        assert_eq!(stats.truncated_lines, 1);
        assert!(stats.max_buffered_bytes <= 4096);
        assert!(emitted.iter().any(|l| l.contains("log_pressure")));
        assert!(emitted.iter().all(|l| !l.contains("SYNTHETIC_VALID_PASS_2026")));
        assert!(emitted[0].contains("[truncated]"));
    }
}
