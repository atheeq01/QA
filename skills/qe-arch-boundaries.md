---
name: qe-arch-boundaries
category: qe
description: Module cycle detection, layer boundary enforcement, and dead-code hygiene audits.
---
# Architecture Boundaries & Module Hygiene

## Objective
Preserve QA Forge's layered Rust/TypeScript/C# architecture, dependency discipline, and zero-scaffolding rule as new capabilities land.

## Execution Checklist
1. **Enforce Layer Direction:** Verify UI/CLI/MCP adapters depend inward on domain modules (`runtime`, `browser`, `windows`, `defects`, `connectors`) and never introduce circular module dependencies.
2. **Guard Dependency Policy:** Confirm `Cargo.toml` and `package.json` contain zero prohibited automation frameworks (Playwright, Selenium, Appium, FlaUI, Puppeteer, WebdriverIO, WinAppDriver) and no unapproved crates.
3. **Eliminate Dead Scaffolding:** Flag unused public structs, orphan helper functions, placeholder `todo!()`/`unimplemented!()` macros, and speculative abstractions without active callers or tests.
4. **Verify Isolation Boundaries:** Ensure `.qa-data/` persistence helpers provide explicit path-injected `_at(...)` entrypoints so parallel tests never contend on shared global state.
