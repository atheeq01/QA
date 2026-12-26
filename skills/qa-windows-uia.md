---
name: qa-windows-uia
category: qa
description: Native WinForms, WPF, and Tauri desktop UI Automation verification with foreground input lease safety.
---
# Native Windows UIA & Input Lease Safety

## Objective
Automate and verify native Windows desktop surfaces (WinForms, WPF, and Tauri hybrid dialogs) through the owned C# UIA worker and strict process-identity guards.

## Execution Checklist
1. **Verify Process Ownership:** Bind automation exclusively to the spawned fixture `pid` and `process_start_time_100ns` (`GetProcessTimes`) so reused PIDs or unrelated desktop windows are never touched.
2. **Acquire Foreground Lease:** Prefer pattern-based UIA invocation (`InvokePattern`, `ValuePattern`, `SelectionItemPattern`, `TogglePattern`) first; acquire a bounded foreground lease only when physical keyboard/mouse input is required, and abort immediately if foreground window focus drifts.
3. **Inspect Hybrid Boundaries:** For Tauri targets, correlate native Win32/UIA file/print dialogs with WebView2 DOM state transitions across the IPC boundary.
4. **Deterministic Teardown:** Confirm both target fixture process tree and UIA worker process exit cleanly (`fixture_cleanup_confirmed && worker_cleanup_confirmed`).
