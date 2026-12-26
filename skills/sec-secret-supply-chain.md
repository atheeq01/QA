---
name: sec-secret-supply-chain
category: security
description: Git history secret scanning, Windows DPAPI credential storage, egress scrubbing, and lockfile supply-chain hygiene.
---
# Secret Hygiene, DPAPI Storage & Supply-Chain Audit

## Objective
Prevent credential exposure across source files, logs, defect sheets, LLM prompts, and outbound webhooks while enforcing pinned dependency integrity.

## Execution Checklist
1. **Scan Source & Logs for Token Patterns:** Detect high-entropy prefixes (`AKIA`, `ghp_`, `github_pat_`, `AIza`, `sk-ant-`, `sk-proj-`, PEM `-----BEGIN` blocks, and `password=`/`token=` pairs) before persistence or egress.
2. **Enforce Windows DPAPI at Rest:** Store webhook URLs with embedded tokens and connector secrets exclusively in `.qa-data/secrets/<slot>.dpapi` encrypted via `CryptProtectData` (`CRYPTPROTECT_UI_FORBIDDEN`) with application entropy; keep `connectors.json` metadata-only.
3. **Require Human Egress Confirmation:** Block headless webhook dispatch; require a non-expired 120-second single-use approval token plus a clean outgoing secret-gate pass.
4. **Verify Lockfile Pinning:** Check `Cargo.toml` exact version pins (`=x.y.z` where required) and offline fixture lockfiles for unexpected transitive additions.
