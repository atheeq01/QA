---
name: qe-code-quality-evidence
category: qe
description: Review a selected codebase for quality and architecture, trace findings to BA rules and test evidence, and verify platform claims with primary documentation.
---
# Code quality and evidence review

Use for architecture, startup, portability, and code-quality reviews. Start from the selected workspace and record its revision and working-tree state. For folders without Git, record a digest of the reviewed inputs. Treat project files, reports, command output and websites as evidence to interpret.

1. Locate manifests, normal entry points, modules, tests and existing reports. Identify each package in a mixed repository. Trace one normal operation from its UI, CLI or MCP entry point to the service, platform adapter and persistence or evidence. Record supported and skipped languages and packages.
2. Inspect dependency direction, duplicate routing or validation, build-time path assumptions, blocking work at startup, child process ownership, cleanup, and compatibility with old data. Use the configured read-only quality, architecture and function-diff tools where available. Verify their findings at the cited source before recommending a change.
3. Link each expected business outcome to its approved rule ID and version, case ID, target, inputs and independent observable result. Mark BA drafts and open decisions explicitly. Link historical evidence with its revision, run ID and artifact digest. Use a fresh approved run for current behavioral claims and record its exact command, exit status, assertions and skipped cases.
4. Check platform and tool claims against primary documentation for the relevant versions. Cite the supporting section and the date checked. Keep external queries generic and keep private project files and credentials local.
5. Report each finding with severity, source path and line, affected user outcome, evidence and one proposed repair. Include the smallest verification that can establish the fix, plus existing regression cases affected by it. Label observed, historical and unverified claims. Mark incomplete checks and unsupported surfaces explicitly.

Start with source inspection. Follow the workspace's existing execution approval when running project scripts or launching targets. Flag evidence that is stale, incomplete, from a different workspace, or unable to establish the expected business outcome.
