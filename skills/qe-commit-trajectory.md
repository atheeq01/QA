---
name: qe-commit-trajectory
category: qe
description: Churn hotspot detection, co-change companion analysis, and release PR readiness gates.
---
# Commit Trajectory, Hotspots & PR Readiness

## Objective
Analyze recent commit history to spot high-churn defect magnets, missing co-change updates, and incomplete test coverage before merge or release.

## Execution Checklist
1. **Identify Churn Hotspots:** Rank files by recent modification frequency weighted by defect recurrence in `defects.sqlite` to focus review depth where regressions cluster.
2. **Verify Co-Change Companions:** When contracts, migrations, or IPC payloads change, verify their historical companions (TypeScript bindings, C# DTOs, schema fixtures, and tests) changed in the same branch.
3. **Audit Test-to-Code Ratio:** Flag behavioral changes that add conditional branches or error states without corresponding negative/boundary test cases.
4. **Gate Verdict:** Summarize concrete blockers vs non-blocking follow-ups with commit SHAs and owner module mappings.
