# QA Forge Studio

Studio uses React and TypeScript for the interface and Tauri IPC to call the Rust core.

For a tour of every tab and a walkthrough of your first review, see the [plain-language user guide](../doc/USER_GUIDE.md).

## Start

Follow the [Windows, macOS or Linux setup](../README.md#quick-start). The root setup file also installs prerequisites and runs the smoke tests. If you used its private Node.js installation, keep using that file. With Node.js on your PATH, from this directory run `npm start` for the full app. Use `npm start -- --check` for basic prerequisite checks or `npm start -- --build-only` to compile without opening a window.

For frontend development with a local Tauri CLI, run `npm run tauri -- dev` after initial setup. `npm run dev` serves the frontend alone. Run `npm start` again to restore embedded assets after a dev build.

## Workflows

| View | What to do |
| --- | --- |
| **Open Folder** | Select a local Git checkout. **Project files** shows the source graph, BA draft, user stories, and draft checks. |
| **Report knowledge** | Index generated drafts or import a UTF-8 BA, user-story, or other report. |
| **QA Chat** | Ask `Review candidate commit from main to feature/checkout` or `Which buttons changed from main to feature/checkout?` using local refs. |
| **GitOps Diff** | Compare refs, inspect commits and patches, and review function changes and blast-radius evidence. |
| **QA Lab** | Run approved synthetic fixture workflows. |

After a Git comparison in QA Chat, ask `What changed since the previous review?` to use the last compared commit in that workspace as the base. The comparison uses the current head revision selected in QA Chat. Button findings cover static JSX and TSX changes across the pinned revisions.

`Test candidate commit from main to feature/checkout` also requests execution. The built-in runner supports the exact approved synthetic checkout package. Other candidates need an approved runner and artifact bound to the commit. Runtime checks establish behavior.

**Copy QA report path** locates `QA.md`, `test-cases.json`, and `report-citations.json`. Source checkouts normally store generated evidence under `.qa-data/`. Studio uses its app-local data directory outside a recognized source checkout.

## Providers and report retrieval

Local Git analysis and keyword search need no model. To configure optional cloud features, copy the [environment template](../.env.example) to a root `.env` and choose a provider in **Settings**. Allow prompt egress for authorized data only.

- **Codex (ACP)** uses an installed and authenticated Codex ACP adapter in read-only mode. The default endpoint is `acp://codex-acp`.
- **Antigravity (ACP)** uses an installed Antigravity executable. **Compatible ACP** uses `QA_ACP_COMMAND` and optional `QA_ACP_ARGS`.
- **Direct API** uses the selected provider key. Project-source excerpts require the explicit `project` data class and an allowed provider.
- **Report embeddings** independently selects keyword search or Gemini Embedding 001. Gemini uses `GEMINI_API_KEY`. Mark a synthetic test report for embedding at import.

Use `/reports <question>` for the selected explicit search mode or `/reports-gemini <question>` for vector search. `/reports-summary <question>` sends the selected provider up to three short excerpts from reports explicitly marked for synthetic embedding. Chat providers share the workspace index and cached query vectors.

## Troubleshooting and checks

If Vite port 4175 is occupied, close the earlier Studio development session before retrying. If a directly launched Debug build expects Vite, rebuild with `tauri/custom-protocol`. Live Chrome and Windows fixture tests need an interactive Windows desktop.

From the repository root:

```powershell
npm --prefix studio run typecheck
cargo test --locked --manifest-path studio/src-tauri/Cargo.toml --features tauri/custom-protocol
```

See the [agent architecture](../doc/AGENT_AND_MCP_DOCUMENTATION.md) and [checkout commands](../fixtures/checkout/README.md).
