# QA Forge progress

Updated: 2026-11-30 by Codex after S4c and readiness repair verification.

## Adaptive browser QA (2026-12-17)

- The Studio **Run browser QA** action and structured MCP browser mode use an ACP/cloud one-action loop with live DOM checks, bounded recovery and validated screenshot text regions. The [audit and run record](docs/tasks/UQ-REACT-WEB-20261217.md) lists the legacy hard-coded paths and the changes.
- The same agent build passed a two-step password-visibility flow on Ask-SPIL and a three-step navigation flow on BOT using AGY ACP. A separate live screenshot-region flow passed. An absent control correctly produced INCONCLUSIVE. These results cover local web UIs with their backends isolated.
- Studio checks passed. The Rust library suite passed 407 tests serially with 45 ignored. The API verdict integration suite has one readiness failure in the full suite that passes in isolation. Legacy chat dispatch and the remaining sprint work are open.

## Verified state

- Repository began at `daa67a417be5fa76ca56099b49debba227aee7ba` on `main` with a `Hello, world!` Rust starter and zero tests. The S0 work is present in the uncommitted working tree.
- Sprint S0 acceptance checks are complete on Windows: 47 actual tests passed, a real MCP stdio child was exercised and reaped, and a JSON result was inspected. Sprint S1 functional acceptance is complete on Windows with 76 final Rust tests passed; the direct Codex-authored fixture still lacks a separate code review.

## S0 execution history (historical; final state below)

- The user authorized complete S0 on 2026-11-27. Task-level approval is no longer required within this sprint. Dependencies: [S0-T01](docs/tasks/S0-T01.md) outcome CLI and JSON evidence → [S0-T02](docs/tasks/S0-T02.md) real custom MCP stdio → [S0-T03](docs/tasks/S0-T03.md) owned worker smoke and cleanup.
- S0-T01 is VERIFIED after AGY implementation conversation `6ffa472a-bcf9-4472-9198-8f43a69e5e64` and repair conversation `5f09c51f-65fc-4c09-9551-c2bd80e5331b`. Codex independently ran fmt, Clippy, 28 tests and build (all exit 0), then repeated the false-pass case and confirmed JSON `aggregate_status: failed`.
- S0-T02 is VERIFIED after AGY implementation conversation `325bb929-19a0-4a1d-b4b2-cd1300361d4b` and repair conversations `a93d9f70-d5f1-4542-a173-d0c7d74530ea` and `c404d153-e324-41f3-a9bc-c9ed7275625b`. Codex independently ran fmt, Clippy, 34 tests, build and real MCP/CLI secret-marker probes; all passed.
- During S0, `.gitignore` temporarily gained `/docs` and `*md` and hid mandatory Markdown. It was restored to `/target`; its temporary writer was unconfirmed. `.idea/ui_automation.iml` also gained a test source folder outside assigned scope; its writer remains unconfirmed.
- S0-T03 Hydrogen Medium and Neon High runs were interrupted by the user before a handoff. Carbon Low conversation `b6b55dbb-44ea-407a-a117-0e4b74e2d039` timed out after six minutes. Codex isolated two partial-code test failures, verified later AGY partial changes against the full suite, and completed a bounded input and cleanup-reporting fix under the user's explicit takeover instruction.
- AGY CLI 1.5.18 connectivity was confirmed using model `gemini-4-hydrogen-medium`, conversation `1311b445-34f7-4288-bf35-be6bec03efa7`; this was not implementation or project verification.

## Final S0 outcome

- [S0-T01](docs/tasks/S0-T01.md): VERIFIED. Versioned typed outcomes, strict policy, JSON result CLI; one AGY false-pass repair. Implementation conversation `6ffa472a-bcf9-4472-9198-8f43a69e5e64`; repair conversation `5f09c51f-65fc-4c09-9551-c2bd80e5331b`.
- [S0-T02](docs/tasks/S0-T02.md): VERIFIED. Pinned MCP `2025-11-25` stdio initialize/discovery/call and protocol error handling; two AGY sanitization repairs. Implementation conversation `325bb929-19a0-4a1d-b4b2-cd1300361d4b`; repair conversations `a93d9f70-d5f1-4542-a173-d0c7d74530ea` and `c404d153-e324-41f3-a9bc-c9ed7275625b`.
- [S0-T03](docs/tasks/S0-T03.md): VERIFIED for functional acceptance. Interrupted AGY attempts left partial worker code without a completed handoff. At the user's explicit request Codex finished a 64 KiB input bound, negative test and honest reader-cleanup result. Separate independent code review of Codex's direct edits remains outstanding and is disclosed.
- Final verification executed by Codex after code changes: `cargo fmt --all -- --check`, `cargo clippy --all-targets --locked -- -D warnings`, `cargo test --locked` (47 passed, 0 failed), `cargo build --locked` all exit 0. Real MCP smoke produced a `passed` JSON result and child PID 2928 was absent afterward. Zero-test smoke exited 1 with no result file and confirmed child cleanup. Mandatory Markdown files are visible to Git. This is execution verification, not an independent review of Codex's own code edit.
- The unrelated `.idea/ui_automation.iml` source-folder change remains in the working tree with unconfirmed writer; Codex did not edit or revert it. The two guide files were pre-existing untracked files and remain untouched.

## S1 verified outcome

- The user's “next” reply authorized the S1 dev-lifecycle sprint on 2026-11-27. [S1-T01](docs/tasks/S1-T01.md) synthetic React fixture is functionally VERIFIED: offline `npm ci`, build, HTTP 200, strict-port failure, and server cleanup. Codex authored this slice before the later AGY preference was confirmed; separate code review of those direct edits remains outstanding.
- [S1-T02](docs/tasks/S1-T02.md) read-only probe/profile is VERIFIED after AGY implementation `4e41e23e-bf6c-4114-9d69-b3ffa1bef71d` and security repair `17b016de-c17a-42d3-b1f7-a10719f51752`; Codex independently verified the 59-test suite and real probe at that task boundary.
- [S1-T03](docs/tasks/S1-T03.md) fixed Windows web-dev lifecycle is VERIFIED after AGY repairs `bdf3e35a-8277-43c9-91b0-85fdb0e81911`, `c971824a-f9e7-4540-860e-2d00bf6db407`, `0e4c6698-80a2-46af-8249-78b174164584`, and `d803744c-5359-47b6-8503-8f9b6ee38337`. Earlier AGY attempts were interrupted/timed out and remain recorded. Codex's final independent checks: fmt, Clippy, `cargo test --locked` (76 passed, 0 failed), build, and no listener on port 4173. Tests exercise real HTTP readiness, build/start/status/logs/stop, fixed fixture identity, port collision without killing a foreign listener, timeout, cancel, unexpected exit, and three-level owned process-tree cleanup. S1 functional acceptance is complete. S2 is unauthorized and has not started.

## Remaining work

- Obtain a separate code review of Codex's small `src/worker.rs` and `tests/worker_smoke.rs` edits when a reviewer is available; the verification evidence and limitation are recorded in S0-T03.
- Obtain a separate code review of Codex's S1-T01 fixture edits when a reviewer is available. The current S1 verdict rests on the actual functional checks and independent verification of AGY's later work; this review limitation is disclosed in the task record.
- S2 was authorized by the user's subsequent “continue” reply. Dependent tasks: [S2-T01](docs/tasks/S2-T01.md) owned Chromium/CDP → [S2-T02](docs/tasks/S2-T02.md) DOM/AX and unique find → [S2-T03](docs/tasks/S2-T03.md) styles/coordinates → [S2-T04](docs/tasks/S2-T04.md) PNG/overlays/final acceptance. T03/T04 split the original visual task without expanding S2. S2-T01 is VERIFIED after AGY CLI conversations `c253bf4e-d63f-4cfc-a965-3facb9d0ac3d` and `44f66100-34ac-426b-83d1-16fd9ec3e7f6`; Codex independently ran fmt, Clippy, build and 89 tests outside the sandbox for Chrome. S2-T02 is functionally VERIFIED after AGY CLI conversation `ccdebb68-d13b-493d-9336-4aa6ea84da33` and a small Codex fail-closed locator guard; Codex independently ran fmt, Clippy, build and 95 tests outside sandbox. Separate review of that Codex guard remains outstanding. The `agy_workers` MCP was unavailable in this session; the user expressly authorized AGY CLI fallback. S2-T03/T04 remain pending; S3 is not authorized.
- S2-T03 is VERIFIED after AGY CLI conversation `4ea7be8b-0984-4131-af8e-e84cb1e3688f`. Codex inspected the computed-style/coordinate implementation and independently ran fmt, Clippy, build and the 101-test locked suite (all passed) including real Chrome DPR/scroll and fixture CSS checks. S2-T04 screenshot/overlay pixel alignment and redaction remain pending. S3 is not authorized.

## Final S2 outcome

- S2-T01 through S2-T04 are VERIFIED for the authorized synthetic Windows Chrome fixture. AGY implemented S2-T04 in CLI conversation `c1647296-7826-4a55-b42d-6c7cf5e01aa9` and repaired three Codex review findings in conversation `614076e7-1ee6-4ed7-b0e6-6c88117d8a07`. The final code captures an actual PNG, masks the synthetic sensitive control before writing, produces a separate numbered overlay PNG, records CSS/physical bounds and DPR/scroll metadata, and fails closed on truncated inventory, changed geometry or unsafe artifact IDs.
- Codex inspected the actual code and overlay image and independently ran `cargo test --locked -- --test-threads=1` after repair: **108 passed, 0 failed**. `cargo fmt --all -- --check`, `cargo clippy --all-targets --locked -- -D warnings`, and `cargo build --locked` each exited 0. Tests decoded both PNGs, checked pixel-level box alignment and redaction, exercised real Chrome at DPR 2 with scroll and a negative geometry-drift case, and verified owned cleanup. No listener remained on port 4173; `.qa-data/browser` was empty.
- Remaining limits: verification covers the synthetic web fixture and its known sensitive control, not arbitrary company applications. Prior disclosed separate-review gaps for Codex's small S0/S1/S2 edits remain. S3 design rules and gated AI-provider work are a proposed next sprint and were not implemented or verified by this S2 workflow. New untracked `.env.example`, `src/ai.rs`, `src/design.rs`, and `docs/tasks/S3-T01.md`/`S3-T02.md` appeared concurrently outside S2 assigned paths; their writer and status are unconfirmed, and they are excluded from this verdict. Stop before S3.

## S3 independent verification (subsequent user request)

- Antigravity conversation `386b5096-bef4-4dcc-8ed8-ff1dee4910ae` authored [S3-T01](docs/tasks/S3-T01.md) offline design rules and [S3-T02](docs/tasks/S3-T02.md) the single-provider Gemini advisor, `.env` configuration, CLI wiring and tests. Codex did not author S3 feature code.
- Codex inspected the S3 rule and AI gate paths and independently ran the focused real-Chrome design integration tests (3 passed) and full `cargo test --locked -- --test-threads=1` (115 passed, 0 failed), then fmt, Clippy and locked build (all exit 0). Browser profiles: 0; port 4173 closed. S3 offline/mock acceptance is functionally VERIFIED on the synthetic fixture, including seeded low contrast, uncertainty, denied egress, redaction, mock Gemini response validation and cleanup.
- Live Gemini HTTPS transport and actual billing/model behavior were not exercised; this is allowed by the guide unless a synthetic live call is explicitly authorized. Cost reservation uses estimated token counts and does not guarantee a hard spend limit. `AiConfig` currently derives `Debug` while holding a resolved API key, a latent logging risk to remove before production logging. No S4 work was performed in this review.
- Source fingerprints for this verdict: `src/design.rs` SHA-256 `655946A83C79FAE66B564541DF281807344166192C9FEBE774332BD6C014265F`; `src/ai.rs` `EB2DD289144EAFB066E8BF76C44867502090356DDE456B1622668F72A6077B36`; `tests/design_review.rs` `AB3F2AD8A441AA2889FBB3ED8D0772AA093D59C5D8BDBFA6AE531A14AA61E2A6`.

## S4 independent audit (subsequent user request)

- Antigravity conversation `386b5096-bef4-4dcc-8ed8-ff1dee4910ae` authored [S4-T01](docs/tasks/S4-T01.md) CDP web actions and deterministic form replay, [S4-T02](docs/tasks/S4-T02.md) bounded explorer/optional proposal/reports, and [S4-T03](docs/tasks/S4-T03.md) basic observability MCP. Codex independently ran `cargo test --locked -- --test-threads=1`: **122 passed, 0 failed**; formatting, Clippy, locked build and cleanup checks passed. The tests cover real Chrome login/search, wrong-identity and broken-search failures, unsafe explorer skips, and basic process incident classification.
- **S4 is not fully verified.** Codex Review F01–F03 in S4-T03: missing hang/protocol/expected-validation/lost-collector incident classes and regression cases; all error-level logs are marked product defects even for expected validation; incident scanning reads entire log files without a byte limit. These conflict with guide §12.5–12.6. S4a/S4b functional paths pass, but S4c needs repair and independent re-verification before claiming the Web MVP complete. No S4 feature code was changed in this audit.

## S5 native Windows outcome (subsequent user authorization)

- The user authorized Sprint S5 and explicitly requested direct Codex work without AGY. The S5 files and three task plans appeared during a separate Antigravity session (`386b5096-bef4-4dcc-8ed8-ff1dee4910ae`); Codex did not spawn that session or claim its initial code as Codex-authored. See [S5-T01](docs/tasks/S5-T01.md), [S5-T02](docs/tasks/S5-T02.md), and [S5-T03](docs/tasks/S5-T03.md) for ownership, review, actual changes, and repair history.
- S5 is **functionally VERIFIED for approved synthetic WinForms and WPF fixtures**. Native .NET MCP UIA/Win32 discovery, versioned Rust/C# contracts, owned fixture and worker cleanup, semantic and physical actions, DPI and bounds, form validation and independent state oracles, sensitive-control masking and overlays, Debug-only style helper, Release exclusion, and external UIA mode were exercised. Codex repaired exact executable identity matching, mandatory process creation identity, WPF wait/input behavior, capture geometry checking, watchdog fail-closed behavior, and bounded MCP request input.
- Final independent verification: `dotnet build QaForge.Windows.sln --no-restore -c Debug` and `-c Release` each exit 0 with 0 warnings/errors; `cargo fmt --all -- --check`, `cargo clippy --all-targets --locked -- -D warnings`, and `cargo build --locked` each exit 0; `cargo test --locked --test windows_desktop -- --test-threads=1` exits 0 with 4 passed; full `cargo test --locked -- --test-threads=1` exits 0 with **126 passed, 0 failed**. The desktop tests used real Windows GUI access; PNG masking was decoded and checked at the sensitive control's center pixel.
- Remaining limits: S5 checks run against synthetic fixtures, not arbitrary company applications; the Rust MCP response reader lacks an independent byte/deadline bound; watchdog and capture geometry rejection lack forced hang/drift fault injection; Codex's direct S5 repairs have no separate code reviewer. The previously recorded S4c observability defects remain open and prevent claiming the full Web MVP verified. S6 was not started.

## 2026-11-30 S4c completion and S1 readiness repair

- The user asked to analyze and start remaining work. AGY MCP task `0c337020-8db8-496c-a6fc-b289fe84692c` (conversation `52821397-a81d-42a4-b9b4-99916d874aeb`) repaired S4c review F01-F03: distinct suspected hang, protocol error, expected validation rejection and lost collector incident kinds; explicit correlation quality; bounded 64 KiB incident/trace log reads with truncation, pressure and rotation reporting. Codex reviewed the code and directly changed expected-validation `verdict_impact` to `needs_assertion_check`, so the log cannot independently pass a scenario. Codex also replaced fixed sleeps and ignored process-kill status in the older observability integration test with bounded checks. See [S4-T03](docs/tasks/S4-T03.md).
- During verification, an orphan synthetic Vite fixture on port 4173 exposed a pre-existing S1 false-ready defect: a new run could accept the old fixture's HTTP 200 while its own Vite failed to bind. After identifying and stopping only the verified orphan fixture, AGY MCP task `b8abcc1a-0144-45c1-94d3-81860f31bf22` (same persistent worker conversation) added per-run health identity and a real foreign-identical-fixture regression. Codex reviewed the changes. See [S1-T03](docs/tasks/S1-T03.md).
- Final independent verification after both repairs: `cargo test --locked -- --test-threads=1` exit 0, **131 passed, 0 failed**, including Chrome, observability MCP and WinForms/WPF GUI tests. `cargo fmt --all -- --check`, `cargo clippy --all-targets --locked -- -D warnings`, and `cargo build --locked` each exit 0. Port 4173 had no listener and `.qa-data/browser` held 0 entries. S4 Web MVP is now functionally VERIFIED for the approved synthetic web fixture. The earlier S5 GUI failure in a separate run did not recur after the port collision was resolved.
- Limits: incident classification still uses synthetic structured log evidence and has no live external APM or forced hung C# MCP child test. The run nonce proves identity between these approved fixture instances, not cryptographic authentication. Existing separate-review limitations on Codex-authored S0/S1/S2/S5 edits remain. The next planned sprint is S6 Windows Tauri; no S6 implementation was started in this repair.
- Source fingerprints: `src/observability.rs` SHA-256 `CB20E41CE596A1265D8535F7B2A573A0852E61F049A4E2A31B87DBAAC79405DA`; `src/runtime.rs` `637ABCE278B1C7A634A6A5D3AE242AEBAD271E8E809A6C962E55F5D6531BF6E6`; `fixtures/web/vite.config.mjs` `E9C3290A01E622CA483F5E1B108D0FA4B3DE67E761AA8138C16F532CD179811A`.

## S6 Windows Tauri outcome - 2026-11-30

- The user's `next` authorized S6. [S6-T01](docs/tasks/S6-T01.md), [S6-T02](docs/tasks/S6-T02.md), and [S6-T03](docs/tasks/S6-T03.md) implemented the real React/Tauri/WebView2 fixture, separate C# target MCP, Windows UIA native dialog workflow, correlated seeded crash/protocol/persistence cases, and isolated portable Release package. AGY MCP tasks `562b4789-7d92-44af-9015-7da2cbf2a796`, `bf7a1f3f-494c-498b-a8ec-40ccaba1a000`, `89af788d-97a3-40c5-9d6f-e945f4ee79a1`, `d92fe000-b89e-4356-b9aa-0cd46726a27d`, and `7a3c48f2-9bb7-4b6d-8b82-da119b53ced5` used persistent conversation `52821397-a81d-42a4-b9b4-99916d874aeb`. Codex reviewed changes and made small direct Windows fixture allowlist and UIA contract repairs, recorded in S6-T02.
- Independent final `cargo fmt --all -- --check` and `cargo clippy --all-targets --locked -- -D warnings` exited 0. The final full `cargo test --locked -- --test-threads=1` exited 1: S6 Tauri desktop tests passed **3/3**, but an S5 WinForms dashboard visibility assertion failed, and its poisoned test lock caused the S5 WPF case to fail. An immediate focused `cargo test --locked --test windows_desktop -- --test-threads=1` exited 0 with **4/4**. Earlier focused S6 desktop runs also passed **3/3**. The full suite does not have a clean final pass; the S5 UIA flake remains a reliability limit.
- S6 functional acceptance is verified for approved synthetic fixtures, including Release sidecar handshake, absent Release debug CDP/fault hook, retained bounded incident evidence, independent persisted-state mismatch detection, and owned cleanup. NSIS/WiX is unavailable, so only an isolated portable Release package was built and launched. No S7 work was started.
- Source fingerprints: `src/tauri.rs` SHA-256 `74717360F3A9350F324BD44589970B624EBB9EE6C0179E4C8B95A44D63E6C461`; `fixtures/tauri/src-tauri/src/target_agent.rs` `99D032EB41CA1CD972E324AB497283CCCE20B9B150FEA6020DB2646B44CCD1A8`; `workers/target-mcp/QaForge.TargetMcp/Program.cs` `1ADBE6B3D928203CDCA6910E216F0CFBD9F4C44E44F9B3EE758F4663C0F92374`.

## Pre-S7 repairs

The subsequent full locked Rust suite passed all 140 tests, including WinForms and WPF, after the pointer input and test-lock fixes. The Tauri fixture suite passed in Debug (4) and Release (3), and the rebuilt fixture passed the focused Tauri desktop suite (3). Cached NSIS produced the x64 setup executable with its four Release sidecar files, verified by archive inspection. Installation and uninstallation remain untested. See docs/tasks/S5-T02.md and docs/tasks/S6-T03.md. S7 has not started.

## S7 intelligence implementation

The user authorized S7. All three first implementations are present in the CLI. Full locked serial regression passed 153 tests on rerun (exit 0). The first full run stopped on the existing Chrome screenshot geometry test, which passed in isolation and in the clean rerun. Formatting and Clippy passed.

- S7a source-index uses a bounded Rust/TSX Tree-sitter index and local SQLite cache. The scale test compared 1,100+ functions and 320 controls, including cache reuse and incremental edit/rename/delete equivalence. The approved Tauri fixture rehits 6/6 cache entries and reports 27 symbols, 21 test IDs, 138 syntactic edges and one parse-error file. Compiler-resolved links and additional source languages remain outside the verified coverage. See docs/tasks/S7a-T01.md.
- S7b performance recorded three baseline and three seeded slow runs on the real web fixture. Median search latency rose from 63 ms to 388 ms. Startup, CPU and memory data refer to the dev workload. Packaged workload and runtime traces remain unmeasured. See docs/tasks/S7b-T01.md.
- S7c business-oracle passed six tests for the dedicated synthetic HTTP/SQLite fixture, including wrong persisted totals and missing evidence. The real Tauri wrong-total scenario passed the regression using the existing JSON persistence oracle. The new HTTP/SQLite oracle still uses a seeded UI observation and is not integrated with the Tauri GUI. See docs/tasks/S7c-T01.md.
- Source SHA-256 fingerprints: src/source_graph.rs E434C486B9C2413D2359544879B68A1F60494DE939DC7B976C2704D459D66B99, src/performance.rs 298F229935E4FB3ACE4DC155F05A0189E8D2EBF5C603E718256D30A3D5137631, src/business_oracle.rs CFF88A738C75A1F1D0E99CA6671C3E9E36107C68C432AA835473BE388FD7864A.


## S8 verification and S9 code review & hardening - 2026-11-30

- **S8 verified:** Fixed `scripts/qa-gate.ps1` (`--userconfig`/`--globalconfig` using distinct temporary empty `.npmrc` files instead of `NUL` on Windows). `scripts/test-gate.ps1` passed **12/12**, `scripts/qa-gate.ps1 -Mode manual -Commit 75487d9db5c61182fcdb6829d9682234cd8811c6` passed (`exit 0`), and `cargo run --locked -- pilot-report` exited `0` with read-only historical verdict reporting. See [S8-T01](docs/tasks/S8-T01.md) and [S8-T02](docs/tasks/S8-T02.md).
- **S9 completed:** Starting revision `75487d9`. Extracted `src/lib.rs` and `src/cli.rs` (`FlagScanner`), decomposed `src/ai/` (`mod.rs`, `config.rs`, `transport.rs`, `tests.rs`) and extracted `tests.rs` submodules for `pilot_report`, `runtime`, `browser/visual`, and `design`. Implemented redacted `fmt::Debug` on `AiConfig`, `mcp::BoundedLineChannel` (16 MiB / 15 s) for `WindowsMcpClient` and `verify_release_sidecar_stdio`, `BM_CLICK` fallback in `WindowsUiDriver.cs`, `AttachThreadInput` in `Win32Native.cs`, `.gitattributes`, and removed the stray `%SystemDrive%` directory. See [S9-code-review.md](docs/reviews/S9-code-review.md) and [S9-T01](docs/tasks/S9-T01.md).
- **Verification:** `cargo fmt --all -- --check`, `cargo clippy --all-targets --locked -- -D warnings`, `cargo build --locked`, and `dotnet build QaForge.Windows.sln --no-restore` (`Debug` and `Release`) all exited `0`. Full `cargo test --locked -- --test-threads=1`: **154 passed, 2 failed** (unit tests 84/84 passed including new `ai_config_debug_redacts_api_key` and `bounded_line_channel_*` tests; `tauri_desktop` 3/3 passed; `windows_desktop` 2/4 passed — `s5_winforms_real_uia_dpi_capture_semantic_vs_physical_forms_and_oracles` and `s5_wpf_debug_and_release_external_mode_end_to_end` were blocked by `EnsureForeground` failing in the current desktop session state, and re-running `windows_desktop` confirmed the same foreground block). Independent second-reviewer review remains outstanding.


## S10 agent core and multi-provider AI - 2026-11-30

- Starting revision `9048a49`. Implemented `src/agent/` (`provider.rs`, `tools.rs`, `budget.rs`, `mod.rs`, `tests.rs`), generalized `src/ai/transport.rs` (`HttpEndpoint` + `post_json` via WinHTTP TLS / loopback HTTP with zero new crate dependencies), and wired `ui_automation chat` (single-shot JSON and interactive REPL) in `src/cli.rs`.
- Providers supported: `gemini`, `openai`, `anthropic` (cloud egress denied unless `QA_AI_ALLOW_CLOUD=true` + allowlists), and local `ollama` (`http://127.0.0.1:11434`, works with cloud egress off).
- Verification: `cargo fmt --all -- --check`, `cargo clippy --all-targets --locked -- -D warnings`, `cargo build --locked` all exit `0`; `agent::tests` (5/5), `outcome_cli` (12/12), and `cargo test --locked --lib` (89/89) passed. Live cloud provider endpoints and live Ollama daemon calls were not exercised; desktop GUI tests were not re-run in S10. See [S10-T01](docs/tasks/S10-T01.md).

## Continued S8 gate verification

The release gate passed 12 contract cases and real offline Chrome replay on an isolated clean revision. A separate revision that returned the wrong identity was blocked at mandatory smoke. Both reports matched their digests and confirmed cleanup. The disposable worktree was unchanged. The patched gate also passed committed HEAD 9048a49dcec07b0c1c49c2068ec516973e94d1f0. This verifies the registered web gate, with CI mode exercised locally. No hosted CI execution or push took place. See docs/tasks/S8-T01.md. Gate script SHA-256 AE5B94465473F1024A0C9A40F418FD986CB2AD2465E77ADBD35128B0862876E2.

The five existing S10 agent tests also passed on a focused rerun using loopback mocks. That check did not exercise live provider endpoints.

## S10 policy repair and live local acceptance

Strict tool inputs, synthetic fixture scope, interactive or headless approval, and budget enforcement were tightened. The rebuilt headless CLI passed a live synthetic prompt on installed Ollama qwen3-vl:2b with zero tool calls or estimated USD. All 96 library and 12 outcome CLI tests passed in a serial rerun with Chrome permissions, including 12 agent tests. Clippy and formatting passed. Cloud providers passed loopback mock checks. Live cloud and live Ollama tool execution remain unverified. See docs/tasks/S10-T01.md.

## Chat-first QA planning review

[PLAN-16](docs/tasks/PLAN-16.md) links the BA register, implementation sequence and QA audit. Fresh focused Windows checks passed 6 business-oracle, 5 story and 4 graph tests plus Studio typechecking. The offline project story returned incomplete (exit 1). Invoice print verification is a proposed workflow with specified regression cases.

## S11 through S14 verification

- S11 Studio runs from its separate embedded Debug artifact. The direct CDP smoke exercised chat confirmation, the live step timeline, a 15-step real web replay, zero model calls during replay, the redacted screenshot preview and cleanup. Studio TypeScript/Vite, locked Windows Debug build, 4 Studio unit tests and Release compile check passed. See docs/tasks/S11-T01.md.
- S12 GitOps runs bounded read-only diff inventory. Seven tests passed, including local bare repositories and recorded GitHub/GitLab/Azure DevOps payloads. The registered public GitHub clone succeeded with redirects disabled and with no checkout. See docs/tasks/S12-T01.md.
- S13 schema v2, grammar expansion, FTS and syntactic impact passed four tests. The live Tauri index had all six cache hits on a repeat, 199 edges, six search hits for ipc_login and three impacted files for the Rust host input. Synthetic source index benchmark observed 138.28 ms cold and 14.42 ms warm. See docs/tasks/S13-T01.md.
- S14 live action, feature and project stories each passed through real Chrome. Local qwen3-vl:2b reported 84, 167 and 763 prompt tokens for the three scoped contexts. Five focused story tests passed, including incomplete verdict on missing runtime evidence. See docs/tasks/S14-T01.md.
- Final cargo test --locked -- --test-threads=1 returned 0 with 188 passed, 0 failed and the explicitly gated Studio test ignored. The same Studio test was run separately and passed. Root formatting and strict Clippy passed. S15 and S16 were outside this batch.
Source SHA-256 fingerprints: studio.rs=0B3A55239D02D0AB5C0939EC1287CE3A561E49579B7F6697DCBB5B11D7425370, clone.rs=F8827B1893CB0375857F99F9AFDEC679D651D52F7374CEFCA816893A8E8C60DB, source_graph.rs=B1120017AFDE7B8EB8AD046910D27B2057CE933B7D81E432639F6B705B8C3565, mod.rs=E19BBB4BCC327E05274CF87D3AD04349AD4B4770CE916511BBC9D6C9A779335C


## S12-B01 backend log intelligence & target audit-log oracle - 2026-11-30

- Starting revision `1ffa938`. Added `src/backend_logs/` (`cursor.rs`, `parsers.rs`, `audit.rs`, `mod.rs`, `tests.rs`), wired `backend_logs_scan` and `audit_log_verify` into `src/agent/tools.rs`, and added `ui_automation backend-logs` and `ui_automation audit-verify` to `src/cli.rs` with zero new crate dependencies.
- Verification: `cargo fmt --all -- --check`, `cargo clippy --all-targets --locked -- -D warnings`, and `cargo test --locked --lib backend_logs::tests` (4/4 passed) all exited `0`. Live external FastAPI/Django/Flask/Rust server processes were not spawned in S12-B01; parsing and audit checks were verified against synthetic log/JSONL fixtures. See [S12-B01](docs/tasks/S12-B01.md).


## S15–S16 chat-first Studio, invoice print, BA/QA reports & verification - 2026-11-30

- Reconciled and repaired `studio/src-tauri/src/studio.rs` (`detect_replay_intent` preserves explanatory-question exclusion while matching `"Please replay WEB-FORM-001"`), `studio/src/invoice.css` (`box-sizing: border-box` prevents horizontal overflow at 200% zoom), and `src/studio_smoke.rs` (wait for `chat-send-btn` enabled state after `set_react_input_value`; check `scrollWidth <= clientWidth` at 200% zoom).
- Verified Studio unit tests (`cargo test --locked --offline --manifest-path studio/src-tauri/Cargo.toml --features tauri/custom-protocol`: **5/5 passed**), `studio` TypeScript typecheck & Vite build (`exit 0`), `real_invoice_print_matrix_checks_delivered_bytes` (**1/1 passed** in 110.08 s against real Chrome Print + Windows Save As PDF for P01–P08), `studio_webview2` smoke (**2/2 passed** in 12.43 s: `studio_webview2_chat_replays_the_approved_web_fixture` and `studio_webview2_invoice_chat_reports_print_fault_and_repaired_rerun`), `qa-check D01/D02/D03` (all `exit 0`), and `workspace report synthetic-billing --pdf` (`4/4` approved rules verified; generated `BA.md`, `QA.md`, `QA.html`, `QA.pdf`, `coverage.md`).
- Remaining limits: signed release installer install/upgrade/uninstall on a clean Windows host and live cloud provider calls were not executed; `windows_desktop` physical foreground tests remain dependent on an unlocked interactive Windows desktop session.
- Interactive locked serial regression subsequently passed 197 tests, including all four Windows desktop checks and all three Tauri integration checks. The three gated tests passed separately. After tightening workflow approval scope, the Studio smoke passed again with a real missing page failure `chrome-1796052229055-3052-0` and a linked four page rerun `chrome-1796052232288-3052-1`. The repaired local gate passed nine offline checks. Generated billing and ledger coverage reached 4/4 and 1/1 approved rules, respectively. A real ledger trigger returned its prior receipt on retry, and a scheduled tick printed once and skipped the next tick before it was due. See [S15](docs/tasks/S15-CHAT-QA.md) and [S16](docs/tasks/S16-CHAT-QA.md).

## S17 SPIL-REO, custom MCP and Studio upgrade - 2026-11-30

- Studio registers 40 new commands and retains its 23 existing commands. The scoped custom MCP passed live stdio discovery for all eight groups. SPIL-REO’s `development` ref at `a8bf5b25a20dabdf85a5e74a5de632b0fb4fce20` produced a read-only function diff with five changed paths and eight changed functions under the repository owner’s account.
- The final locked serial Rust suite exited 0 with 227 passed and four separately gated checks. The separate locked library run exited 0 with 149 passed. Root and Studio formatting, strict offline root Clippy, TypeScript, Vite, and the locked Studio build exited 0. Studio’s Rust suite passed 7/7, both .NET configurations built with zero warnings or errors, and `scripts/test-gate.ps1` passed 12/12.
- All three WebView2 smokes passed in the normal Windows session. Studio captured the expected missing-page result `chrome-1796056604454-13960-0` and linked the verified four-page rerun `chrome-1796056608008-13960-1`. The owned Chrome print-preview profile keeps occluded windows active through native print automation.
- The separately gated delivered-PDF invoice matrix passed in 71.25s with the same Chrome repair. Its verified linked rerun was `chrome-1796056825215-9660-24`.
- The HTTP security check is a passive header audit. Studio Hurl checks the approved fixture contract, and webhook delivery was verified with a synthetic loopback receiver. Live provider and Teams endpoint verification remain open. See [S17-REO-UPGRADE](docs/tasks/S17-REO-UPGRADE.md) for exact commands, initial failures and source SHA-256 fingerprints.
- Key SHA-256 fingerprints are `platform_ipc.rs` `C488BD1AEA10B73B90568432C99ABA7AB06B253F00E715881CE5696EA7F0CB08`, `mcp_tools.rs` `3A7EEADCA68A944333CC8846DA6065BE82D5A7B28C46C765682673C3C966B2D0` and `src/browser/mod.rs` `286B3D1FBD5834CF590C0E21CD9865EFB811351508D2B122A9B8E87C400B5A7A`.

## Portable architecture review and code quality skill

- The architecture plan (archived) maps the startup and target-resolution issues to five implementation stages and links BA rules, test cases, evidence and primary platform documentation.
- The built-in `#qe-code-quality-evidence` skill is covered by the loader test. The normal Windows locked library run passed 149 tests and skipped four gated tests. Formatting and plan path validation passed. See the [review record](docs/tasks/PORTABLE-ARCHITECTURE-PLAN.md) for exact results and fingerprints.
- The authorized implementation adds Open Folder, bounded package discovery, selected-folder Code Quality and GitOps, and the shared `inspect-folder` CLI. Studio releases can be packaged with `./studio/scripts/start-studio.ps1 -Package`. The release opened from a renamed path with spaces and Unicode. The updated Rust library suite passed 150 tests, Studio passed 7, and the synthetic gate passed 12. See the [implementation evidence](docs/tasks/PORTABLE-ARCHITECTURE-PLAN.md#implementation-verification).
- All three interactive WebView2 smokes passed against the updated Studio. The platform smoke covered folder restore and source analysis. The approved invoice smoke proved the expected failing print and linked passing rerun.


## Studio matte UI and chat redesign

- All ten Studio views use the light and dark matte themes, grouped navigation, and shorter copy. Invoice chat keeps the composer in view and shows steps from recorded evidence. The frontend still calls the same 63 registered Tauri commands.
- Studio typecheck and Vite build passed. Studio Rust tests passed 7/7 and WebView2 smoke tests passed 3/3. The WebView2 checks exercised all ten views in both themes at 1280 px and 400 px, the approved web replay, and the invoice failure and verified rerun.
- The running Studio process held the standard Debug executable open. The verified embedded binary is `studio/src-tauri/target/debug/qa-forge-studio-matte.exe`. See [STUDIO-MATTE-UI](docs/tasks/STUDIO-MATTE-UI.md) for evidence, commands, and source fingerprints.

## Chat-first project intake

- The Windows launcher starts terminal chat. Selecting a project generates a local SQLite index and JSON knowledge and function graphs before project questions are accepted. Reports attach as cited evidence. Project chat uses bounded tools and local Ollama.
- The approved Tauri fixture produced 388 call sites and five library declarations. The terminal traced 27 call sites from its Rust entry file and retrieved the expected line from an attached synthetic report. Focused workspace, source graph, and agent suites passed 22 tests. Strict all-target Rust Clippy passed.
- Static resolution gaps, partial parsing, binary report metadata, and the mock model verification are recorded in [CHAT-PROJECT-INTAKE](docs/tasks/CHAT-PROJECT-INTAKE.md).
- Intake now generates a file structure graph, a readable structure report, and a source-backed BA. The SPIL Mini ERP terminal run generated all six artifacts, including 3,507 call sites and 28 workflow declarations. Ten files were partially parsed. The rebuilt Studio passed the interactive WebView2 smoke, which verified that project restore displays the artifacts before manual checks. See the [follow-up verification](docs/tasks/CHAT-PROJECT-INTAKE.md#follow-up-on-the-spil-mini-erp-selection).

## Studio QA Chat presentation build

- QA Chat and QA Lab use the selected project. The interactive smoke passed in 6.15 seconds and produced a QA report and PNG for a synthetic page with a deliberate accessibility issue. ERP GitOps returned six known refs, an attributed commit, and a text diff. Code Quality inspected 78 source files and three lockfiles.
- The ERP intake generated 100 draft stories, 300 test cases, and a coverage matrix for 188 files. Gemini 3.8 Flash passed a live synthetic connectivity check. See the [presentation verification](docs/tasks/STUDIO-QA-CHAT.md#presentation-follow-up).
- Selected-project shortcuts now route through QA Chat when Ollama is unavailable. The rebuilt desktop passed the interactive smoke in 6.60 seconds and the agent suite passed 14 tests. See the [connection refusal follow-up](docs/tasks/STUDIO-QA-CHAT.md#connection-refusal-follow-up).
- QA Chat displays request activity and model token usage and supports cooperative stop. The interactive smoke verified cancellation during a delayed HTTP response, final usage status, and normal screenshot reporting. See the [verification record](docs/tasks/STUDIO-QA-CHAT.md#stop-activity-and-token-usage).
- QA Chat follows code-quality findings with source walkthroughs and carries function scope across explanation follow-ups. The ERP and browser verification passed. See [Source explanation follow-up](docs/tasks/STUDIO-QA-CHAT.md#source-explanation-follow-up).
- QA Chat plans combined requests and executes supported steps through the registered MCP handlers. An interactive Studio run verified the configured Gemini key, read fixture source, passed the 15-step synthetic replay, saved a screenshot and report, and confirmed Chrome cleanup. See [Agent plans and runs the QA request](docs/tasks/STUDIO-QA-CHAT.md#agent-plans-and-runs-the-qa-request).
- The configured SPIL Mini ERP runtime now indexes the selected project, drafts cases, and launches the real app against a disposable LocalDB catalog. The Studio smoke verified valid and invalid login, the order-form failure and its unchanged stock, successful backend order creation with the required fields, a stock change of 10 to 8, the empty Orders UI, and the print blocker. It saved five screenshots. See [Isolated SPIL Mini ERP workflow](docs/tasks/STUDIO-QA-CHAT.md#isolated-spil-mini-erp-workflow).
- Gemini 3.5 Flash-Lite drafted login cases and Studio loaded the isolated ERP profile from the local `.env`. The fresh WebView2 run passed three login checks with zero blocked workflow steps. See [Gemini 3.5 and fresh login verification](docs/tasks/STUDIO-QA-CHAT.md#gemini-35-and-fresh-login-verification).
- QA Chat now prioritizes executed verdicts and keeps screenshots, drafts, and source evidence expandable. Interactive login and order tests verified the new display and the direct temporary-account answer. See [Compact QA Chat results](docs/tasks/STUDIO-QA-CHAT.md#compact-qa-chat-results).
- QA Chat preserves conversation requests as a distinct runtime surface. The real ERP assistant accepted a product order through chat, displayed a receipt matched to LocalDB, and reduced stock from 10 to 8. The Studio smoke passed. See [Preserve the requested chat surface](docs/tasks/STUDIO-QA-CHAT.md#preserve-the-requested-chat-surface).
- QA Chat uses BA and source evidence to scope read-only assistant checks and lets Gemini select a follow-up based on observed results. Live Studio verified the ERP inventory list and product detail against LocalDB, and the assistant-order regression passed. See [Evidence-driven read-only assistant checks](docs/tasks/STUDIO-QA-CHAT.md#evidence-driven-read-only-assistant-checks).

## Business-Driven QA Phase 1

- The synthetic D01 order check now requires the current typed rule hash and an audited human approval. The oracle computes expected totals from fixture inputs and fails closed on missing or stale evidence. Studio WebView2 displayed the exact rule hash and rejected a stale approval request.
- The full Rust suite passed 245 tests with 0 failed and 7 ignored. A separate live Tauri test verified four normal order observations and rejected the seeded wrong durable total. Formatting, strict Clippy, Rust build, Studio typecheck and build, and desktop compilation exited 0. The native confirmation was not used to approve the rule. See the [Phase 1 verification record](docs/tasks/BDQA-P1.md#verification-after-the-final-code-edit).

## Business-Driven QA Phase 2

- The SQLite workflow persists stages, checkpoint deadlines, response provenance, bounded retries, and rule/build/fixture bindings. Live Studio reopened a saved clarification after restart, resumed it once, rejected replay, and kept the typed BA gate closed when a note claimed approval.
- The final full Rust suite passed 254 tests with 0 failed and 7 ignored. Formatting, strict Clippy, Rust build, Studio typecheck and build, and desktop compilation exited 0. The registered Tauri order oracle passed separately. See the [Phase 2 verification record](docs/tasks/BDQA-P2.md#verification-after-the-final-code-edit).

## Business-Driven QA Phase 3

- BA sync persists versioned nodes and links from pinned Git source. The SQLite fixture showed that a changed approved rule makes its dependent tests and evidence stale while preserving unrelated coverage. Studio repeated a sync with the same revision and used that revision in the L1–L5 view.
- The final Rust suite passed 259 tests with 0 failed and 8 ignored. A separate Chrome probe correlated an actual CDP request with its backend log and rejected a stale run identity. Formatting, strict Clippy, Rust build, Studio typecheck, frontend build, and desktop build exited 0. See the [Phase 3 verification record](docs/tasks/BDQA-P3.md#verification).

## Business-Driven QA Phase 4

- Studio accepted sanitized Jira-format fixtures and recorded human triage. A live WebView2 smoke checked that a change request stopped before verification and that a confirmed defect exposed the pinned fixture contract.
- A live replay reproduced the seeded defect on the pinned baseline and verified the corrected candidate against independently computed expectations across CDP, HTTP, and SQLite. Focused tests covered absent reproduction, mismatched identity, missing observations, a regression, and lost approval. The verifier recommended closure for the verified pair.
- The full Rust suite passed 277 tests with 0 failed and 9 ignored. Formatting, strict Clippy, Rust build, Studio typecheck, frontend build, and desktop build exited 0. See the [Phase 4 verification record](docs/tasks/BDQA-P4.md#verification).

## Business-Driven QA Phase 5

- Implemented versioned project-agnostic JSON test-plan generation (`src/test_plan/`), deterministic CI/GitOps bound-manifest release gate (`src/gitops/release_gate.rs`, `src/gitops/controlled_release.rs`), and the controlled React + Rust + SQLite checkout fixture and evaluation harness (`fixtures/checkout/`, `src/checkout/`).
- Formatting, strict Clippy, root debug build, Studio typecheck, Studio Vite build (2,278 modules), and Studio Tauri desktop build (`tauri/custom-protocol`) all exited 0.
- `cargo test --locked --no-fail-fast -- --test-threads=1` passed **300 tests** (227/227 library unit tests + 73/73 across 15 integration test binaries, 11 ignored). Only `windows_desktop` failed 2/4 (`s5_winforms_real_uia_dpi_capture_semantic_vs_physical_forms_and_oracles` and `s5_wpf_debug_and_release_external_mode_end_to_end`) on Windows foreground input lease checks; 11 `#[ignore]`d live/Studio smoke tests were not re-run. See the [Phase 5 verification record](docs/tasks/BDQA-P5.md#verification).

## Graph-grounded QA planning, UI/backend routing, and backend log checks - 2026-12-03

- Cleared stale `.qa-data` run/graph/visual/browser caches (preserving `.qa-data/workspaces`) and updated `project_graph` to seed `source.sqlite3` from the latest snapshot and prune older snapshots to keep 2.
- Added `DotNet` log/exception parsing in `src/backend_logs/`, graph-grounded planning & conversation history in `src/qa_workflow.rs` and `src/workspace/`, natural chat-order routing + `SpilMcpServer` contract checks + runtime log capture & `backend_logs::scan_backend_logs` verification in `src/erp_qa.rs`, and graph/log panels + history forwarding in `studio/src/views/ProjectChat.tsx`. Target ERP checkout (`E:\spil\spil-mini-erp`) was not edited.
- Verified `cargo fmt --all -- --check`, `cargo clippy --all-targets --locked -- -D warnings`, `npm --prefix studio run typecheck`, `node studio/scripts/run-vite.mjs build` (2,278 modules), Studio Rust formatting & `7/7` unit tests, and rebuilt `studio/src-tauri/target/debug/qa-forge-studio-evidence-agent.exe` (all exit 0). Focused sandboxed unit suites passed (`backend_logs::tests` 5/5, `qa_workflow::tests` 5/5, `mcp_tools::tests` 3/3); full sandboxed `--lib` run reported 195 passed, 34 failed, 11 ignored (34 failures were loopback/Chrome/git sandbox restrictions). Live ERP/WebView2 smoke and second-reviewer review remain pending. See [QA-CHAT-GRAPH-PLAN](docs/tasks/QA-CHAT-GRAPH-PLAN.md).

## Stage A: Project-agnostic runtime profile & universal QA runner - 2026-12-03

- Added `src/workspace/profile.rs` (`ProjectRuntimeProfile`, `.qa-forge.json` / `.qa-data/workspace-profiles/` auto-discovery across Node/React/Vite, Rust/Tauri/Axum, Python FastAPI/Flask/Django, .NET, and SQLite with allowlisted commands, loopback URLs, and read-only SQL checks).
- Added `src/universal_qa.rs` + `OwnedBrowser::navigate_loopback`/`capture_png_to`, registered `project_run_universal_qa` in `src/mcp_tools.rs`, routed non-ERP workspaces in `src/qa_workflow.rs`, and added `ipc_get_runtime_profile` / `ipc_save_runtime_profile` plus the Runtime profile panel in `studio/src/views/ProjectReviewView.tsx`.
- Verified `npm --prefix studio run typecheck` & Vite build (2,279 modules), `cargo fmt`, strict `cargo clippy --all-targets --locked -- -D warnings`, `workspace::profile::tests` (1/1), `workspace::test_catalog::tests` (1/1), `browser::tests::summarizes_cdp_network_and_console_events` (1/1), `universal_qa::tests::sqlite_oracle_and_backend_log_scan_work_for_generic_project` (1/1), `qa_workflow::tests` (5/5), `mcp_tools::tests` (3/3), `backend_logs::tests` (6/6), Studio Rust fmt & tests (7/7), and rebuilt `qa-forge-studio-evidence-agent.exe` (all exit 0). Added `Tauri`, `ReactVite`, `Pytest`, and `CargoTest` log parsing, live CDP Network Lab & Console issue monitoring, `src/workspace/test_catalog.rs`, and the **Test cases & evidence** Studio tab (`studio/src/views/TestCasesEvidenceView.tsx`). In an earlier sandbox run, `loopback_http_probe_verifies_status_and_body` hit sandbox loopback socket block (`os error 10013`). See [STAGE-A-UNIVERSAL-QA](docs/tasks/STAGE-A-UNIVERSAL-QA.md).
- **Follow-up repair & cache reset (2026-12-03):** Fixed the 4,000-byte cutoff in `gemini_qa_request` (`16,000` bytes / `25,000` ms) so Gemini planning & drafting are not rejected locally, eliminated `IsError = False` false positives in `src/backend_logs/parsers.rs`, filtered stop-words/test symbols from `qa_context` traces in `src/workspace/project_graph.rs`, updated `requests_conversation` + `read_chat::plan` (`src/qa_workflow.rs`, `src/erp_qa/read_chat.rs`) to test general assistant health queries against `/chat`, pointed `studio/scripts/start-studio.ps1` to newly built `studio/src-tauri/target/debug/qa-forge-studio-universal.exe` (`qa-forge-studio-evidence-agent.exe` was locked open), and cleared all `.qa-data` caches except `.qa-data/workspaces`. Verified after final edit: `cargo fmt --all`, strict `cargo clippy --all-targets --locked -- -D warnings`, `backend_logs::tests` (7/7), `qa_workflow::tests` (5/5), `workspace::project_graph::tests` (1/1), `erp_qa::` (1/1 passed, 1 ignored), Studio Rust tests (7/7), and `qa-forge-studio-universal.exe` link all exited 0. Live Gemini & interactive ERP WebView2 re-run pending user restart of Studio.
- **Closed-loop dynamic scenario runner (2026-12-03):** Added `src/dynamic_runner.rs` (live DOM observer with `<select>` options, React input setters, CDP click/Enter/navigation, `wait_text`/`wait_url`, read-only `sql_assert`, and `VariableLedger` synthetic credential isolation) wired into both `src/universal_qa.rs` (with live SQLite schema inspection) and `src/erp_qa.rs` / `src/qa_workflow.rs` (`dynamic_scenario` intent with live LocalDB schema + read-only SQL verification for multi-step user/role/CRUD/chat workflows without hardcoded test scripts). Follow-up repair added sub-goal decomposition + Rust premature-`finish` guard (`decompose_goal_subgoals`, `completed_subgoal_ids`), 250 ms React settle wait, and automatic route/assertion screenshots. Verified after final edit: `cargo fmt --all`, strict `cargo clippy --all-targets --locked -- -D warnings`, `dynamic_runner::tests` (4/4), `universal_qa::tests::sqlite_oracle_and_backend_log_scan_work_for_generic_project` (1/1), `qa_workflow::tests` (5/5), and `qa-forge-studio-dynamic.exe` build all exited 0; cleared `.qa-data` caches preserving `.qa-data/workspaces`. See [STAGE-A-UNIVERSAL-QA](docs/tasks/STAGE-A-UNIVERSAL-QA.md).
- **Clear project cache MCP tool & UI controls (2026-12-03):** Added `clear_project_cache` ([src/workspace/mod.rs](src/workspace/mod.rs)), MCP tool `project_clear_cache` ([src/mcp_tools.rs](src/mcp_tools.rs)), `ipc_clear_project_cache` ([studio/src-tauri/src/workspace_ipc.rs](studio/src-tauri/src/workspace_ipc.rs)), top-bar **Clear cache** button ([studio/src/StudioShell.tsx](studio/src/StudioShell.tsx)), and **Clear cache automatically when opening or restoring a folder** option ([studio/src/lib/workspace.ts](studio/src/lib/workspace.ts), [studio/src/views/ProjectReviewView.tsx](studio/src/views/ProjectReviewView.tsx)) so projects can be tested completely from scratch. Verified after final edit: Studio typecheck & Vite build (2,279 modules), `cargo fmt`, strict `cargo clippy --all-targets --locked -- -D warnings`, `workspace::tests` (3/3), `mcp_tools::tests` (3/3), Studio Rust tests (7/7), and `qa-forge-studio-dynamic.exe` rebuild all exited 0; cleared `.qa-data` caches preserving `.qa-data/workspaces`. See [STAGE-A-UNIVERSAL-QA](docs/tasks/STAGE-A-UNIVERSAL-QA.md).
- **NVIDIA NIM provider support (2026-12-03):** Added `ProviderKind::Nvidia` (`NVIDIA_API_KEY`, `integrate.api.nvidia.com/v1`, `QA_NVIDIA_MODEL`) across [src/agent/provider.rs](src/agent/provider.rs), [src/agent/tools.rs](src/agent/tools.rs), [src/cli.rs](src/cli.rs), [src/workspace/mod.rs](src/workspace/mod.rs), Studio Settings dropdowns, and [.env.example](.env.example), then switched default `QA_AI_PROVIDER=nvidia` (`nvidia/nemotron-3.5-super-vl-120b-a12b`), disabled NIM thinking overhead (`chat_template_kwargs: {"enable_thinking": false}`), replaced hardcoded `"Waiting for Gemini..."` labels with `"Waiting for AI planner..."`, hardened `dynamic_runner.rs` (keep Admin session on `/dashboard`, filter eye-toggle noise, guard password fills strictly), and added UTF-8 BOM stripping to `parse_dotenv_str` ([src/ai/config.rs](src/ai/config.rs)). Verified after final edit: `cargo fmt`, strict Clippy, `cargo build --locked --offline`, `dynamic_runner::tests` (4/4), `qa_workflow::tests` (5/5), and `qa-forge-studio-nim-v2.exe` build all exited 0; cleared `.qa-data` caches preserving `workspaces`. See [STAGE-A-UNIVERSAL-QA](docs/tasks/STAGE-A-UNIVERSAL-QA.md).
- **Vertex Express API key fix, resilient planner JSON, & generic blast-radius verification (2026-12-03):** Restored `.env` `QA_GEMINI_KEY_ENV=GEMINI_API_KEY` and added automatic Vertex AI Express Mode (`AQ.` key -> `https://aiplatform.googleapis.com/v1/publishers/google`) routing/allowlisting in [src/ai/config.rs](src/ai/config.rs) and [src/agent/provider.rs](src/agent/provider.rs) (plus repo `.env` loading in [studio/src-tauri/src/studio.rs](studio/src-tauri/src/studio.rs)). Hardened JSON payload extraction and tolerant plan parsing across [src/workspace/mod.rs](src/workspace/mod.rs), [src/qa_workflow.rs](src/qa_workflow.rs), and [src/dynamic_runner.rs](src/dynamic_runner.rs), and fixed `local_plan` so multi-actor workflow prompts always include runtime verification. Added project-agnostic, zero-hardcoding blast-radius discovery (`Project::compute_blast_radius` in [src/workspace/project_graph.rs](src/workspace/project_graph.rs)) and downstream cross-screen/DB state-delta verification in [src/dynamic_runner.rs](src/dynamic_runner.rs), [src/qa_workflow.rs](src/qa_workflow.rs), and [studio/src/views/ProjectChat.tsx](studio/src/views/ProjectChat.tsx). Verified after final code edits: `cargo fmt`, strict Clippy (`-D warnings`), Studio typecheck & Vite build (2,279 modules), `qa_workflow::tests` (6/6), `dynamic_runner::tests` (4/4), `mcp_tools::tests` (3/3), `ai::tests` (4/4), `agent::tests` (16/16), `workspace::` (8/8), Studio Rust tests (7/7), and `qa-forge-studio-nim-v2.exe` link all exited 0; live cloud HTTPS calls and interactive WebView2 ERP execution were not run in this verification pass. See [STAGE-A-UNIVERSAL-QA](docs/tasks/STAGE-A-UNIVERSAL-QA.md).
- **Temporary `agy_cli` provider integration (2026-12-03):** Added `ProviderKind::AgyCli` (`agy_cli`, defaulting to `QA_AGY_MODEL=gemini-4-hydrogen-low`) in [src/agent/provider.rs](src/agent/provider.rs) executing installed `agy.exe` in sandboxed non-interactive print mode (`--print=... --output-format json --disable-slash-commands --sandbox --print-timeout`), wired `agy_cli` into [src/cli.rs](src/cli.rs), [studio/src/views/SettingsView.tsx](studio/src/views/SettingsView.tsx), [studio/src/App.tsx](studio/src/App.tsx), [.env.example](.env.example), and switched `.env` to `QA_AI_PROVIDER=agy_cli` (`QA_AI_ALLOWED_PROVIDERS=gemini,nvidia,agy_cli`). Verified after final code edits: `cargo fmt`, strict Clippy (`-D warnings`), Studio typecheck & Vite build (2,279 modules), `agent::tests` (17/17, including `agy_cli_provider_enforces_cloud_policy_and_parses_json_output`), `qa_workflow::tests` (6/6), `dynamic_runner::tests` (4/4), Studio Rust tests (7/7), and `qa-forge-studio-nim-v2.exe` link all exited 0. End-to-end QA Chat workflow execution through `agy_cli` remains pending live Studio run. See [STAGE-A-UNIVERSAL-QA](docs/tasks/STAGE-A-UNIVERSAL-QA.md).
- **Dynamic runner locator/wait parity & recovered-retry fix (2026-12-03):** Unified `LABEL_FOR_JS` across `observe_dom`, `perform_fill`, and `perform_select` with trailing `*` normalization and `title`/`id` fallback, updated `perform_wait` to match visible element `aria-label`/`title`/`placeholder` alongside `innerText`, added a 250 ms post-action settle before same-turn `assert_text` plus 1,500 ms `assert_text` settle polling, and buffered recoverable intermediate turn failures in `pending_retry_failures` (discarded only when the scenario finishes `passed` cleanly, and flushed as `failed` on any unrecovered termination) in [src/dynamic_runner.rs](src/dynamic_runner.rs). Verified after final code edits: `cargo fmt`, strict Clippy (`-D warnings`), `dynamic_runner::tests` (5/5, including `fill_and_wait_scripts_match_observed_wrapper_labels_and_accessible_names`), `qa_workflow::tests` (6/6), Studio Rust tests (7/7), and `qa-forge-studio-agy-v3.exe` link all exited 0 (retargeted `studio/scripts/start-studio.ps1` because `qa-forge-studio-nim-v2.exe` was locked open). Live Studio ERP re-run pending. See [STAGE-A-UNIVERSAL-QA](docs/tasks/STAGE-A-UNIVERSAL-QA.md).

- **QA Chat question routing, Git diff Q&A, and prior-response context (2026-12-03):** Fixed [studio/src/views/ProjectChat.tsx](studio/src/views/ProjectChat.tsx) so questions, general project queries, Git diff questions, and follow-ups about prior responses default to `ipc_ask_project` with rich multi-turn history (`buildTurnHistory`) instead of falling through to `runWorkflow()` or hardcoded `ipc_gitops_func_diff`. Added `response` to `QaTurnContext` ([src/qa_workflow.rs](src/qa_workflow.rs)) and updated `ipc_ask_project` ([studio/src-tauri/src/workspace_ipc.rs](studio/src-tauri/src/workspace_ipc.rs)) + `ask_project_with_history` ([src/workspace/mod.rs](src/workspace/mod.rs)) to use the configured provider from `.env`/environment with bounded prior-turn responses, Git commit/patch diffs (including multi-commit comparisons like `"last two git diffs"` and non-parsed files such as Markdown), and indexed project/source/BA context. Verified after final code edits: `cargo fmt --all -- --check` & Studio `cargo fmt -- --check` (exit 0), `cargo clippy --all-targets --locked --offline -- -D warnings` (exit 0), `npm --prefix studio run typecheck` & `node studio/scripts/run-vite.mjs build` (2,279 modules, exit 0), `qa_workflow::tests` (7/7), `workspace::tests` (5/5) + all 10 `workspace::` unit tests (`checks_selected_source_and_records_real_http_outcomes` run outside sandbox for loopback sockets), Studio Tauri clippy (`-D warnings`) & tests (7/7), and built `qa-forge-studio-agy-v4.exe` (updating [studio/scripts/start-studio.ps1](studio/scripts/start-studio.ps1) because `qa-forge-studio-agy-v3.exe` was locked open). Live interactive model Q&A in Studio pending user restart. See [STAGE-A-UNIVERSAL-QA](docs/tasks/STAGE-A-UNIVERSAL-QA.md).
- **QA Chat Markdown rendering & balanced per-file Git diff context (2026-12-03):** Added [studio/src/components/MarkdownContent.tsx](studio/src/components/MarkdownContent.tsx) and wired it into [studio/src/views/ProjectChat.tsx](studio/src/views/ProjectChat.tsx) and [studio/src/StudioShell.tsx](studio/src/StudioShell.tsx) so headings, lists, bold/italic, inline/fenced code, blockquotes, and tables render cleanly instead of raw Markdown text, and tightened `explicitGitOpsCard` so conversational diff comparisons always reach `ipc_ask_project`. Updated [src/workspace/mod.rs](src/workspace/mod.rs) and [src/workspace/tests.rs](src/workspace/tests.rs) with `format_balanced_patch_excerpt` (one-line lockfile summaries + per-file fair diff budgeting so large early files like `README.md` or `Cargo.lock` no longer starve later changed files), compact overview context for Git questions, and a `20,000`-char prompt cap. Verified after final code edits: `cargo fmt --all -- --check` & Studio `cargo fmt -- --check` (exit 0), `npm --prefix studio run typecheck` & Vite build (2,280 modules, exit 0), root `cargo clippy` (`-D warnings`, exit 0), `workspace::` (11/11), `qa_workflow::tests` (7/7), Studio Tauri clippy (`-D warnings`) & tests (7/7), and rebuilt `qa-forge-studio-agy-v4.exe` (exit 0). Live Studio visual check pending user launch. See [STAGE-A-UNIVERSAL-QA](docs/tasks/STAGE-A-UNIVERSAL-QA.md).

## Direct Studio specialist coordination - 2026-12-10

- Compared BOT's MCP-backed controller with new_BOT's direct role-scoped agent dispatch. Studio now uses a Rust coordinator for read-only local specialist tools, and `/library <term>` uses the local knowledge handler without a model or MCP subprocess.
- Focused Rust agent, durable workflow, and external MCP stdio tests passed 13/13. Studio Rust tests passed 7/7. The focused live WebView2 library smoke passed. Formatting, strict Clippy, and the Studio build exited 0. The broader WebView2 smoke encountered an existing GitOps heading mismatch. See [AGENT-DIRECT-COORDINATION](docs/tasks/AGENT-DIRECT-COORDINATION.md).

## Studio report knowledge and branch review - 2026-12-10

- Studio uses ACP and cloud API-key chat providers. QA Chat indexes BA drafts, user-story drafts, and UTF-8 reports in a workspace SQLite store, with optional Gemini vectors for synthetic test documents. Report replies cite the file, content hash, and line span.
- Git comparisons pin local revisions and report committed JSX/TSX button changes alongside local graph and blast-radius evidence. QA Chat saves the last reviewed Git head per workspace.
- Verified a real Gemini report import and matching semantic citation, a two-branch Git fixture, and live WebView2 report intake, workspace isolation, and four chat widths. Studio tests passed 7/7 and external MCP tests passed 6/6. Formatting, strict Clippy, frontend build and desktop build exited 0. See [STUDIO-REPORT-KNOWLEDGE](docs/tasks/STUDIO-REPORT-KNOWLEDGE.md).

## Studio commit QA and Codex ACP - 2026-12-10

- QA Chat pins the base and candidate commits, reviews Git changes and the commit message, checks report citations and business coverage, and writes draft cases and `QA.md`. An exact approved synthetic checkout package can run the built-in pricing, smoke, and business oracle checks. Candidates without a bound approved runner remain blocked.
- Added Codex ACP read-only chat and an embedding preference independent of model selection. Report queries and approved synthetic excerpts reuse the workspace Gemini vector index and query cache across providers.
- The approved synthetic candidate passed 637 pricing checks, five smoke checks, and live UI/HTTP/SQLite oracle verification. All 24 seeded faults were detected. A synthetic live Codex prompt returned `READY`, the Gemini smoke verified a cache hit with zero embedding calls, and WebView2 verified the Studio chat route and provider switch. See [STUDIO-COMMIT-QA](docs/tasks/STUDIO-COMMIT-QA.md).

## Studio workspace cleanup - 2026-12-10

- Archived 69 generated or backup paths, including 24 older Studio executables. Retained the current runnable build and QA evidence. Verified the archive manifest and passed the live Studio WebView2 smoke. See [STUDIO-WORKSPACE-CLEANUP](docs/tasks/STUDIO-WORKSPACE-CLEANUP.md).

- Follow-up archived the standalone architecture experiment and removed unused helpers and duplicate Studio IPC. Rebuilt Studio and verified strict TypeScript and Rust checks plus both focused WebView2 smokes. The Windows cache stayed out of the repository root.

- Studio development launch was verified with npm's Tauri dev subcommand. Vite now ignores Rust build outputs to avoid Windows executable lock errors. The standalone desktop build was restored after the dev check.

## Repository documentation refresh - 2026-12-10

- Updated the Windows quick start, Studio usage guide, documentation index, and checkout fixture guide. Added the current agent and MCP architecture, and archived 11 superseded documents outside the tracked tree.
- Verified 29 local documentation links, TypeScript, the standalone desktop build, 7 Studio tests, 6 MCP stdio tests, and 15 workspace tests. Offline checkout evaluation returned zero incorrect baseline outputs across 637 pricing cases, passed all 5 smoke checks, and detected 24 seeded mutations. See [PUBLIC-DOCUMENTATION](docs/tasks/PUBLIC-DOCUMENTATION.md) for the verification record.
- With normal Windows desktop access, all 264 enabled core unit tests passed. Two Windows desktop integration tests failed in the full run and passed on a focused retry that also passed all worker smoke tests.

## Plain-language user guide - 2026-12-10

- Added the [user guide](doc/USER_GUIDE.md) and [seven-page PDF](doc/USER_GUIDE.pdf). Verified the PDF text and pagination and checked coverage against all ten sidebar destinations and five QA Chat tabs. Archived the two superseded root guides.
- Added the main agent and specialist roles diagram to section 6 in both formats. Verified that the PDF still has seven pages.

## Build repair and SOLID improvements - 2026-12-10

- Restored the four embedded invoice build inputs, extracted QA report rendering and persistence, and paired all 19 agent tool definitions with their validators and handlers. The agent can use a supplied tool backend under its existing approval policy.
- Offline build, formatting, strict Clippy, focused coordinator tests, and 7 Studio tests passed. The full Rust suite reported 344 passed, 1 failed, and 16 ignored. The WPF failure cleared on a focused retry that passed all 4 Windows desktop tests. See [SOLID-REPAIR](docs/tasks/SOLID-REPAIR.md).

## QA workflow and MCP registration follow-up - 2026-12-10

- Separated QA planning and evidence interpretation from orchestration, supplied the model and tool adapters at the workflow entry point, and paired all 43 MCP tool definitions with their handlers.
- RTK-backed offline build, formatting, strict Clippy, and 7 Studio tests passed. The full Rust run reported 346 passed, 2 failed, and 16 ignored. Both integration suites passed all 6 tests on a focused rerun. See [SOLID-FOLLOWUP](docs/tasks/SOLID-FOLLOWUP.md).

## Integration repair and live backend and frontend checks - 2026-12-10

- Fixed the explorer mock's partial HTTP reads and verified keyboard focus and typed input before submitting the Windows fixture search. After rebuilding Debug and Release workers, all 6 focused tests and the full serial suite passed. The full run reported 348 passed, 0 failed, and 16 ignored.
- Live FastAPI and Rust loopback log scans identified and isolated HTTP 503 responses by request ID. React builds and Studio typecheck passed. The live checkout matched the independent total across Chrome UI, Rust HTTP, and SQLite. The separate Chrome correlation and Studio WebView2 replay probes passed. See [INTEGRATION-FAILURE-REPAIR](docs/tasks/INTEGRATION-FAILURE-REPAIR.md).

## ACP model discovery and reasoning - 2026-12-10

- Studio discovers ACP models and per-model reasoning options. Gemini CLI ACP joins the existing Codex and Antigravity routes. Legacy Gemini model IDs with reasoning suffixes resolve to the corresponding choices when an adapter advertises them separately.
- The full Rust suite passed 348 tests with 18 ignored. After the legacy compatibility repair, focused ACP and Studio tests, strict Clippy, live Antigravity discovery, and a WebView2 settings save all passed. Live Codex ACP and Gemini CLI checks require their adapters on PATH. See [ACP-MODELS-REASONING](docs/tasks/ACP-MODELS-REASONING.md).
- Follow-up installed Codex ACP 2.13.0 with approval and added Windows npm discovery independent of the shell shim. The rebuilt Studio passed a live WebView2 check for model and reasoning choices on both Antigravity and Codex. The verified alternate executable is available to the desktop launcher.

## ERP Inventory Add Product check

- Live isolated ERP verification passed with zero model requests. The Add Product button opened the drawer with an editable SKU field, and the disposable database row count was unchanged. Other model-driven ERP checks retry an invalid action reply once. Studio was rebuilt and the launcher's live executable was updated. See [ERP-INVENTORY-BUTTON](docs/tasks/ERP-INVENTORY-BUTTON.md).

## Fresh model-driven project QA

- Removed the ERP Inventory shortcut. QA planning builds a fresh source index, and the generic runner uses the selected provider with live browser observations. Live Codex ACP passed a synthetic React navigation and visible-text check. API provider mocks, freshness regression, strict Clippy, formatting, and the Studio rebuild passed. See [FRESH-AGENT-QA](docs/tasks/FRESH-AGENT-QA.md).

## Project Chat greeting routing

- Standalone greetings skip report and source search. Studio uses the selected provider when permitted and can greet locally offline. Workspace tests, strict Clippy, Studio typecheck and build, and the desktop rebuild passed. See [PROJECT-CHAT-GREETINGS](docs/tasks/PROJECT-CHAT-GREETINGS.md).

## ERP provider preflight and live Inventory creation

- Reproduced the disabled Codex setting and moved the provider prerequisites ahead of runtime startup. Rebuilt Studio and updated the live launcher executable.
- One expressly authorized Codex ACP run created a synthetic inventory product through the ERP UI. The workflow reported 26 passes including cleanup. A separate read-only query confirmed SKU, name, quantity, unit price, and active status. The smoke harness expected different SQL output, so it exited 1. Its corrected checks passed against the saved run. See [ERP-PROVIDER-PREFLIGHT](docs/tasks/ERP-PROVIDER-PREFLIGHT.md).

## Agent rehabilitation and final Windows verification

- Studio uses Rust intent routing for local greetings, tool-free technical chat and project QA. ACP validates v1 framing and session correlation, supports tracked cancellation and can retain a native session for a matching conversation. The native MCP gateway validates registered schemas. The generic browser workflow requires an independently checked expectation for a passing button result.
- The installed Antigravity and Codex ACP probes passed. Actual WebView2 verified live chat, ACP previews and session reuse, Markdown, history after reload, cancellation, MCP replay and screenshot follow-up. The live generic browser check independently verified `Search customers` after the owned Chrome click in 13.60 seconds with four model requests.
- The isolated ERP reproduced the missing `customerName` submission defect and the empty Orders UI with an independently persisted record. The separate MCP path succeeded with stock moving from 10 to 8. The checkout retry verified the correct total and detected the seeded wrong total across Chrome, HTTP and SQLite.
- Earlier full-suite trials recorded transient Chrome cleanup, fixture connection and Tauri cleanup failures. See the [verification report](docs/agent-rehabilitation/VERIFICATION_REPORT.md) for fresh checks, reproductions and unverified scope.
- The final Windows suite passed 352 tests with 0 failures and 24 ignored. Formatting, strict Clippy for both Rust packages, root and Studio builds, seven Studio Rust tests, TypeScript checking and the Vite build passed. The separate live checks and evidence paths are in the [task record](docs/tasks/AGENT-REHABILITATION.md#final-verification).

## Recent Git comparisons in QA Chat

- Rebuilt Studio and updated the desktop launcher. In WebView2, the reported prompt returned the two recent synthetic Git changes with Codex ACP cloud access off and zero model tokens. Focused Rust tests, formatting, strict Clippy, Studio typecheck, and the Vite and desktop builds passed. See the [task record](docs/tasks/AGENT-REHABILITATION.md#recent-git-questions-with-cloud-access-off).

- QA Chat now returns short local Git summaries and collapses patches in saved replies. The frontend uses React Markdown and the two QA Chat system prompts live under `prompts/qa-chat/`. WebView2 verified distinct synthetic code and documentation changes with cloud access off, zero model tokens and no raw patch. The rebuilt desktop launcher was restarted. See [QA-CHAT-READABILITY](docs/tasks/QA-CHAT-READABILITY.md).

- The follow-up build leads with the difference between commits and places pinned revisions and source previews under **Git evidence**. WebView2 verified the exact prompt and a follow-up after the synthetic branch advanced. Studio reopened with cloud access off. The [system prompt index](prompts/README.md) lists the separate Markdown files for QA Chat and the core agent.

## OpenCode provider

- Studio defaults to OpenCode with Kimi K3 and fetches compatible chat models from the OpenCode catalog in Settings. The live WebView2 picker, focused Rust checks and desktop build passed. The launcher reopened with cloud prompts off. Authenticated chat awaits a local key. See the [task record](docs/tasks/OPENCODE-PROVIDER.md).

- Settings now offers masked API key fields that update the corresponding local `.env` entry. The disposable-file write regression and WebView2 field check passed. The rebuilt Studio reopened and reported a configured OpenCode key with cloud prompts off.

- Added the OpenCode Go connection and manual model field to the rebuilt Studio. WebView2 verified saving `beam-contributor` with cloud prompts off. The desktop reopened with Go selected for this launch. Live inference was outside the check.

- QA Chat routed a synthetic Git comparison through the configured SubQ Savant 1.4 Free model in WebView2. The approved project-excerpt permission scopes to OpenCode Go Git Chat. A separate cloud-off test verified the local fallback. Studio reopened with the verified Go configuration.

- Repaired OpenCode Go's Git tool follow-up and routed natural-language button questions to local source analysis. Live WebView2 verified model synthesis after a synthetic patch read and a local answer for the reported order-button wording. Studio reopened on the verified build.

## Order control and agent diagnosis

- The isolated ERP dashboard **New Order** control passed its source-declared navigation check. The run reached `/orders` in 7.301 seconds before report writing and sent zero model requests. Evidence includes before and after screenshots, an action trace and WebView bridge timings.
- The separate form submission reproduced the missing customer field error. LocalDB confirmed zero orders and unchanged stock after rejection. The approved comparison with complete fields persisted one order. Its identifier appeared in the authenticated `get_orders` response while the Orders page showed no records.
- The embedded Studio app displayed the ERP control verdict and screenshot evidence. A natural-language timing question read the prior run without restarting it. Native Studio cancellation and offline Git comparison checks passed separately.
- See the [agent diagnosis audit](docs/agent-diagnosis/AUDIT.md) and [verification report](docs/agent-diagnosis/VERIFICATION_REPORT.md) for implemented changes, checks and remaining acceptance gaps.

## Continuous QA Chat

- Project-scoped conversations and QA-workflow links are stored in the existing SQLite catalog. Local follow-up routing retrieves prior QA evidence before using a model. Studio provides history selection, a confirmed clear action, and retest request restoration.
- Focused Rust tests passed for conversation isolation, summary references, local diagnostic routing, and reopening interrupted chat after the workflow saved evidence. Studio type checking and the production frontend build passed. WebView2 restored a local chat response after reload. See the [continuous conversation task record](docs/tasks/CONTINUOUS-CONVERSATION.md) for policy changes and verification limits.
- QA Chat saves the selected session for each project. The rebuilt desktop passed a WebView2 smoke covering New chat, switching and restoring sessions, Clear history, and Delete chat.

## Contextual QA Chat

- In WebView2, the isolated ERP run resolved the typoed control request, continued on “ok then check that,” and answered five evidence and retry follow-ups with zero model requests. The separate strategy run reproduced the missing customer name from the ordinary form, verified order persistence and stock through the target assistant, and restored the assistant request on “try againg” without another submission.
- The new conversation sidebar and Radix confirmation passed native lifecycle testing. Clear Project Cache now lives in Settings and clears rebuildable project indexes. See the [verification record](docs/tasks/CONTEXTUAL-QA-CHAT.md) for the measured workload and remaining gaps.
- Fixed the Chrome readiness deadline, Windows port and profile cleanup, and synthetic HTTP request handling. The final serial Rust library run passed with 285 passed, 0 failed, and 33 ignored. The embedded Studio desktop build passed.

## 2026-12-14 release readiness audit

- **Hold production submission.** The [audit and release plan](docs/RELEASE_READINESS.md) records seven misleading generic runtime passes, a dispatcher panic and a clean Git archive build failure from four missing inputs. This was an audit only.
- The working-tree Studio type check, frontend and optimized desktop builds and seven Studio Rust tests passed. The full serial Rust suite recorded 358 passed, 7 failed and 33 ignored. A desktop rerun of six affected suites recorded 14 passed and 2 failed. The existing installer predates the build. [Local verification record](docs/tasks/RELEASE-AUDIT-20261214.md).

## 2026-12-14 agent and report retrieval diagnosis

- The [agent and retrieval audit](docs/AGENT_RAG_DIAGNOSIS.md) reproduced missing report evidence on conversation, project and draft requests, a knowledge tool returning an empty rule list for a searchable report, weak vector matches, delayed HTTP cancellation and a hidden provider error. The latest saved chat workspace had two generated drafts and no report vectors.
- Focused offline tests passed 45 with 4 ignored. The model handoff checks used a loopback test provider and vector ranking used controlled cached vectors. No live provider verification or implementation was performed. [Local record](docs/tasks/AGENT-RAG-20261214.md).

## 2026-12-14 agent repair documentation

- Added a [coding-agent prompt](docs/AGENT_RAG_FIX_PROMPT.md) and [repair guide](docs/AGENT_RAG_REPAIR_GUIDE.md) with four proposed sprints and 28 acceptance checks. Verified local document links, the JSON example, case IDs and referenced desktop test names. This was documentation only. [Local record](docs/tasks/AGENT-RAG-GUIDE-20261214.md).

## Agent and report retrieval repair · Sprint R1

- QA Chat routes requirements and report-based drafts through the Rust workspace conversation. Synthetic Alpha and Beta fixtures verified current-version citations, follow-up drafting, scoped reload, and denial of workflow claims for report turns.
- The real provider client sent two loopback requests carrying only current Alpha evidence for the answer and draft. Access-disabled turns sent zero further requests. Studio typecheck, frontend build, seven Studio Rust tests, and six MCP stdio tests passed. [Task record](docs/tasks/AGENT-RAG-R1.md).
- The embedded desktop build and WebView2 report smoke passed. WebView2 showed the report citation, restored the reply on reload, and retained the synthetic commit review flow. The focused Rust suite passed 45 tests with 4 ignored, and strict Clippy, formatting, and the Git whitespace check passed.
- A01–A08 passed. The broader Rust run recorded 365 passes, 33 ignored, and two Chrome teardown failures. Design review passed all three tests on the desktop rerun. The browser replay form matrix again failed to confirm Chrome teardown.

## Agent and report retrieval repair · Sprint R2

- Audited and verified Sprint R2 across MCP dispatch (`src/mcp_tools.rs`, `src/mcp_tools/handlers.rs`), agent orchestration/truncation (`src/agent/mod.rs`, `src/agent/coordinator.rs`, `src/agent/tools.rs`), and provider/ACP/Git adapters (`src/agent/provider.rs`, `src/agent/acp.rs`, `src/workspace/git_conversation.rs`).
- Verified `r1_report_chat` (**1/1**), `r2_dispatch` (**4/4**), `r2_provider` (**11/11**), focused R1/R2 `--lib` (**51 passed, 4 ignored**), `mcp_stdio` (**6/6**), root/Studio `cargo fmt`, strict `cargo clippy --all-targets -- -D warnings`, `git diff --check`, Studio `typecheck` and Vite build (2,584 modules), `studio/src-tauri` tests (**8 passed, 1 ignored**), embedded desktop build, and both `studio_webview2_report_knowledge_and_responsive_chat` (**1/1**) and `studio_webview2_project_gateway_and_cancellation` (**1/1**).
- Full unsandboxed serial Rust suite passed `--lib` (**291 passed, 0 failed, 34 ignored**) and 17/18 integration binaries; `explorer_and_proposals` failed 1/2 at the pre-existing Chrome `cleanup_confirmed` check and passed **2/2** on focused rerun. `r2_loopback_studio` remains blocked in this checkout because root `.env` is present. See [R2 task record](docs/tasks/AGENT-RAG-R2.md). Stop before Sprint R3.

## Agent and report retrieval repair · Sprint R3

- Implemented additive report-store migration (`version`, `is_active`, `publish_state`, `ambiguous_version`, `failed_chunks`, `last_error`, `query_vector.dimensions`), `get_coverage` readiness/mode reporting, staged atomic publish (`store_report_with_embedder`), word-boundary singular/plural normalization, mixed lexical+vector search, cosine abstention (`MIN_COSINE_SCORE = 0.25`), conflicting-policy notices, and sentence-window excerpts beyond char 450 in `src/workspace/report_knowledge.rs` and `src/workspace/report_chat.rs`.
- Wired `ipc_report_knowledge_coverage` in `studio/src-tauri/src/workspace_ipc.rs` and `main.rs`, and rendered live coverage/readiness/fallback state in `studio/src/views/ReportKnowledgePanel.tsx`.
- Verified `r3_indexing_ranking` (**8/8** covering `C01`–`C08`), `r1_report_chat` (**1/1**), `r2_dispatch` (**4/4**), `r2_provider` (**11/11**), `mcp_stdio` (**6/6**), focused `--lib` (**51 passed, 4 ignored**), root/Studio `cargo fmt`, strict `cargo clippy --all-targets -- -D warnings`, `git diff --check`, Studio `typecheck` and Vite build (2,584 modules), `studio/src-tauri` tests (**8/8, 1 ignored**), embedded desktop build, and `studio_webview2_report_knowledge_and_responsive_chat` (**1/1** in 4.28 s). See [R3 task record](docs/tasks/AGENT-RAG-R3.md). Stop before Sprint R4.

## Agent and report retrieval repair · Sprint R4

- Enforced single monotonic deadlines and 50 ms cancellable `TcpStream` read slices in `src/ai/transport.rs` (`post_json_with_progress`, `HttpTransportError::Cancelled`) wired through `MultiProviderClient::complete_with_progress` (`src/agent/provider.rs`) and `RunProgress` (`elapsed_ms`, `cancelled`, `bind_turn_scope`, immediate `stop()` publish).
- Added `(workspaceId, conversationId, sequence)` stale-event guards, workspace-switch busy release, and explicit unsaved-answer error messaging in `studio/src-tauri/src/qa_progress.rs` and `studio/src/views/ProjectChat.tsx`.
- Verified `ai::tests::d02_trickle_http_cannot_reset_monotonic_deadline` (**1/1**, 0.28 s), `r4_cancel_deadline` (**5/5** covering `D01`–`D05`), `r1_report_chat` (**1/1**), `r2_dispatch` (**4/4**), `r2_provider` (**11/11**), `r3_indexing_ranking` (**8/8**), `mcp_stdio` (**6/6**), focused `--lib` (**52 passed, 4 ignored**), root/Studio `cargo fmt`, strict `cargo clippy --all-targets -- -D warnings`, `git diff --check`, Studio `typecheck` and Vite build (2,584 modules), `studio/src-tauri` tests (**8/8, 1 ignored**), embedded desktop build, and both `studio_webview2_report_knowledge_and_responsive_chat` (**1/1**, 4.37 s) and `studio_webview2_project_gateway_and_cancellation` (**1/1**, 6.48 s). See [R4 task record](docs/tasks/AGENT-RAG-R4.md). All planned sprints R1–R4 are complete.

## QA team readiness · Sprint Q1 (Verdict accuracy + F01–F07 corrections)

- Fixed all seven initial false-pass defects (`V1`–`V7`) and all seven Codex follow-up review findings (`F01`–`F07`) across `src/universal_qa.rs`, `src/dynamic_runner.rs`, `src/workspace/profile.rs`, `src/qa_workflow.rs`, `src/qa_workflow/evidence.rs`, and `src/qa_workflow/report.rs`: pre-execution `validate_assertion_plan` (missing `base_url`, duplicate IDs, >32 checks, expectationless `SqlCheck`), word-boundary `is_explicit_availability_goal` and `goal_mentions_logs`, `is_health_only_probe` / `goal_requires_business_assertion`, typed `SqlObserved` + `expected_absent`, post-execution assertion reconciliation, failed-cleanup blocking in `aggregate_runtime_status`, and end-to-end `RuntimeCheck.assertion` metadata.
- Verified `q1_verdict_accuracy` (**6/6** covering `V1`–`V7`, `P1`–`P4`, `F01`–`F05`, `F07`), `f06_failed_cleanup_blocks_pass_and_preserves_failure` (**1/1**), `mcp_stdio` (**6/6**), `r1_report_chat` (**1/1**), `r2_dispatch` (**4/4**), `r2_provider` (**11/11**), `r3_indexing_ranking` (**8/8**), `r4_cancel_deadline` (**5/5**), root/Studio `cargo fmt`, strict `cargo clippy --all-targets -- -D warnings`, `git diff --check`, Studio `typecheck` and Vite build (2,584 modules), `studio/src-tauri` tests (**8/8, 1 ignored**), embedded desktop build, and both `studio_webview2_report_knowledge_and_responsive_chat` (**1/1**, 3.93 s) and `studio_webview2_project_gateway_and_cancellation` (**1/1**, 6.24 s). See [Q1 task record](docs/tasks/QA-Q1.md). Stop before Sprint Q2.

## QA team readiness · Sprint Q2 (Read-only drafting, routing & policy conflicts)

- Fixed `src/agent/project_chat.rs` (`create`/`write`/`draft`/`generate`/`design`/`prepare` with `test case(s)`/`test plan(s)`/`checklist` -> `ReportDraft`, `SourceAnalysis` prioritized ahead of `report_question` when source/code/function intent is present, and `warranty`/`send ... back` paraphrases) and `src/workspace/report_chat.rs` (`deadline_numbers` conflict detection, follow-up conflict revalidation, and `offline_draft_template`).
- Verified `studio_chat_routes_before_project_or_runtime_work` (**1/1**), `q2_routing_drafting` (**4/4** covering `A1`–`A6`), `q1_verdict_accuracy` (**6/6**), `mcp_stdio` (**6/6**), `r1`–`r4`, `cargo fmt`, strict `cargo clippy --all-targets -- -D warnings`, and `git diff --check`. See [Q2 task record](docs/tasks/QA-Q2.md).

## QA team handoff audit - 2026-12-14

- Hold distribution. Current runtime probes reproduced seven misleading passes. Two authoring requests selected execution. The existing optimized executable matches the pre-repair audit hash and the installer predates it.
- The full Rust run recorded 399 passes including a nested fixture, 3 failures and 34 ignored. Explorer cleanup failed again on desktop retry. Focused agent and MCP tests, frontend checks, Studio Rust tests with one ignored, and the debug WebView2 report smoke passed. See the [handoff plan](docs/QA_TEAM_HANDOFF_AUDIT.md) and [evidence](docs/tasks/QA-TEAM-HANDOFF.md).

## Q1 follow-up review

- **Q1 reopened.** All four existing verdict tests passed. Five additional synthetic dispatcher cases returned misleading passes. P2 and P4 lack end-to-end evidence and P3 failed a missing-assertion control. This supersedes the earlier Q1 sign-off. [Review and reproduction](docs/tasks/QA-Q1.md#root-causes-and-reproduced-baseline-failures)

## QA team readiness · Sprint Q3 (Browser reliability, cleanup & desktop recovery)

- Fixed `OwnedBrowser::cleanup_internal` in `src/browser/mod.rs` (child exit race + non-blocking accepted `TcpStream` inheritance across inline HTTP fixtures in `src/browser/mod.rs`, `src/browser/dom.rs`, `src/browser/style.rs`, `src/browser/visual/tests.rs`, and `tests/r1_report_chat.rs`), replaced `.lock().expect(...)` with `unwrap_or_else(|e| e.into_inner())` across the 7 browser integration suites, added `tests/q3_reliability_recovery.rs` (`B2`, `B4`), and extended `studio_webview2_report_knowledge_and_responsive_chat` (`B6`).
- Verified `cargo fmt`, strict `clippy --all-targets -- -D warnings`, `studio/src-tauri` (**8/8**, 1 ignored), `git diff --check`, `studio_webview2_report_knowledge_and_responsive_chat` (**1/1**), `studio_webview2_project_gateway_and_cancellation` (**1/1** on rerun after 1 timeout), and 3 serial full-suite runs (Pass 1 `task-704`: **415/415** exit 0; Pass 2 `task-708`: **414/415** with 1 WPF ComboBox UIA focus flake; Pass 3 `task-718`: **415/415** exit 0; 34 ignored). See [Q3 task record](docs/tasks/QA-Q3.md).

## QA team readiness · Sprint Q4 (Tester workflow, assertion editors, readiness & offline evidence)

- Extended `src/workspace/profile.rs` (`MAX_ASSERTION_CHECKS = 32`, `AssertionPlanPreview`, SQL expectation & auth env-var validation), `src/universal_qa.rs` (`observed_excerpt` and expected-vs-actual body mismatch details), `src/qa_workflow/evidence_bundle.rs` (traceable `ReviewedTestCase` review/approval without auto-pass, redacted `OfflineEvidenceBundle` export/load, and `retest_against_defect`), `src/qa_workflow/readiness.rs` (`EnvironmentReadiness` diagnostics), `studio/src-tauri/src/workspace_ipc.rs`, `studio/src-tauri/src/main.rs`, and `studio/src/views/ProjectReviewView.tsx` (readiness card, API & SQLite assertion editors, plan preview, and redacted offline bundle export).
- Verified Studio `typecheck` + Vite build (2,584 modules), `studio/src-tauri` (**8/8**, 1 ignored) & `tauri/custom-protocol` build, `studio_webview2_report_knowledge_and_responsive_chat` (**1/1**), `studio_webview2_project_gateway_and_cancellation` (**1/1** on rerun), `q1_verdict_accuracy` (**6/6**), `q2_routing_drafting` (**4/4**), `q3_reliability_recovery` (**2/2**), `q4_tester_workflow` (**5/5** covering `U1`–`U5`), strict `clippy --all-targets -- -D warnings`, and `git diff --check`. See [Q4 task record](docs/tasks/QA-Q4.md). Stop before Sprint Q5.

## QA team readiness · Sprint Q5 (Windows release candidate & packaging)

- Aligned version `0.2.0` across `Cargo.toml`, `studio/src-tauri/Cargo.toml`, `studio/src-tauri/tauri.conf.json`, `studio/package.json`, and `SettingsView` About (`buildInfo` from `StudioSnapshot`); updated `tauri.conf.json` to `downloadBootstrapper` + bundled `../../skills`; fixed `.gitignore` `/scripts/` rule; added clean-machine fallbacks in `src/ai/config.rs` (`active_dotenv_path`) and `src/agent/skills.rs` (`builtin_skills_dir`).
- Built `studio/src-tauri/target/release/qa-forge-studio.exe` (`0.2.0`, SHA-256 `D2E9444BDD4FB7D35B569004304CF07011AA0195F7DC7E73E1B5A138A863994B`, `NotSigned`) and NSIS installer `QA Forge Studio_0.2.0_x64-setup.exe` (13.15 MiB, SHA-256 `832CCCEABFDC7CA8AEB48D5D1D97D25BE7EEEEE129BBEC3D94529B81544F816E`, `NotSigned`); verified `q1`–`q5` (**19/19**), `studio/src-tauri` (**8/8**, 1 ignored), `cargo fmt`, strict `clippy`, and `git diff --check`. Clean-machine standard-account install/upgrade/uninstall (`R3`–`R5`) and signing remain pending separate environment and authority. See [Q5 task record](docs/tasks/QA-Q5.md).

## QA team readiness · Sprint Q6 (Release blockers `H01`–`H11`)

- Replaced `is_health_only_probe` and the `goal_requires_business_assertion` word list in `src/universal_qa.rs` with structural clause splitting (`goal_clauses`, `is_explicit_availability_clause`) and substantive-token obligation binding (`probe_matches_clause`, `sql_matches_clause`, `goal_binds_probe`), eliminating `H01`–`H04` and unseen-domain false passes without expanding any business-word list.
- Added [tests/q6_release_gates.rs](tests/q6_release_gates.rs) (`H01`–`H09`), verified cumulative `q1`–`q6` (**24/24**), `r1`–`r4`, `mcp_stdio` (**6/6**), `studio/src-tauri` (**8/8**, 1 ignored), `cargo fmt`, strict `clippy`, and `git diff --check` (all exit 0), and rebuilt `qa-forge-studio.exe` (`0.2.0`, SHA-256 `EF71D402DA666A232121744853A27AA8FC9E19751C948F1DC68EDC506DEC11A1`) and `QA Forge Studio_0.2.0_x64-setup.exe` (13.16 MiB, SHA-256 `CE6C32FD5B67CB3F175EAF6E7E743A4EEE9D96D089AA0FD84951BA2453AF33B6`, `NotSigned`). `H10` (committed-revision build + signing) and `H11` (disposable clean-machine standard-account install/upgrade/rollback/uninstall pilot) remain blocked on commit/signing authority and a separate clean Windows environment. See [Q6 task record](docs/tasks/QA-Q6.md). Stop before Sprint Q7.

## QA team readiness · Sprint Q7 (Evidence-based intelligent code review `S01`–`S12`)

- Added [src/code_review.rs](src/code_review.rs) with `CodeReviewReport`, `ReviewFinding`, `compute_snapshot_digest`, behavioral defect analyzers (`false_pass_verdict`, `swallowed_error`, `retry_side_effect`, `lost_cancellation`, `missing_cleanup`), SOLID design-risk analyzers (`solid_srp`, `solid_ocp`, `solid_lsp`, `solid_isp`, `solid_dip`), `deduplicate_and_rank`, `prepare_llm_excerpts`, `validate_model_findings`, and `trace_symbol_impact`; wired into `qe::boundaries::RepoQualitySummary` (`review`), `project_review_source` / `qe_code_quality` + new read-only `project_review_trace` MCP tool, `ipc_code_quality_overview`, and [CodeQualityView.tsx](studio/src/views/CodeQualityView.tsx) (leading with behavioral defects & SOLID risks, complexity collapsed under optional diagnostics).
- Verified `q7_code_review` (**9/9** covering `S01`–`S12`), `q1`–`q6`, `mcp_stdio` (**6/6**), `studio/src-tauri` (**8/8**, 1 ignored), Studio `typecheck` & Vite `build` (2,584 modules), `cargo fmt --check`, strict `clippy --all-targets -- -D warnings`, and `git diff --check` (all exit 0). See [Q7 task record](docs/tasks/QA-Q7.md).

## QA team readiness · Sprint Q8 (Genuine code intelligence & QA verdict accuracy)

- Reproduced all 6 audit failures from [QA-Q6-Q7-RECHECK.md](docs/tasks/QA-Q6-Q7-RECHECK.md) in [tests/q8_code_intelligence.rs](tests/q8_code_intelligence.rs), then fixed: `probe_has_independent_oracle` in `src/universal_qa.rs` (blocking status-only 200 probes on business goals), `tree_sitter` AST branch/expression analysis (`ast_has_false_pass_branch`, `ast_expr_returns_pass`, `ast_has_swallowed_error`) and AST import/alias/call resolution (`collect_ast_imports`, `collect_ast_calls_in_range`, `call_resolves_to_target`) in `src/code_review.rs`, and replaced `high_complexity.slice(0, 3)` primary focus in `studio/src/views/ProjectChat.tsx` with `review.findings` / `review.design_risks`.
- Verified `q8_code_intelligence` (**5/5**, including real MCP stdio `qe_code_quality` roundtrip), `q1`–`q7`, `r1`–`r4`, `mcp_stdio` (**6/6**), `studio/src-tauri` (**8/8**, 1 ignored), Studio `typecheck` & Vite `build` (2,584 modules), both WebView2 smokes (`5.58s`, `6.62s`), strict `clippy`, `cargo fmt --check`, `git diff --check`, and rebuilt `qa-forge-studio.exe` (`0.2.0`, SHA-256 `A9AE27EA556B166D448375EABAFC56799895EF5369D56B73B40AF878F281CE5D`) and `QA Forge Studio_0.2.0_x64-setup.exe` (13.40 MiB, SHA-256 `765C05B8DD1039BA10E984CDD4D95D0FE2D03367BC8C422F3B5B3EAC17867AB3`, `NotSigned`). See [Q8 task record](docs/tasks/QA-Q8.md). Stop before Sprint Q9.

## QA team readiness · Sprint Q9 (Connected LLM Reviewer, Independent Critic & Evidence Validation)

- Connected `MultiProviderClient::complete_with_progress` (`data_class = "qa_source"`) to `src/code_review.rs::run_llm_review_and_critic_pipeline` (redacted `EV-*` excerpts -> LLM Reviewer -> `validate_model_findings` -> Independent Critic -> `unverified_hypotheses`), preserving all deterministic static findings on offline/HTTP-500/malformed-JSON/cancelled paths; wired optional `use_llm` into `qe::boundaries::inspect_source_tree_with_llm`, `studio/src-tauri/src/platform_data.rs`, and `AI Deep Review` in [CodeQualityView.tsx](studio/src/views/CodeQualityView.tsx).
- Verified `q9_llm_review_critic` (**2/2** against loopback mock provider), `q1`–`q8`, `r1`–`r4`, `mcp_stdio` (**6/6**), `studio/src-tauri` (**8/8**, 1 ignored), Studio `typecheck` & Vite `build` (2,584 modules), `cargo fmt --check`, strict `clippy`, and `git diff --check` (all exit 0). See [Q9 task record](docs/tasks/QA-Q9.md).

## QA team readiness · Sprint Q10 (Universal QA Agent Intelligence `U01`–`U12`)

- Added [tests/q10_acceptance_matrix.rs](tests/q10_acceptance_matrix.rs) completing `U01`–`U11` on isolated synthetic non-commerce onboarding and conversation fixtures (form-open only without submission, HTTP-200 application rejection preservation, fixed-twin single record + quota update `10 -> 8`, 422 negative control with unchanged SQLite state, decoy/hostile-instruction filtering, typo/follow-up memory without auto-execution, and redacted bundle export/retest linkage).
- Verified `q10_acceptance_matrix` (**3/3**), `q10_universal` (**1/1**), `q1`–`q9`, `r1`–`r4`, `mcp_stdio` (**6/6**), `studio/src-tauri` (**8/8**, 1 ignored), `test-runtime-verdict.mjs`, Studio `typecheck` & Vite `build` (2,585 modules), `cargo fmt --check`, strict `clippy`, and `git diff --check` (all exit 0). Live external provider and clean-machine installed desktop trials remain separate. See [Q10 task record](docs/tasks/QA-Q10.md).

## Q5 independent release check

- Hold distribution. Both unsigned 0.2.0 artifacts matched their recorded hashes and all 19 focused tests passed. Four additional loopback cases still returned false passes. Clean checkout, installed lifecycle and pilot evidence remain open. [Q5 review](docs/tasks/QA-Q5.md)

## Q6 and Q7 independent recheck — 2026-12-14

- Hold distribution. This supersedes the earlier acceptance claims for H05/H07, S06/S07 and S10–S12. All 20 focused tests passed, but six additional synthetic cases exposed three false business passes, a false critical warning, a missed defect and incorrect graph links. Provider and desktop review integration remain unverified. The unsigned 0.2.0 installer matches Q6 and predates Q7. [Reproduction and remaining gates](docs/tasks/QA-Q6-Q7-RECHECK.md)

## Q10 universal scenario agent — initial implementation

- Added permission-gated local BA and story excerpts, narrower source case selection, follow-on drafts, revised specialist and scenario instructions, and visible rejection and cleanup evidence in Chat. Captured two local planning and drafting requests for a synthetic reservation. Replayed both saved order reports through the new formatter. Across selected serial suites 371 Rust tests passed with 34 ignored. Tauri returned eight passed and one ignored. Studio typecheck, build, formatting and strict Clippy passed.
- Release remains on hold. Live transaction correlation, real model evaluation, desktop acceptance and measured savings remain open. [Q10 evidence](docs/tasks/QA-Q10.md) and [implementation prompt](docs/antigravity/Q10-UNIVERSAL-AGENT.md).

## Q10 independent acceptance recheck

- The focused Q8–Q10 tests passed. Independent synthetic controls reproduced three false business passes and two unsupported retest passes. Same-file case noise and misleading UI evidence selection also reproduced. Full Q10 acceptance remains open. [Reproduction](docs/tasks/QA-Q10-RECHECK.md) and [repair brief](docs/antigravity/Q10-REPAIR.md).

## Resource-efficient, provider-independent Hybrid RAG — 2026-12-15

- Implemented business-aware, token-aware chunking (`src/workspace/report_knowledge/chunker.rs`: 500-token target, 75-token overlap, 1,800-token ceiling < 2,048), additive SQLite schema migration (`chunk_hash`, `parent_section`, `requirement_ids`, `source_ref`, `dimensions`, `status`, `rag_metrics`), hybrid BM25 + 768d cosine + RRF (`k=60`) retrieval (`retrieval.rs`), resilient `gemini-embedding-001` client with HTTP 429/`Retry-After`/jitter and pause/resume/cancel (`embedding.rs`, `src/ai/transport.rs`), progressive BA section coverage & human-confirmed defect/Jira similarity (`progressive.rs`), and enhanced Studio Settings & Report Knowledge UI (`SettingsView.tsx`, `ReportKnowledgePanel.tsx`, `workspace_ipc.rs`).
- Verified `workspace::report_knowledge::` (**7/7**, 1 ignored), `hybrid_rag_benchmark` (**3/3**, 60-page BA + 100 user stories + HTTP 429/401 loopback + workspace isolation), `r1_report_chat` (**1/1**), `r3_indexing_ranking` (**8/8**), `cargo fmt --check`, strict `cargo clippy --all-targets -- -D warnings`, Studio `typecheck` & Vite `build` (2,585 modules), Studio Rust tests (**8/8**, 1 ignored), Tauri desktop build, and `studio_webview2_report_knowledge_and_responsive_chat` (**1/1** in 4.69 s) (all exit 0). Full sandboxed `--lib` passed **286** with 12 sandbox-blocked Chrome/MSYS2-git failures and 34 ignored (zero RAG/agent/workspace failures). Live Gemini API calls (`#[ignore]`) were not run. See [HYBRID-RAG-20261215](docs/tasks/HYBRID-RAG-20261215.md).


## Studio UI/UX redesign · Sprint STUDIO-UX-01 — 2026-12-15

- Implemented the beginner-friendly Studio UI/UX redesign without altering Rust, Tauri IPC, persistence, authorization, or backend verdict logic: shared accessible [StatusBadge.tsx](studio/src/components/ui/StatusBadge.tsx) + [status.ts](studio/src/lib/status.ts), fixed `248px`/`56px` collapsible sidebar & `<1024px` drawer in [StudioShell.tsx](studio/src/StudioShell.tsx) and [index.css](studio/src/index.css) with legacy aliases in [CommandPalette.tsx](studio/src/components/shell/CommandPalette.tsx), centered `960px` Chat with live progress reconciliation & separated Evidence/Technical details in [ProjectChat.tsx](studio/src/views/ProjectChat.tsx) and [chatPresentation.ts](studio/src/lib/chatPresentation.ts), categorized [SettingsView.tsx](studio/src/views/SettingsView.tsx) preserving all report-search/RAG controls, list-first [DefectsView.tsx](studio/src/views/DefectsView.tsx) (`Bugs`), demo-isolated [HarnessSchedulesView.tsx](studio/src/views/HarnessSchedulesView.tsx) (`Rules & Automation`), and updated [USER_GUIDE.md](doc/USER_GUIDE.md).
- Verified `git diff --check`, `npm --prefix studio run typecheck`, `npm --prefix studio run build` (2,588 modules), `test-runtime-verdict.mjs`, `test-chat-presentation.mjs`, and `studio_webview2_report_knowledge_and_responsive_chat` (**1/1** in 4.82 s) (all exit 0). Multi-viewport manual desktop visual checks (`A01`–`A04`, `A09`–`A11`), participant walkthrough (`A12`), and independent code review remain open. See [STUDIO-UX-01](docs/tasks/STUDIO-UX-01.md).
- Follow-up verification: updated [studio_smoke.rs](src/studio_smoke.rs) for new navigation labels, dark canvas `rgb(17, 18, 20)`, `< 1024px` drawer, and Settings categories; rebuilt `studio/src-tauri/target/debug/qa-forge-studio.exe` (`tauri/custom-protocol`). Verified `cargo fmt --all -- --check` (exit 0), strict `cargo clippy --all-targets --locked -- -D warnings` (exit 0), `studio/src-tauri` (**8/8**, 1 ignored), `studio_webview2_chat_session_lifecycle` (**1/1** in 2.89 s), and `studio_webview2_library_lookup_runs_offline` (**1/1** in 0.98 s). `studio_webview2_platform_ipc_uses_frontend_contracts` passed `exercise_studio_appearance` (10 views at 1280×800 and 400×720 in light/dark themes, zero horizontal overflow) before timing out after `Page.reload` waiting for `'What should I verify?'` (same timeout in `studio_webview2_project_gateway_and_cancellation`); `studio_webview2_invoice_chat_reports_print_fault_and_repaired_rerun` was blocked by sandboxed Chrome (`-36863`).

## QA-FORGE-PRODUCTION-READINESS-01 · P0 Audit & Sprint A (PDF & Document Intelligence) — 2026-12-15

- Completed P0 source & workflow audit mapping all cited P0/P1 limits (`ReportKnowledgePanel.tsx:146`, `planning.rs:533,542`, `requirements.rs:41,51`, `commit_review.rs:421,439-445`, `progressive.rs:99-100`, and `erp_qa` / `spil-reo` routing) from starting revision `bc928ab98dc0a253384a2bfa5c7ced654f772f5e`.
- Implemented Sprint A PDF ingestion: `scripts/extract-report-pdf.py` (PyMuPDF text/table/heading extraction, 10% margin header/footer deduplication, cross-page continuation, `[Page N]` markers, scanned/unreadable page detection), `src/workspace/report_knowledge/pdf.rs` (`extract_pdf_bytes`, `ImportQualityReport`), `chunker.rs` page-range `source_ref` preservation, `report_knowledge.rs` (`source_sha256` migration, `import_report_bytes`, `import_report_base64`, duplicate & conflict counts), `ipc_import_knowledge_report_bytes`, and `ReportKnowledgePanel.tsx` `.pdf` upload + quality report display.
- Verified `workspace::report_knowledge::` (**9/9 passed, 1 ignored**), `cargo clippy --all-targets --locked -- -D warnings` (exit 0), `cargo check --manifest-path studio/src-tauri/Cargo.toml --locked --features tauri/custom-protocol` (exit 0), `npm --prefix studio run typecheck` (exit 0), and `npm --prefix studio run build` (2,588 modules, exit 0). See [QA-FORGE-PRODUCTION-READINESS-01](docs/tasks/QA-FORGE-PRODUCTION-READINESS-01.md). Stop before Sprint B.

## QA-FORGE-PRODUCTION-READINESS-01 · Sprint B (Requirements & Knowledge) & Sprint C (QA Brain) — 2026-12-15

- Implemented Sprint B: `src/workspace/report_knowledge/requirements_catalog.rs` (`RequirementRecord` with stable `REQ-AUTO-*` fallback, `RequirementConflict` detection, `VersionDiffEntry` comparison, and `detect_retrieval_mode` for exact ID, full catalog enumeration, version diff, conflict, and progressive analysis), structural AC detection in `progressive.rs`, structured query routing in `report_chat.rs`, removal of `.take(2)` and `320`-char truncation in `src/qa_workflow/requirements.rs`, and `ipc_requirements_catalog` + UI quick actions in `ReportKnowledgePanel.tsx`.
- Implemented Sprint C: `src/qa_workflow/brain.rs` (12 software testing techniques including BVA threshold derivation, negative, state transition, role-based, calculation, and transaction integrity + `MissingBusinessDecision` detection without inventing policy), removed `"1 to 5"` / `.take(5)` cap and hardcoded `erp_qa::configured` routing in `src/qa_workflow/planning.rs`.
- Verified `cargo fmt --all -- --check` (exit 0), `cargo clippy --all-targets --locked -- -D warnings` (exit 0), `cargo check --manifest-path studio/src-tauri/Cargo.toml --locked --features tauri/custom-protocol` (exit 0), `workspace::report_knowledge::` (**11/11 passed, 1 ignored**), `qa_workflow::` (**21/21 passed**), `npm --prefix studio run typecheck` (exit 0), and `npm --prefix studio run build` (2,588 modules, exit 0). See [QA-FORGE-PRODUCTION-READINESS-01](docs/tasks/QA-FORGE-PRODUCTION-READINESS-01.md). Stop before Sprint D.

## QA-FORGE-PRODUCTION-READINESS-01 · Sprint D (Production-Grade Git Diff Analysis) — 2026-12-15

- Upgraded `src/workspace/commit_review.rs`: removed the `.take(8)` changed-path cap and generic templates, added layer-aware impact classification (`api_contract`, `database_migration`, `ui_screen_or_form`, `security_role`, `business_logic`), caller/system surface tracing (`impact.l2_dependencies`, `impact.l3_system`), requirement-grounded test generation via `requirements_catalog` + `qa_workflow::brain`, `ImpactRow` risk/recommendation table, and explicit `incomplete_analysis` / `incomplete_reasons` reporting.
- Verified `cargo fmt --all`, `cargo clippy --all-targets --locked -- -D warnings` (exit 0), and `workspace::commit_review::` (**2/2 passed**). See [QA-FORGE-PRODUCTION-READINESS-01](docs/tasks/QA-FORGE-PRODUCTION-READINESS-01.md). Stop before Sprint E.

## QA-FORGE-PRODUCTION-READINESS-01 · Sprint E (Test Case Management) & Sprint F (Capabilities & Verdicts) — 2026-12-15

- Implemented Sprint E: `src/workspace/test_catalog.rs` (`TestCaseCategory` separating `Documented`/`Discovered`/`Generated`/`Executed`, `TestCatalogQuery`, `PaginatedTestCatalog`, `uncovered_requirements`, and `query_unified_catalog` without `400`-case truncation) and `ipc_query_test_catalog`.
- Implemented Sprint F: `src/qa_workflow/readiness.rs` (`discover_target_capabilities` across web, desktop, backend API, database, existing test runners, authentication, unsupported technologies, and missing environment), `src/qa_workflow/evidence_bundle.rs` (`ExecutionVerdict` 6 mandatory states and `evaluate_independent_verdict` blocking false passes from code/drafts/UI-only messages), and `ipc_discover_target_capabilities`.
- Verified `cargo fmt --all`, `cargo clippy --all-targets --locked -- -D warnings` (exit 0), `cargo check --manifest-path studio/src-tauri/Cargo.toml --locked --features tauri/custom-protocol` (exit 0), `workspace::test_catalog::` (**2/2 passed**), and `qa_workflow::` (**23/23 passed**). See [QA-FORGE-PRODUCTION-READINESS-01](docs/tasks/QA-FORGE-PRODUCTION-READINESS-01.md). Stop before Sprint G.

## QA-FORGE-PRODUCTION-READINESS-01 · Sprint G (Privacy Defaults) & Sprint H (ERP Docs & Handover) — 2026-12-15

- Implemented Sprint G: `src/workspace/privacy.rs` (`PrivacyPolicy` keeping local extraction/keyword retrieval enabled, blocking unapproved Gemini embeddings/cloud excerpts/Git diff/DB evidence cloud transfers, enforcing workspace isolation and API key protection) and `ipc_privacy_policy`.
- Implemented Sprint H: Created `QA-Forge-Handover/` with installation, user, configuration, privacy, troubleshooting, supported-technologies, demo-scenarios, and known-limitations guides, plus SPIL Mini ERP BA Report, BRD, FRD, SRS, User Stories, RTM, Role Matrix, Test Catalog, Synthetic Data, Expected Results, and PDF versions (`SPIL-Mini-ERP-BA-Report.pdf`, `SPIL-Mini-ERP-BRD.pdf`, `SPIL-Mini-ERP-User-Stories.pdf`).
- Verified `cargo clippy --all-targets --locked -- -D warnings` (exit 0), `cargo check --manifest-path studio/src-tauri/Cargo.toml --locked --features tauri/custom-protocol` (exit 0), `workspace::privacy::` (**1/1**), `workspace::report_knowledge::` (**11/11, 1 ignored**), `workspace::commit_review::` (**2/2**), `workspace::test_catalog::` (**2/2**), and `qa_workflow::` (**23/23**). See [QA-FORGE-PRODUCTION-READINESS-01](docs/tasks/QA-FORGE-PRODUCTION-READINESS-01.md).
- Built **0.4.0** release artifacts (`Cargo.toml`, `studio/package.json`, `studio/src-tauri/Cargo.toml`, `studio/src-tauri/tauri.conf.json`):
  - `target/release/ui_automation.exe` (35.22 MB, SHA-256 `CA2E6CD208AA83B02FEB32DF97C4CCC130594942662E135923E13325C9B9FAB6`)
  - `studio/src-tauri/target/release/qa-forge-studio.exe` (62.04 MB, SHA-256 `FC6029A617CE1CD6DD8454BF57BEA3A7F9209663BA5A59B0BFA9E6AC358C3219`)
  - `studio/src-tauri/target/release/bundle/nsis/QA Forge Studio_0.4.0_x64-setup.exe` (26.27 MiB, SHA-256 `0F4994620164386BF7406B2F05BCC08F901DF029B206AE98ACD26199F6726609`, unsigned).
- Additional WebView2 verification: after fixing `Page.reload` workspace-restoration waits and `not run`/`Status unavailable` badge checks in [studio_smoke.rs](src/studio_smoke.rs), `studio_webview2_project_gateway_and_cancellation` passed (**1/1** in 5.41 s) and `studio_webview2_invoice_chat_reports_print_fault_and_repaired_rerun` passed (**1/1** in 11.40 s, unsandboxed Chrome). `studio_webview2_platform_ipc_uses_frontend_contracts` passed `exercise_studio_appearance`, `Overview`, `exercise_project_button_review`, and `exercise_project_stop`, and failed at `"then explain App"` because the pre-existing backend intent router (`src/workspace/mod.rs`) classified it as `conversation` under `allowCloud=false`.

## Studio UI/UX completion and repair · Sprint STUDIO-UX-02 — 2026-12-15

- Completed P0–P2 repairs in [chatPresentation.ts](studio/src/lib/chatPresentation.ts), [settingsPolicy.ts](studio/src/lib/settingsPolicy.ts), [SettingsView.tsx](studio/src/views/SettingsView.tsx), [ProjectChat.tsx](studio/src/views/ProjectChat.tsx), [StudioShell.tsx](studio/src/StudioShell.tsx), [DefectsView.tsx](studio/src/views/DefectsView.tsx), [StatusBadge.tsx](studio/src/components/ui/StatusBadge.tsx), and [project_chat.rs](src/agent/project_chat.rs): fixed `warning`/`pending`/`skipped`/duplicate/contradictory-evidence/model-prose handling, split Settings saves independently, wired confirmed-only cancellation & live timelines, restored `<1024px` drawer history + focus trap, added local `Create bug` drafting from failed runs, and fixed `"then explain App"` `SourceAnalysis` routing.
- Verified `git diff --check`, `npm --prefix studio run typecheck`, `npm --prefix studio run build` (2,589 modules), `test-runtime-verdict.mjs`, `test-chat-presentation.mjs` (20+ cases), `test-settings-policy.mjs`, `cargo fmt --all -- --check`, `cargo clippy --all-targets --locked --offline -- -D warnings`, `studio/src-tauri` (**8/8**, 1 ignored), `tauri/custom-protocol` build, and all **5/5** required Windows WebView2 tests (`studio_webview2_report_knowledge_and_responsive_chat`, `studio_webview2_chat_session_lifecycle`, `studio_webview2_project_gateway_and_cancellation`, `studio_webview2_platform_ipc_uses_frontend_contracts`, `studio_webview2_library_lookup_runs_offline`), plus `agent::project_chat` (**1/1**). See [STUDIO-UX-02](docs/tasks/STUDIO-UX-02.md) and [REPAIR-ACCEPTANCE](docs/studio-ux/REPAIR-ACCEPTANCE.md) (**PARTIALLY ACCEPTED**: `R30` beginner participant session and standalone captures for remaining bug/rules states remain open).

## A–H closeout follow-up — 2026-12-15

- Sprint H portable handover was assembled from the current checkout. Both release builds passed, 38 packaged application hashes matched, the packaged CLI help ran, and the packaged Studio opened and closed on this workstation. Clean-machine acceptance remains open.
- Sprint A passed four offline PDF release checks. The Studio PDF upload and Sprint G enforcement closeouts are pending approvals in their parallel Codex threads. See [A–H task record](docs/tasks/QA-FORGE-PRODUCTION-READINESS-01.md).

## STUDIO-UX-02 verification follow-up

- Fixed the TypeScript build blocker and the drawer's Tab re-entry behavior. Typecheck, Vite, the three frontend regression scripts and the embedded Tauri build passed. Codex Luna independently reviewed the drawer and bug-draft code. The [mobile history capture](docs/evidence/STUDIO-UX-02/06-mobile-history.png) records the 400px drawer.
- Acceptance remains open. The latest full WebView2 run passed 2/5, with accessibility result, replay assertion and intermittent profile cleanup failures. See the [task record](docs/tasks/STUDIO-UX-02.md) for subsequent focused results. Live bug drafting, the remaining accessibility and visual states, and the R30 participant walkthrough remain open.

## A–H closeout verified on this workstation — 2026-12-15

- The live Sprint A Studio PDF upload smoke passed, including the partial import warning, extracted requirement counts, page-two search evidence, and owned WebView2 cleanup.
- Sprint G now requires dedicated Git diff and database evidence permissions on the covered model paths. The 15 focused Rust tests passed with loopback data, alongside Studio typecheck and Settings policy checks.
- Sprint H was refreshed with both release builds after the privacy changes. All 38 packaged file hashes matched. The refreshed Studio opened and closed on this workstation and the CLI help ran. Clean-machine and ERP pilot verification remain open. [Task record](docs/tasks/QA-FORGE-PRODUCTION-READINESS-01.md)

## Release audit on 2026-12-15

Hold distribution. All five Q10 false passes reproduced on this checkout. The brain reversed a below-threshold rule and semantic search reported a keyword fallback without returning the matching passage. Windows library rerun passed 326 with 35 ignored, 15 focused integration tests and Studio typecheck passed. See the [local gap audit](docs/tasks/GAP-AUDIT-20261215.md).

I–L checkpoint after repairs. All five Q10 probes, the below-100 boundary and semantic fallback are corrected. Focused suites passed 33 top-level tests with one PDF catalog failure. Hold distribution pending remaining verification. See [closure record](docs/tasks/CLOSURE-I-L.md).

## RUST-PDF-RUNTIME-01 · Rust PDF helpers

- Replaced the four top-level PDF scripts with Rust code for report PDF import and export, invoice PDF inspection, and Windows Save As. Removed the legacy workspace scripts. The Studio debug build, formatting, diff checks, and all four focused PDF tests passed. The first live invoice matrix exercised the Rust workflow but failed Chrome cleanup on multiple runs. See [RUST-PDF-RUNTIME-01](docs/tasks/RUST-PDF-RUNTIME-01.md).
Closure repair verified on 2026-12-15. All 63 handover IDs enumerated in PDF and Markdown. All 10 R3 tests, six Brain tests and three PDF unit tests passed. See [closure record](docs/tasks/CLOSURE-I-L.md).

## Studio report indexing and QA Brain recovery

- The affected workspace had five active documents and 59 local chunks. Its PDF import had no embedding opt-in and zero embedding attempts. The configured Gemini key returned a 768-dimensional vector on a synthetic request.
- Studio now accepts a dedicated embedding key, retains searchable imports on Gemini errors, and can resume opted-in indexing. QA Brain drafts remain available from indexed requirements when the AI planner rejects the request.
- Verified the Studio build, final synthetic WebView2 PDF upload, live synthetic Gemini retrieval and cache reuse, 18 report/RAG regression tests, and 11 Brain and planning tests. See [HYBRID-RAG-20261215](docs/tasks/HYBRID-RAG-20261215.md).
- Changed the startup provider to AGY ACP with Gemini 4 Hydrogen Low. The core and Studio default-selection tests and the rebuilt desktop app passed their checks.

## Studio document management and batch upload

- Report knowledge now lists persisted documents and their versions. Studio supports editing names and types, replacing imported files, confirmed index deletion, and mixed report uploads with individual types and Gemini consent.
- The 12 focused report-index tests and both WebView2 smoke tests passed. The running Studio locked the normal executable, so WebView2 verification used the new `qa-forge-studio-documents.exe`. See [STUDIO-REPORT-KNOWLEDGE](docs/tasks/STUDIO-REPORT-KNOWLEDGE.md).

## ERP sandbox smoke checks

The QA workflow ran “test this working or not in this” against the configured synthetic ERP. The saved report passed with 11 checks including backend order creation, LocalDB comparisons, dashboard filtering and cleanup. See [ERP-SMOKE-1215](docs/tasks/ERP-SMOKE-1215.md).
- Restored `User-Stories-and-AC.pdf` to the ERP workspace with nine local chunks. The rebuilt Studio displays documents first and detects the nested Tauri target and repository test formats. The readiness unit test and two WebView2 checks passed. Database and test login still require runtime profile configuration.

## Repository tests in chat

Studio now routes discovered test selections, language suites and stdio MCP checks to the Windows sandbox. Verified the original ERP guardrail and synthetic Cargo, unittest, Node JS/TS and MCP workflows, including an intentional JS failure and a .NET zero-test block. Both live tests, 44 focused regressions, Studio presentation checks and the desktop build passed. See [REPOSITORY-RUNNERS-1215](docs/tasks/REPOSITORY-RUNNERS-1215.md).

## Local report lists in chat

Verified both reported questions against the ERP workspace. Each returned 13 documented order cases. The scoped story list returned four stories and the full list returned 14. Conversation regression tests confirmed zero model requests for those list operations. The running app locked the normal output, so the WebView2 smoke test used the new qa-forge-studio-catalog.exe and passed. See [REPORT-CATALOG-CHAT-1215](docs/tasks/REPORT-CATALOG-CHAT-1215.md).

## Project-independent QA refactor · UNIVERSAL-QA-01 — 2026-12-15

- Removed `project_replay_erp`, `erp_intent`, `erp_qa::configured` / `dashboard_smoke` routing, and `"spil-reo"` hard-coding from `src/mcp_tools.rs`, `src/mcp_tools/handlers.rs`, `src/qa_workflow.rs`, `src/qa_workflow/planning.rs`, `src/qa_workflow/report.rs`, `src/workspace/mod.rs`, and `studio/src-tauri/src/platform_data.rs`; isolated `src/erp_qa.rs` as an optional regression fixture and extended `ProjectRuntimeProfile` in `src/workspace/profile.rs`.
- Added fingerprint-cached `ProjectCapabilities` discovery (`src/capabilities/{mod.rs,cache.rs,discover.rs}` + `mcp::discover_stdio_tools` in `src/mcp.rs`) wired into `src/universal_qa.rs` and validated in `tests/universal_capabilities_validation.rs` (**3/3 passed** across Python/OpenAPI/SQLite + cache hit, .NET, JS/TS, Rust, and optional ERP profile).
- Verified static core audit (**0** hard-coded ERP matches), `cargo fmt --all -- --check` (exit 0), `cargo clippy --all-targets --locked -- -D warnings` (exit 0), `cargo check --manifest-path studio/src-tauri/Cargo.toml --locked --features tauri/custom-protocol` (exit 0), `npm --prefix studio run typecheck` (exit 0), `universal_capabilities_validation` (**4/4 passed**, including live stdio MCP `tools/list`), and `mcp_stdio` + `q1` + `q2` + `q6` + `q10` (**25/25 passed**). See [UNIVERSAL-QA-01](docs/tasks/UNIVERSAL-QA-01.md).

## Sprint M stabilization · 2026-12-16

- Corrected capability cache invalidation for same-length OpenAPI edits and project marker changes. SQLite schemas and requirements refresh on a cache hit. The effective runtime profile is validated before capability discovery.
- The final Windows library suite passed 343 tests with 39 ignored. Nine integration tests passed, and both the Studio frontend and embedded Windows builds succeeded.
- All five local WebView2 acceptance tests passed on the rebuilt Studio.
- The direct synthetic good invoice passed with four pages and verified cleanup. The 25-run live invoice matrix exited 1 because two runs could not confirm Chrome termination. Hold distribution. See [SPRINT-M-STABILIZATION](docs/tasks/SPRINT-M-STABILIZATION.md).

## Sprint N capability-driven planning · 2026-12-16

- QA planning uses named OpenAPI operations when source context is allowed. Runtime reconciliation binds explicitly named HTTP operations by method and path. A discovered operation with no configured assertion remains inconclusive and explains the gap.
- Final Windows regression passed 359 tests across six suites with 39 ignored. The synthetic provider capture verified the planner context. The synthetic API verified that a configured GET cannot satisfy a requested POST on the same path.
- This increment covers literal OpenAPI routes. MCP and database inference are outside this increment. The Chrome invoice cleanup blocker still holds distribution. See [SPRINT-N-CAPABILITY-PLANNING](docs/tasks/SPRINT-N-CAPABILITY-PLANNING.md).

## SQLite, MCP and Chrome follow-up · 2026-12-16

- Explicit SQLite table and column checks use the validated workspace-local database in read-only mode. Named MCP checks verify tool advertisement through the existing sandbox and bounded pagination. Generic runtime checks no longer launch MCP discovery as a side effect.
- The 25-run live invoice matrix passed with the expected outcomes and verified cleanup. The sandbox repository matrix also passed, including a later-page tool and an absent MCP tool.
- Final Windows library regression passed 344 tests with 39 ignored. The focused integration suites passed 16 tests. This resolves the invoice matrix failure on the tested workstation. Clean-machine release acceptance was outside this run. See [CAPABILITY-AND-CHROME-CLOSURE](docs/tasks/CAPABILITY-AND-CHROME-CLOSURE.md).

## Selected application startup and creation verification ? 2026-12-16

- Runtime discovery reads package scripts and literal Vite development ports. A startup block now identifies the workflow as unexecuted. No automatic root probe is generated.
- Six Rust suites passed 372 tests with 40 ignored. Two opt-in local checks passed separately, covering installed Vite startup and Chrome form submission with SQLite readback. Studio tests and type checking passed.
- This verifies synthetic fixtures only. The inventory application and a live assistant provider were not exercised. See [RUNTIME-SOURCE](docs/tasks/RUNTIME-SOURCE.md).

## Chat continuation and desktop isolation (2026-12-16)

- 29 focused tests passed with 3 ignored. Studio test scripts, TypeScript and Tauri host compilation passed. Supported follow-ups preserve prior QA intent and keep recognized login values out of saved chat.
- Live desktop verification remains blocked. The synthetic WebView2 renderer failed before login in the Windows sandbox. No inventory creation was verified. See [CHAT-RESUME](docs/tasks/CHAT-RESUME.md).

## Desktop sign-in readiness

- The delayed-enable synthetic Tauri login passed with a hidden duplicate form and confirmed cleanup. Focused Rust tests passed 21 with 4 ignored.
- The current launcher uses a disposable local profile. OS sandbox verification remains unresolved. No ERP authentication was attempted. See [DESKTOP-LOGIN-READY](docs/tasks/DESKTOP-LOGIN-READY.md).

## DESKTOP-ISOLATION ? 2026-12-16

Approved standalone Tauri runs stage a copy, redirect app data and provide fresh SQL Server LocalDB. Synthetic native login and a separate .NET write/read probe passed with cleanup. Targeted library tests 52 passed, 4 ignored. Studio type and frontend tests passed. Same Windows account with host access. No real ERP or inventory verification. See docs/tasks/DESKTOP-ISOLATION.md.

## DESKTOP-CONTINUE (2026-12-16)

Restored landing capture before desktop credentials. Studio can resume a waiting sign-in in the same test process. The scoped retry resolver covers the reported typo and full login-button wording. Synthetic native login with a programmatic private reply passed. Targeted Rust tests 54 passed, 4 ignored. Studio frontend and Rust checks passed. See docs/tasks/DESKTOP-CONTINUE.md for verification limits.

## DESKTOP-SCREEN-STATE (2026-12-16)

Rebuilt and reopened Studio. Synthetic native test passed for delayed account setup, resumed login, simulated assistant reply, one order persisted in the fixture backend and independent LocalDB count checks. Targeted Rust suite 63 passed, 4 ignored. Real ERP and AI provider not exercised. See docs/tasks/DESKTOP-SCREEN-STATE.md.

## DESKTOP-AUTO-SETUP (2026-12-16)

First-run setup now attempts disposable account creation with tagged LocalDB, empty account table and unique form checks. It preserves manual fallback and separates login-button verification from setup. Live synthetic fixture passed, targeted suite 63 passed and 4 ignored. No live ERP verification. See docs/tasks/DESKTOP-AUTO-SETUP.md.

## DESKTOP-SESSION (2026-12-16)

The desktop runtime keeps the verified disposable account for the duration of a run and handles login plus dashboard verification locally. Synthetic native login and same-account recovery passed. Targeted tests 64 passed, 4 ignored. No real ERP run. See docs/tasks/DESKTOP-SESSION.md.

## Cross-platform source launch (2026-12-16)

The Windows launcher installed dependencies and built Studio and the CLI. Studio opened and closed in a window smoke check. Studio tests, typecheck, two Rust skill tests and the CLI probe passed. macOS and Linux launchers passed shell checks on Windows only. Native runs and the new CI matrix remain unverified. See docs/tasks/CROSS-PLATFORM.md and the setup guides linked from README.md.

The shared setup.cmd entry point passed Windows prerequisite and build-only verification, including Studio tests and the CLI probe. Mocked Unix dispatch checks passed. Fresh host installation and native macOS/Linux runs remain unverified.

## Studio installer packages (2026-12-16)

Local 0.4.1 artifacts and checksums are under target/installers/0.4.1. The unsigned Windows x64 setup passed archive checks and its extracted Studio window and CLI probe ran successfully. The private Mac source installer passed archive and simulated script checks only. Native Mac builds and DMG creation remain unverified. See docs/tasks/STUDIO-INSTALLERS.md.

The private Mac Builder ZIP adds PKG and app ZIP generation alongside DMG. Archive checks and simulated execution passed on Windows. Native artifacts still require a Mac.

## Analysis-first QA and local project crawling (2026-12-16)

The project QA workflow gates execution on fresh source analysis. The source graph now includes bounded nested README evidence and recognizes additional Python and JS/TS MCP declarations. Studio supports dedicated login checks, local page discovery and configured MCP inventory checks. See docs/tasks/ANALYSIS-FIRST.md.

Final Windows verification passed 386 library tests with 44 ignored, 16 selected integration tests, and a separate five-test web run including two live synthetic browser tests. The synthetic folder exercise covered source crawling, three MCP declarations, nested Node and Vite startup, local route and link discovery, private login evidence, and cleanup. Clippy and formatting passed. No Medi-Care authentication or production tests ran. The running desktop executable was locked. The separately linked debug build is studio/src-tauri/target/debug/qa-forge-studio-analysis-first.exe. Its file signature and hash were checked. The desktop window itself was not exercised.

### Studio setup and verification update (2026-12-16)

The standard studio/src-tauri/target/debug/qa-forge-studio.exe now includes the new UI and runtime. A fresh WebView2 smoke test passed on the rebuilt executable. Open a trusted test folder, select Start and check this project and send. Windows Studio supports consented locked npm restore for missing packages. MCP inventory can show source declarations without a live server. The cloud example uses a signed-in AGY adapter with five settings.

Windows verification passed 392 active library tests with 45 ignored. Separate runs passed five web tests including two synthetic live exercises, the Studio smoke test and AGY model discovery. CLI stdio discovery confirmed both crawl tools. Frontend typecheck, tests and build, Rust formatting, Clippy and both debug builds passed. No customer login or live cloud inference was verified. See docs/tasks/ANALYSIS-FIRST.md.

### Windows installer 0.4.2

Built the x64 NSIS setup with npm --prefix studio run installer:windows. Both workers have self-contained .NET runtimes and the offline WebView2 installer is included. Extracted binaries passed Windows contract validation and MCP tool listing (44 QA, 3 Target, 9 Windows). The setup executable is unsigned. No clean-machine installation test was performed.

### Windows 0.4.3 local auth routing (2026-12-17)

Built the unsigned installer. The reported prompts routed to the local browser checks with cloud disabled in synthetic tests. Verified the extracted MCP executable against a separate static site. Registration form inspection preserves an inconclusive account-creation verdict. The full library suite passed 398 tests with 45 ignored. Read-only discovery on the selected project resolved the public sign-in route and both service ports. No actual account was created or authenticated. See docs/tasks/ANALYSIS-FIRST.md for the hash, earlier failures and verification limits.

### Local web login routing and credential reuse

The compound login request and misspelled button request ran through the local browser verifier on a synthetic nested project with cloud disabled. It accepted a custom authentication endpoint and reused a private test login encrypted for the current Windows user, workspace and page. The compiled MediCare frontend validated empty inputs and handled simulated rejection and success, including navigation to the patient dashboard. The live MediCare backend remains unverified. Studio typechecking and frontend scripts passed. The generic Chrome redirect cleanup test still failed on retry. See docs/tasks/ANALYSIS-FIRST.md for verification details.

Built the unsigned Windows 0.4.4 installer and verified both packaged executables against the release build. Both reported prompts found the sign-in form on an isolated loopback site and waited for credentials. Cloud was disabled for that verification and the fixture received zero POSTs.

### Universal QA audit 2026-12-17

Synthetic HTTP controls reproduced false pass and false failure. Workflow lost a valid API oracle. Windows fixture retries passed after two failures. Universal readiness on hold pending repair approval. See docs/tasks/UQ-AUDIT-20261217.md and docs/UNIVERSAL_QA_ARCHITECTURE_AUDIT.md (local ignored documents). No product repair in this audit.

### Universal QA verdict-integrity sprint 2026-12-17

Verified the audit’s synthetic wire and ASP.NET Core controls. Complete fixed and chunked responses pass, truncated responses yield a transport error, and complete wrong values fail. The command-prefixed API objective passed in the workflow, with typed evidence in the saved report and matching offline verdicts. Six Rust suites passed 428 tests with 45 ignored. Formatting and build passed. Clippy exited 0 with incremental-cache warnings. See `docs/tasks/UQ-VERDICT-20261217.md` for commands, local evidence, and verification limits. Routing, planning retrieval, Windows reliability, and Python desktop discovery remain follow-up sprint work.

### Medi-Care live agent-generated cases 2026-12-17

The registered Medi-Care frontend and backend ran against disposable loopback PostgreSQL. All 10 Codex-generated cases passed, including real browser login and independent registration and booking database checks. The run used synthetic data and cleaned up its services. The Studio case-draft path now invokes the selected project's planner and records generated case evidence. See `docs/tasks/MEDICARE-AGENT-QA-20261217.md` and `target/medicare-agent-live-pd6qyn6r`.

### Adaptive web agent 2026-12-17

The web runner uses live accessible control names, scoped control discovery, and independent evidence for the final verdict. Source navigation traces follow the actual router bindings. The real Medi-Care registration-form check passed through the normal QA workflow with one AGY ACP model request. The agent selected the control from the live page, and the runner recorded the observed effect. See `docs/tasks/UQ-ADAPTIVE-WEB-20261217.md`. Windows desktop reliability is still open.

## Adaptive browser recovery (2026-12-18)

- [Recovery record](docs/tasks/UQ-RECOVERY-20261218.md) covers dynamic role tokens, same-page form feedback, rendered-text search, bounded in-session recovery and empty backend evidence. Synthetic Chrome DOM checks and four focused agent tests passed after the final prompt changes. The full suite passed 430 with 45 ignored before the last monitor and feedback edits. The monitor change passed 51 workflow tests. No live cross-account result was established.

## Live Studio integration checks (2026-12-18)

- [Live verification](docs/tasks/UQ-LIVE-CONNECTIONS-1218.md) covers browser time limits, API key configuration, ACP sessions and scoped MCP discovery. Two consecutive AGY and Chrome runs passed the two-role browser objective with an independent test-server count of one write before readback. Studio itself still requires a configured business oracle for an overall pass.
- Installed AGY and Codex ACP checks, the configured embedding API request and all four QA-scope MCP listings succeeded. The final library run passed 432 with 45 ignored. Studio restarted on the rebuilt development binary. The checks did not verify Medi-Care or direct chat API credentials.

## Browser record matching (2026-12-18)

- [Record search checks](docs/tasks/UQ-RECORD-SEARCH-1218.md) verified separate offscreen card matches and same-turn search evidence. The live two-role browser objective passed. A deliberately shortened run reached its limit before record readback and reported the missing evidence. Studio restarted. The originally reported appointment remains unverified.

## Selected project context and dropdown evidence (2026-12-18)

- [Live verification](docs/tasks/UQ-CONTEXT-1218.md) covers selected-project routing, browser source hints, screenshot analysis, DOM state changes and explicit web target readiness. Two opt-in Codex ACP and Chrome runs on a separate synthetic project passed the browser objective. The overall verifier still requires an independent oracle. The rebuilt Studio desktop window responded. The original target remains unverified.
