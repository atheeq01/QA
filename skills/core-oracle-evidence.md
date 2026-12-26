---
name: core-oracle-evidence
category: core
description: Independent SQLite, audit-log, and invoice print test oracles paired with SHA-256 deduplicated bug sheets.
---
# Independent Test Oracles & Verifiable Evidence

## Objective
Ground every QA verdict in independent domain computation and durable storage evidence rather than trusting UI text or model assertions alone.

## Execution Checklist
1. **Compute Expected Outcome Independently:** Derive expected totals, discounts (`compute_expected_discount_bps`), pagination counts, and state transitions using deterministic Rust oracle logic (`business_oracle`, `invoice`).
2. **Cross-Verify Three Planes:** Confirm agreement across (a) rendered UI/print surface, (b) SQLite/durable backend state, and (c) append-only JSONL audit logs (`audit_log_verify`).
3. **Deduplicate Defects by SHA-256 Fingerprint:** Record confirmed mismatches via `record_or_dedup_defect` so repeated failures increment `recurrence_count` and merge evidence paths instead of flooding triage queues.
4. **Export Tamper-Evident Bug Sheets:** Generate Markdown, formula-safe CSV, and print-styled HTML bug sheets hashed with SHA-256 for engineering sign-off.
