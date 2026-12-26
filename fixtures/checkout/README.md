# Synthetic checkout fixture

The fixture serves a React UI, a Rust HTTP service, and a disposable SQLite receipt store on an ephemeral loopback port. The access form uses a synthetic alias and code printed by the fixture command. Pricing rules and worked examples are recorded in [REQUIREMENTS.md](REQUIREMENTS.md). [jira-fixtures.json](jira-fixtures.json) contains three sanitized intake examples.

Build from the repository root after installing the [Windows prerequisites](../../README.md#start-on-windows). Chrome is required for `checkout-verify` and other live checkout checks.

```powershell
npm --prefix studio ci
node ./studio/node_modules/typescript/bin/tsc --project fixtures/checkout/tsconfig.json
node ./studio/node_modules/vite/bin/vite.js build --config fixtures/checkout/vite.config.mjs
cargo build --locked
.\target\debug\ui_automation.exe workspace checkout-serve 120
```

Open the URL printed by `checkout-serve`. The runtime creates a fresh receipt database and stops the fixture at the specified deadline.

For a quick pricing and smoke check without launching the UI, run `.\target\debug\ui_automation.exe workspace checkout-evaluate`. Use `workspace checkout-verify` for live Chrome, HTTP, and SQLite evidence.

| Command after `workspace` | Result |
| --- | --- |
| `checkout-verify` | Captures Chrome CDP, HTTP and SQLite evidence for one checkout. |
| `checkout-repeat` | Runs 20 alternating correct and seeded wrong-total trials. |
| `checkout-evaluate` | Compares the boundary corpus and five smoke cases against the independent oracle and the selected mutants. |
| `checkout-retrieval` | Measures matched synthetic retrieval queries using full context, text search, and a graph index. |
| `checkout-release` | Creates an owned Git target. The local Windows operator reviews the rules and plan, then authorizes desired-state promotion after staging verification. The reconciler observes the deployed artifact before reporting verification. |
| `test-plan <REPOSITORY_ID> <REV> <SOURCE_PATH> <FIXTURE_SHA256>` | Emits a JSON draft from the selected registered repository's pinned Knowledge Graph, with discovery citations and coverage gaps. The checkout command runs its own reviewed plan through the registered fixture adapter. |

Checkout release writes to a new local test repository and stores the manifest, evidence digests, exact approval record, and deployment verdict under the checkout evidence directory.
