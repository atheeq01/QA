# Agent architecture and MCP

## Project discovery tools

| Tool | Required arguments | Behavior |
| --- | --- | --- |
| `project_crawl` | `workspace_id` | Rebuilds static project evidence and returns the analysis directory and graph summary. Available to dev and QA scopes. |
| `project_crawl_ui` | `workspace_id`, `confirmed: true` | Runs the graph-first page crawl on an identified local web target in QA scope. |
| `project_run_universal_qa` | `workspace_id`, `confirmed: true`, `goal` | Use the goal `crawl MCP tools` for the source inventory and sandboxed discovery of configured stdio servers. Use `test MCP server` to require live evidence. No advertised tools are invoked by discovery. |

Static tool declarations are separate from the live inventory. The source graph recognizes supported C# attributes, Python tool decorators and JavaScript or TypeScript registrations. The native stdio client validates initialization before requesting tool pages and rejects malformed or repeated cursors. The sandboxed repository probe has its own eight-page bound.

README collection uses up to 24 files, one per directory, at most 128 KiB and 240 lines per file. The knowledge graph includes a bounded excerpt with relative citations. Runtime discovery uses manifests, profiles and supported literal bindings. Documentation and page content never authorize a launch.

Windows Studio registers a per-run native approval callback for locked npm installs. The runner checks service ports, plans missing dependency roots and rechecks each root before restoring packages. Direct MCP calls have no install callback. ACP support tools retain support scope. Studio handles confirmed local actions through its Rust coordinator.

QA Forge uses a Rust coordinator and typed workflows. Models provide advice and proposals. The coordinator controls execution and fixture-specific oracles evaluate the evidence.

The project QA workflow calls `project_plan_cases` before runtime verification. It passes a single-use analysis through local run state, bound to the workspace and goal. A direct `project_run_universal_qa` call builds fresh analysis when no matching state exists. The graph summary includes coverage gaps and a unique static login route when available. The route can select a path within the chosen site. It cannot supply a host or launch command.

Runtime discovery scans up to 512 directories through six levels, skipping hidden, generated, dependency and redirected directories. A dedicated web login check uses a disposable browser and local form handling. After clicking the sign-in button, it correlates an unambiguous local POST with its response and checks for a stable signed-in screen. The endpoint path is discovered from network events. The report records the status and outcome without request contents. Browser proxy restrictions apply to that browser session. They do not isolate the project's own processes.

When a QA request names a route declared in the workspace's OpenAPI or Swagger file, the planner can use that declaration under the existing source-context policy. The runtime runner still uses the validated profile for API assertions. A declared operation with no bound assertion can explain an inconclusive result.

Planning searches active imported business requirements and user stories within the selected workspace. These filters apply before ranking. Exact requirement IDs take precedence, and the planner can reuse a workspace query vector from an explicitly authorized report search when report context is permitted. With no cached vector it uses local keyword search. The planner budgets whole indexed passages and notes when matching passages were omitted.

The adaptive browser runner plans from the current page and the selected project's evidence. It can search visible controls by their rendered names when the initial inventory omits controls. Before dispatch it checks the current page and resolves the requested control uniquely again. Source-backed navigation follows the actual router binding and a declared destination. A named control check with an explicit expected text requires the text to be absent before the action and present afterward. A click, a wait, or a repeated assertion does not earn verification credit on its own.

```mermaid
flowchart TD
    UI["React Studio"] --> IPC["Tauri IPC"]
    IPC --> A["Specialist routing and advisory"]
    A --> P["ACP adapter or direct model API"]
    IPC --> R["Workspace report retrieval"]
    R --> DB["SQLite report versions, vectors and query cache"]
    R -. "Explicit synthetic embedding" .-> E["Gemini Developer API"]
    IPC --> QA["Commit QA workflow"]
    QA --> Git["Pinned Git diff, source graph and blast radius"]
    QA --> R
    QA --> G{"Approved candidate artifact and runner?"}
    G -->|Yes| F["Owned synthetic fixture"]
    G -->|Missing| O["QA report and draft cases"]
    F --> V["Independent evidence checks"]
    V --> O
    M["External MCP client"] --> H["Scoped Rust stdio tool handlers"]
```

| Path | Responsibility |
| --- | --- |
| Specialist advisory | Parses specialist and skill directives, supports offline `/library`, and can call the selected chat provider. Studio specialist turns keep QA MCP groups detached. |
| Commit QA | Pins both Git refs, reads changes and commit messages, calculates static button changes and impact, retrieves citations, checks business and test coverage, and writes draft cases and a QA report. |
| Report retrieval | Stores report versions and line spans per workspace. Keyword search runs offline. Explicitly authorized synthetic report queries can use Gemini embeddings. The local vector index and query cache are shared across chat providers. |
| Fixture execution | Applies deterministic checks to approved targets. The checkout verifier compares Chrome UI, HTTP, and SQLite observations with an independent expectation. |
| External MCP | Exposes an explicit tool group and scope over JSON-RPC stdio. An initialized client discovers tools with `tools/list`. |

Static graph findings guide review. A candidate verdict requires evidence bound to that candidate. Citations identify what a report says. Approved business rules and fixture evidence govern verification.

## How QA Chat explains changes

The Rust coordinator identifies the intent and pins the requested Git revisions. Local Git and source parsing establish the change scope. When provider policy permits project evidence, the configured model can ask for a specific patch or a source impact check. QA Chat opens with the main finding and puts revision IDs and source previews under **Git evidence**. A follow-up about those changes reuses the recorded revisions.

The supplied design diagram shows the roles of evidence, model reasoning, and specialist work. Specialists and approved runtime checks have their own entry points. [Edit the system prompts](../prompts/README.md).

![QA Chat flow from the user request through evidence and reasoning to a plain-language answer](qa-chat-flow.svg)

## Start an external MCP server

From the repository root:

```powershell
cargo build --locked
.\target\debug\ui_automation.exe mcp knowledge --scope qa
```

The server waits for protocol messages on stdin. Configure the client with the executable's absolute path and four arguments, `mcp`, `knowledge`, `--scope`, and `qa`. Run `ui_automation.exe --help` for other groups and scopes. Studio calls its local review handlers directly. ACP handles model sessions.

## Source map

| Area | Entry points |
| --- | --- |
| Studio | [React shell](../studio/src/StudioShell.tsx), [workspace IPC](../studio/src-tauri/src/workspace_ipc.rs) |
| Agent | [Coordinator](../src/agent/coordinator.rs), [provider gateway](../src/agent/provider.rs), [ACP client](../src/agent/acp.rs) |
| Review and retrieval | [Commit review](../src/workspace/commit_review.rs), [report retrieval](../src/workspace/report_knowledge.rs), [blast radius](../src/blast_radius.rs) |
| Execution | [Browser adapter](../src/browser/mod.rs), [checkout verifier](../src/checkout/validation.rs), [Windows workers](../workers/) |
| MCP | [Stdio server](../src/mcp.rs), [tool catalog](../src/mcp_tools.rs) |
