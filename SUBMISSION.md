# Unified Web QA Agent Graph — Submission

**Latest stable tag:** `submission-stable`

## Phase Tags
- `phase-1a-stable` (`93c96115964a652a14ee7b618abed4613c4c70a2`): Fixed `web_agent` LLM oracle bug (`kind: "ui_agent"`, `judged_by: "llm"`) with failing-test-first proof; made ACP/cloud-only configurable (`QA_BROWSER_AGENT_REQUIRE_REMOTE`); passed chat history and business requirements to `web_agent`.
- `phase-1b-stable` (`b682bc3546dff5ef419ddb904358964e98adab3c`): Added `prompts/agent/router.md`, `src/qa_workflow/config.rs` (`GraphConfig`, `ToolDecisionLog`), `src/qa_workflow/approval.rs` (`RunApprovalScope`), and `src/qa_workflow/router.rs` (`RouterDecision`).
- `phase-2-stable` (`88bb68b2fe5e1c01e04c1942324e5725b1cad732`): Added `src/qa_workflow/observability_node.rs` (`ObservabilityGuard` with guaranteed `monitor_stop`) and `src/qa_workflow/verifier.rs` (independent oracle aggregation).
- `phase-3-stable` (`234155b4bd3a1b167eb5f78589484aba86e50b78`): Added `prompts/agent/planner.md`, `prompts/agent/executor.md`, `prompts/agent/failure_analyst.md`, `src/qa_workflow/failure_analyst.rs`, bounded replan loop, and on-demand `cdp_style_contrast_audit`.
- `phase-4-stable` (`1b1fc22cc32b2045dc4cd72abb3120bdaecfaea4`): Added `src/qa_workflow/analyst.rs`, `qa_workflow::run_shared_qa`, `qa_bug_sheet` Reporter trigger on failed verdicts, and `RouterDecision` browser dispatch in `universal_qa.rs`.
- `submission-stable`: Added `router` and `tool_decisions` persistence in `mcp-evidence.json` (`src/qa_workflow.rs`) and `tests/e2e_project_qa_proof.rs` proving end-to-end `qa_workflow::run` on `fixtures/web` and `Ask-SPIL`.

## End-to-End Studio Project QA Proof (`qa_workflow::run`, ACP, Disposable Data)
Executed via `cargo test --locked --test e2e_project_qa_proof -- --ignored --nocapture --test-threads=1`:
1. **`fixtures/web`** (`http://127.0.0.1:<ephemeral>/`, `allow_writes: false`):
   - **Router decision**: `task_kind: "web_qa"`, `execution_mode: "browser_agent"`, `needs_analyst_tools: ["project_plan_cases"]`, `needs_observability: true`, `needs_verifier_oracles: true`.
   - **Browser actions**: `browser-objective` (`kind: "ui_agent"`, `judged_by: "llm"`, `status: "inconclusive"`, `verified: []`) — observed sign-in form, stopped honestly because `allow_writes: false` and no credentials were supplied.
   - **Tool log**: `Analyst/project_plan_cases` (`completed`), `Observability/monitor_start` (`unavailable`: `arguments contains an unknown property`), `Executor/project_run_universal_qa` (`inconclusive`), `Verifier/evaluate_outcomes` (`completed`).
   - **Verdict**: `Unable to verify`
   - **Evidence path**: `E:\spil\ui_automation\.qa-data\qa-workflows\chrome-1797488297034-33004-2`
2. **`Ask-SPIL`** (`apps/web/dist` on ephemeral loopback, backend isolated, `allow_writes: false`):
   - **Router decision**: `task_kind: "web_qa"`, `execution_mode: "browser_agent"`, `needs_analyst_tools: ["project_plan_cases"]`, `needs_observability: true`, `needs_verifier_oracles: true`.
   - **Browser actions**: `browser-objective` (`kind: "ui_agent"`, `judged_by: "llm"`, `status: "inconclusive"`, `verified: []`) — observed sign-in form with disabled Sign in and `allow_writes: false`, stopped honestly.
   - **Tool log**: `Analyst/project_plan_cases` (`completed`), `Observability/monitor_start` (`unavailable`: `arguments contains an unknown property`), `Executor/project_run_universal_qa` (`inconclusive`), `Verifier/evaluate_outcomes` (`completed`).
   - **Verdict**: `Unable to verify`
   - **Evidence path**: `E:\spil\ui_automation\.qa-data\qa-workflows\chrome-1797488326760-33004-5`

## `run_shared_qa` Callers
- Defined at `src/qa_workflow.rs:167` (`pub fn run_shared_qa`).
- **0 external callers** currently invoke `run_shared_qa`; Studio Project QA (`studio/src-tauri/src/workspace_ipc.rs`) calls `qa_workflow::run` directly, while CLI `chat` (`src/cli.rs`) and Studio `ipc_chat_turn` (`studio/src-tauri/src/studio.rs`) still use `AgentSession` / `workspace::ask_prepared_project`.

## Earlier `web-replay` Failure Explanation
- `ui_automation web-replay` failed with `error: unknown command 'web-replay'` because `web-replay` is not a CLI subcommand. The actual CLI command is `ui_automation run --builtin login-search`, which initially failed at `s1_reset` (`connection timed out` on `127.0.0.1:4173`) because `ui_automation dev start --profile web-dev` had not been started yet. Once started, `run --builtin login-search` passed 14/14 steps.

## What Passed
- `cargo fmt --all -- --check`: **exit 0**
- `cargo clippy --all-targets --locked -- -D warnings`: **exit 0**
- `cargo test --locked --lib -- --test-threads=1`: **418 passed, 0 failed, 45 ignored**
- `cargo test --locked --test q1_verdict_accuracy --test q2_routing_drafting -- --test-threads=1`: **7/7 passed** (`q1_verdict_accuracy`), **5/5 passed** (`q2_routing_drafting`)
- Studio frontend build (`cd studio && npm run build`): **exit 0** (2,591 modules, 7.38s)
- Studio Tauri Rust tests (`cargo test --locked --offline --manifest-path studio/src-tauri/Cargo.toml --features tauri/custom-protocol`): **8 passed, 0 failed, 1 ignored**
- `e2e_studio_project_qa_fixtures_web_and_ask_spil`: **1/1 passed**

## What Wasn't Run & Known Limitations
- The 45 `#[ignore]`d library tests requiring external credentials/adapters or isolated interactive desktop sessions.
- `ObservabilityGuard::start` passed `{"workspace_id": ...}` to `monitor_start`, which rejected `workspace_id` as an unknown property (`unavailable` in tool log).
- `run_shared_qa` is not yet wired into `src/cli.rs` or `studio/src-tauri/src/studio.rs`.
