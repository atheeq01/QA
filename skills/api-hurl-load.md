---
name: api-hurl-load
category: qa
description: Chainable HTTP contract checks, JSON schema/OpenAPI boundary validation, and bounded p95 latency verification.
---
# HTTP API Contracts & Bounded Load Verification

## Objective
Validate REST and JSON-RPC endpoints for status codes, strict schema adherence, idempotency, and p95 latency regression against local baselines.

## Execution Checklist
1. **Chain Stateful Contract Steps:** Capture correlation IDs (`request_id`, `run_id`, resource IDs) from creation responses and assert downstream read/list/audit endpoints reflect identical durable state.
2. **Probe Schema Boundaries:** Test missing required fields, unknown JSON keys, integer overflow/underflow, empty strings, and invalid enum variants to verify deterministic `400`/`422` error envelopes.
3. **Measure Bounded Latency (`p50`/`p95`):** Run bounded warmup + measurement iterations against the owned loopback target and compare latency distributions against baseline thresholds (`performance_check`).
4. **Correlate Backend Telemetry:** Pair every non-2xx or slow response with `backend_logs_scan` and `audit_log_verify` using the propagated `request_id`.
