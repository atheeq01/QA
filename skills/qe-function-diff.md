---
name: qe-function-diff
category: qe
description: Tree-sitter function-level GitOps diff analysis and blast-radius test impact planning.
---
# Function-Level GitOps Diff & Blast-Radius Planning

## Objective
Map Git revision diffs to exact changed functions, types, and transitive callers across Rust, TypeScript, Python, and C# using Tree-sitter and the SQLite source graph.

## Execution Checklist
1. **Extract Semantic Diff:** Parse `base..head` hunks via `gitops` and resolve enclosing AST symbols (`fn`, `impl`, `class`, `interface`, exported handlers) rather than relying on raw line counts.
2. **Traverse Call & Import Graph:** Query `.qa-data/source-index` up to 2 hops from modified paths to identify downstream callers, IPC commands, and UI routes in the blast radius.
3. **Classify Contract Risk:** Flag signature mutations, error-handling removals, unguarded `unwrap()`/`expect()` additions in production paths, and schema version drift.
4. **Prioritize Targeted Checks:** Emit a minimal, high-signal verification matrix pairing each modified symbol with the exact unit, oracle, or scenario check that exercises it.
