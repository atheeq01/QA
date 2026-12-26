# SPIL Labs — Intern Onboarding & Readiness Report

**R&D / OPTI TEAM**

| Field | Details | Field | Details |
| :--- | :--- | :--- | :--- |
| **Report period** | 2026-12-03 to 2026-12-10 (Last Week R&D Sprint) | **Prepared by** | Nisal Vimukthi / Team Lead (with AI) |
| **Team / Department** | R&D / OPTI Team | **Review date** | 2026-12-10 |
| **Intern name(s)** | Atheek, Ackaash, Dilshan, Senilka (4 interns) | **Mentor / Team Lead** | Nisal Vimukthi |
| **Overall status** | In Progress (Onboarding & ERP KT Complete; R&D Prototypes Delivered; OPTI/DXF KT & Process Sign-Offs Pending) | **Next review** | 2026-12-17 |

---

## Context

This report tracks each intern's onboarding progress, access provisioning, office-resource readiness, domain knowledge transfer, and practical R&D evaluation based on their feature branches in `SPIL-QA-Agent` (`origin/atq_dev`, `origin/ackaash`, `origin/dilshan`, and `origin/senilka` compared against `origin/main`). It is intended to give the R&D / OPTI Team and relevant support teams a clear view of readiness, outstanding actions, blockers, and the next steps required before interns work independently on assigned SPIL QA Agent development and R&D activities.

---

## 1. Executive Summary

| Area | Current status | Summary / key observations |
| :--- | :--- | :--- |
| **Intern onboarding process** | In Progress | Welcome, role briefing, and workflow orientation active; formal HR/IT security & NDA sign-off records to be confirmed in Section 2. |
| **System access** | Completed | Company Email, Microsoft Teams, HRIS, and Azure DevOps / Git repository access provisioned for all 4 interns (verified by branch pushes on `2026-12-09`). |
| **Office-provided resources** | Pending / To Be Confirmed | Hardware asset tags, monitor/peripheral allocation, VPN, and workspace seating details require IT/Admin confirmation. |
| **Domain knowledge transfer** | In Progress | **SPIL ERP overview** KT sessions completed for all 4 interns. SPIL OPTI, Shape/DXF domain, QA Bot, and formal R&D/Dev workflow KT sessions remain Pending / To Be Confirmed. |
| **Domain knowledge evaluation** | In Progress | ERP workflow understanding demonstrated; OPTI, Glass/Cutting, DXF/Shape, and SPIL production architecture evaluations remain Pending / To Be Assessed. |
| **QA Bot understanding** | Strong (R&D Prototype Level) | All 4 interns independently architected, built, and documented substantial QA Agent prototypes (QA Forge, Autonomous QA Platform, DP Crawler, QA Bot) across Python, Rust, and TypeScript. |
| **R&D process understanding** | Pass with Coaching | Strong prototyping, problem framing, and documentation across all 4 branches; Git branching/PR hygiene (small commits, repo layout conventions, avoiding root overwrites) needs team standardization. |

---

## 2. Intern Onboarding Process

Track completion of the standard onboarding activities for each intern. Record the responsible person and completion date.

| Onboarding activity | Expected outcome | Owner | Status / Date |
| :--- | :--- | :--- | :--- |
| **Welcome and company introduction** | Company, team structure, policies and working arrangements explained. | HR / Team Lead | Done (Onboarding Cohort — 2026-12) |
| **Intern role and responsibility briefing** | Role, assigned mentor, project / workstream and expected outcomes confirmed. | Team Lead (Nisal Vimukthi) | Done (QA Agent R&D Assigned — 2026-12) |
| **Workplace and process orientation** | Office guidelines, attendance, communication channels and escalation process explained. | HR / Team Lead | In Progress (HRIS & Teams active; formal sign-off Pending / To Be Confirmed) |
| **Security and confidentiality briefing** | NDA, IP, data handling, AI usage and repository security requirements explained. | Team Lead / IT | Pending / To Be Confirmed |
| **Development workflow briefing** | Git branching, pull requests, code review, task tracking and documentation process explained. | Mentor | In Progress (Feature branches active; PR/commit hygiene briefing scheduled) |

---

## 3. System & Application Access Provisioning

Confirm that each intern has the required account and permission level. Access should be limited to the intern's assigned responsibilities.

| System / application | Required access / purpose | Provisioned by | Status | Date / notes |
| :--- | :--- | :--- | :--- | :--- |
| **Company Email** | Official company communication and calendar access. | IT / Admin | Done | Provisioned for Atheek, Ackaash, Dilshan, and Senilka. |
| **Microsoft Teams** | Team channels, meetings, internal communication and collaboration. | IT / Admin | Done | Provisioned for all 4 interns for daily R&D/team syncs. |
| **HRIS** | Employee / intern profile, attendance, leave or other applicable HR workflows. | HR / Admin | Done | Provisioned for all 4 interns during onboarding. |
| **Azure DevOps** | Assigned project repositories, boards and development resources; feature-branch work and PR workflow. | Team Lead / DevOps Admin | Done | Verified via commits on `SPIL-QA-Agent` branches (`atq_dev`, `ackaash`, `dilshan`, `senilka`) on 2026-12-09. |

---

## 4. Office-Provided Resources & Development Readiness

Record whether the required company resources have been allocated. Interns should not use personal devices to access restricted company code or systems unless explicitly approved under company policy.

| Resource | Requirement / verification | Responsible team | Status | Remarks |
| :--- | :--- | :--- | :--- | :--- |
| **Office laptop / desktop** | Company-managed device allocated and configured. | IT / Admin | Pending / To Be Confirmed | Asset IDs and device assignment to be recorded by IT. |
| **Monitor** | Required monitor(s) allocated for development work. | IT / Admin | Pending / To Be Confirmed | Quantity per intern to be confirmed by IT / Admin. |
| **Keyboard / mouse / peripherals** | Working peripherals provided where required. | IT / Admin | Pending / To Be Confirmed | Details to be confirmed by IT / Admin. |
| **Network / VPN access** | Approved network access configured where applicable. | IT / Admin | Pending / To Be Confirmed | Required before accessing internal SPIL ERP/OPTI test environments. |
| **Development tools** | IDE, Git, runtimes, SDKs and approved utilities installed. | IT / Mentor | In Progress | Git, Python, Node/pnpm, and Rust toolchains used across branches; standardize approved local setup. |
| **Workspace** | Suitable office seating and workspace assigned. | Admin | Pending / To Be Confirmed | Seating allocation to be recorded by Admin. |

---

## 5. Domain Knowledge Transfer Sessions

Track completion of product and business-domain knowledge transfer sessions. Record the session date, presenter, topics covered and any follow-up required.

| Session / topic | Coverage / expected learning | Presenter | Date | Status / follow-up |
| :--- | :--- | :--- | :--- | :--- |
| **SPIL Labs and OPTI Team introduction** | Team responsibilities, products, customers and development context. | Pending / To Be Confirmed | Pending / To Be Confirmed | In Progress — Team context shared; formal OPTI intro session to be logged. |
| **SPIL OPTI overview** | Core workflows, optimization concepts and key modules. | Pending / To Be Confirmed | Pending / To Be Confirmed | Pending / To Be Confirmed — Schedule/confirm completion. |
| **Shape / DXF domain** | Shape definitions, DXF handling, cutouts and geometry concepts. | Pending / To Be Confirmed | Pending / To Be Confirmed | Pending / To Be Confirmed — Required prior to OPTI/CAD QA tasks. |
| **SPIL ERP overview** | Relevant ERP workflows, order processing and system interactions. | Pending / To Be Confirmed | 2026-12 (Completed) | **Done** — ERP side KT sessions completed by all 4 interns. |
| **QA process and QA Bot** | Current QA workflow, test execution, reporting and QA Bot capabilities. | Pending / To Be Confirmed | Pending / To Be Confirmed | In Progress — Interns built R&D QA Bot prototypes; align on SPIL internal QA workflow. |
| **R&D process** | How R&D tasks are proposed, researched, implemented, validated and documented. | Pending / To Be Confirmed | Pending / To Be Confirmed | In Progress — Demonstrated via R&D proposals and prototypes; formalize SPIL R&D cadence. |
| **Development workflow** | Repository structure, branching, PRs, reviews, build and release practices. | Pending / To Be Confirmed | Pending / To Be Confirmed | Follow-up Required — Standardize branch folder paths, small commits, and PR reviews. |

---

## 6. Domain Knowledge Evaluation

After the knowledge-transfer sessions, evaluate whether each intern can explain the relevant concepts and apply them to practical scenarios. Record evidence rather than relying only on session attendance.

| Evaluation area | Assessment method / expected evidence | Result | Knowledge gaps / actions |
| :--- | :--- | :--- | :--- |
| **Product and module understanding** | Explain the purpose and main workflow of the assigned SPIL product / module. | Pending / To Be Assessed | ERP context covered; assess OPTI module understanding after OPTI KT. |
| **Glass and cutting domain** | Explain relevant glass, stock, remnant, yield, waste, shape and cutout concepts. | Pending / To Be Assessed | Blocked on Shape / DXF & OPTI KT completion. |
| **ERP workflow understanding** | Describe the relevant business process and key data flow. | Completed KT / Assessment Pending | ERP KT completed; conduct practical walkthrough check on SPIL ERP test flows. |
| **DXF / shape understanding** | Identify supported geometry concepts and explain the assigned shape workflow, if applicable. | Pending / To Be Assessed | Blocked on Shape / DXF domain KT. |
| **Technical architecture awareness** | Identify relevant application components, services, repositories and dependencies. | Pass (QA Agent R&D) | All 4 demonstrated strong modular architecture in their QA prototypes; next step is mapping to SPIL production repos. |

---

## 7. QA Bot & Current QA Process Evaluation

Evaluate the intern's understanding of the existing QA process and the role of the QA Bot. The assessment should be based on a walkthrough and a practical exercise using an approved test environment.

| Evaluation checkpoint | Expected capability / evidence | Result | Comments / next action |
| :--- | :--- | :--- | :--- |
| **Current QA process** | Explain how test scenarios are identified, prepared, executed and reported. | Pass (Strong R&D Foundation) | All 4 modeled test planning, execution, and reporting in code; align with SPIL's internal QA checklist. |
| **QA Bot purpose and workflow** | Explain what the QA Bot does, its inputs, outputs, limitations and human review points. | Pass | All 4 enforced human-in-the-loop approvals, safety gates, and deterministic verification over blind LLM trust. |
| **Test-case understanding** | Read and interpret an existing test case; identify expected results and acceptance criteria. | Pass | Evidenced by BA/test contracts (Atheek), planned test cases (Ackaash), scenarios (Dilshan), and workflow suites (Senilka). |
| **Test execution** | Run an approved test scenario and capture clear evidence of the result. | Pass (Local/Fixture); Windows Pending for some | Atheek (74+ pytest, Chrome smoke), Ackaash (140+ tests, live Chrome), Dilshan (Vitest + live HTTP smoke; Windows UIA unproven), Senilka (24 pytest suites). |
| **Defect reporting** | Report a reproducible issue with steps, expected / actual result, logs and evidence. | Pass | Strong structured outputs: SHA-256 artifacts (`qa.db`), `bugs.md`/`report.html`, redacted screenshots, and HTML/JUnit/JSON reports. |
| **Result validation** | Review bot output and independently verify whether the result is correct. | Pass | Atheek's independent verifier, Ackaash's ADR-009 `IndependentValidator`, Dilshan's Level 1 deterministic diagnosis, and Senilka's state verification. |

---

## 8. R&D Process Evaluation

Assess whether interns understand the team's current R&D process and can follow it for a small, supervised assignment.

| Process area | Expected understanding / evidence | Result | Comments / next action |
| :--- | :--- | :--- | :--- |
| **Problem definition** | Understand the problem statement, objective, scope and expected outcome. | Pass | Each intern clearly framed a distinct QA Agent architecture addressing reliability, safety, and Windows/Web automation. |
| **Research and feasibility** | Identify relevant approaches, review references and explain feasibility and trade-offs. | Pass | Strong trade-off documentation (e.g., direct CDP vs Playwright, Rust vs Python/TS, Level 1 deterministic vs Level 2 LLM). |
| **Task breakdown and planning** | Break work into manageable tasks, identify dependencies and estimate effort. | Pass | Clear sprint/phase breakdowns (`PROGRESS.md`, `PROJECT_ANALYSIS.md`, `IMPLEMENTATION_PLAN.md`, `QA_Bot_Enhanced_RnD_Proposal.md`). |
| **Prototype / implementation** | Build a small proof of concept or implementation in the approved environment. | Pass (Exceeded Expectations) | All 4 delivered substantial working prototypes (142–346 files per branch) with real browser/desktop/database integrations. |
| **Testing and validation** | Define success criteria, test edge cases and record results. | Pass with Notes | Automated test suites present on all 4 branches; independent verification on a shared SPIL Windows test environment is the next gate. |
| **Documentation and presentation** | Document findings, limitations and recommendations; present the outcome to the team. | Pass | Extensive architecture docs, audit reports, and honest limitation tracking across all 4 branches. |
| **Review and next steps** | Respond to feedback and identify follow-up work or improvements. | In Progress | Next step: unify the best components from all 4 prototypes into a single SPIL-QA-Agent roadmap via small PRs. |

---

## 9. Overall Readiness Assessment

Use this section to determine whether the intern is ready to begin the assigned development / R&D work independently, requires supervised work, or needs additional onboarding.

### Cohort Summary

| Readiness category | Status | Evidence / remarks |
| :--- | :--- | :--- |
| **Onboarding and policy briefing** | In Progress | Email, Teams, HRIS, and DevOps active; security/NDA sign-off pending confirmation. |
| **Required accounts and access** | Complete | Company Email, Teams, HRIS, and Azure DevOps / Git verified for all 4 interns. |
| **Office resources and environment** | Pending / To Be Confirmed | Hardware/seat/VPN asset tracking to be completed by IT/Admin. |
| **Domain knowledge transfer** | In Progress | **ERP KT Complete** for all 4; SPIL OPTI & Shape/DXF KT pending. |
| **Domain knowledge evaluation** | Pending / Follow-up Required | Practical ERP walkthrough and OPTI/DXF assessments pending. |
| **QA Bot and QA process evaluation** | Pass (R&D Level) | Strong autonomous QA engineering prototypes; ready to map to SPIL's QA workflow. |
| **R&D process evaluation** | Pass (Supervised) | High technical velocity; requires coaching on incremental Git/PR workflow and repo conventions. |

### Individual Readiness Matrix

| Intern | Branch | Technical Readiness | Domain / Process Readiness | Overall Recommendation |
| :--- | :--- | :--- | :--- | :--- |
| **Atheek** | `origin/atq_dev` | High (Full-stack Python/React/LangGraph + Rust CDP worker) | ERP KT Done; OPTI/DXF Pending; Git root hygiene coaching needed | **Ready with Mentor Supervision** |
| **Ackaash** | `origin/ackaash` | High (Systems Rust, 29 crates, Postgres/pgvector, React) | ERP KT Done; OPTI/DXF Pending; scoping & incremental PR coaching needed | **Ready with Mentor Supervision** |
| **Dilshan** | `origin/dilshan` | High (TypeScript/Node, raw CDP, strict architecture & self-audit) | ERP KT Done; OPTI/DXF Pending; live Windows UIA verification needed | **Ready with Mentor Supervision** |
| **Senilka** | `origin/senilka` | High (Python Windows UIA/CDP, Hybrid Router, SDK & MCP server) | ERP KT Done; OPTI/DXF Pending; repo path & security/redaction alignment needed | **Ready with Mentor Supervision** |

---

## 10. Outstanding Actions, Blockers & Support Required

| No. | Action / blocker | Owner | Target date | Status / update |
| :--- | :--- | :--- | :--- | :--- |
| 1 | Complete **SPIL OPTI** and **Shape / DXF domain** KT sessions and run practical domain evaluations. | Team Lead / Domain Presenter | 2026-12-17 | Pending |
| 2 | Confirm & record IT asset allocation (laptops, monitors, peripherals, VPN, seating) and Security/NDA briefing sign-offs. | IT / Admin / HR | 2026-12-17 | Pending |
| 3 | Provision an approved **isolated Windows test guest / runner** to validate Windows UIA, WebView2, and ERP automation end-to-end (unblocks Atheek Sprint 2 & Dilshan Phase 3). | IT / DevOps / Team Lead | 2026-12-17 | Blocked / Pending Infrastructure |
| 4 | Conduct **Git & Repo Hygiene Workshop**: standardize branch directory conventions (avoid overwriting root `README.md` or placing files outside `doc/R&D/<Name>/`), enforce small incremental PRs, and clean up duplicate worker folders. | Mentor / Team Lead | 2026-12-13 | Scheduled |
| 5 | **Architecture Convergence Review**: align all 4 interns to consolidate strengths (e.g., Atheek's BA approval & LangGraph ledger, Ackaash's safety/validator invariants, Dilshan's raw CDP & diagnosis engine, Senilka's Windows UIA/UWP & MCP integration) into the unified `main` branch. | Nisal Vimukthi + All 4 Interns | 2026-12-17 | Planned |

---

## 11. Mentor / Team Lead Recommendation

- [ ] Ready to begin assigned development / R&D tasks.
- [x] **Ready to begin with mentor supervision and regular checkpoints.**
- [ ] Additional onboarding, access, resources or knowledge-transfer sessions required.
- [ ] Not yet ready for development access / assigned work; review outstanding requirements.

**Mentor / Team Lead comments:**

All four interns demonstrated exceptional technical initiative and engineering depth during last week's R&D sprint on the QA Agent, while completing Company Email, Teams, HRIS, Azure DevOps onboarding, and ERP KT sessions. Each intern approached the QA Agent challenge from a complementary architectural angle: **Atheek** built a disciplined, chat-first Python/LangGraph workbench with strict BA approvals and SHA-256 evidence; **Ackaash** engineered an ambitious 29-crate Rust platform with blind validation, visual/accessibility/security engines, and interactive app mapping; **Dilshan** delivered a safety-first TypeScript crawler with raw CDP remediation and exemplary self-audit discipline; and **Senilka** built a practical, Windows-first Python automation engine with native UIA/UWP app launching and MCP server integration.

None of the four should work in silos going forward. Under mentor supervision with weekly checkpoints, the immediate priority is (1) completing OPTI/DXF domain KT and IT/NDA sign-offs, (2) enforcing clean Git PR workflows, and (3) converging their strongest modules into a single, maintainable SPIL QA Agent architecture tested against real SPIL ERP and Windows desktop targets.

---

## 12. Review & Approval

| Role | Name | Signature | Date |
| :--- | :--- | :--- | :--- |
| **Intern 1** | Atheek | ______________________ | __________ |
| **Intern 2** | Ackaash | ______________________ | __________ |
| **Intern 3** | Dilshan | ______________________ | __________ |
| **Intern 4** | Senilka | ______________________ | __________ |
| **Mentor** | Nisal Vimukthi | ______________________ | __________ |
| **Team Lead** | Nisal Vimukthi | ______________________ | __________ |
| **HR / Admin (where applicable)** | [Name] | ______________________ | __________ |
| **IT / DevOps (where applicable)** | [Name] | ______________________ | __________ |

---

# Appendix A: Individual Intern R&D Work Review, Capabilities & 2-Minute Read Summaries

## Comparative Overview (Branches vs. `origin/main`)

| Metric / Dimension | Atheek (`origin/atq_dev`) | Ackaash (`origin/ackaash`) | Dilshan (`origin/dilshan`) | Senilka (`origin/senilka`) |
| :--- | :--- | :--- | :--- | :--- |
| **Project Name** | **QA Forge** | **Autonomous QA Platform** | **DP Crawler (`dpcrawl`)** | **QA Bot** |
| **Primary Stack** | Python/FastAPI, SQLite/Alembic, LangGraph, ChromaDB, React/TS, Rust CDP worker | Rust (29 crates, Axum), PostgreSQL 16 + `pgvector`, React/TS/Tailwind | TypeScript/Node 24, raw CDP, React dashboard, .NET 8 & Swift helpers | Python 3.11+, Click/FastAPI/SQLite, `pywinauto`, MCP SDK, React/TS |
| **Diff vs `main`** | 154 files (+33,026 / -60) | 300 files (+86,328) | 346 files (+73,902) | 142 files (+36,197) |
| **Commits** | 2 commits (`b1774f8`, `aa97a62`) | 1 commit (`8d526d4`) | 2 commits (`c149756`, `a62b1b0`) | 2 commits (`6e9ce96`, `a179882`) |
| **Standout Strength** | BA-to-verification traceability, honest sprint ledger, hybrid code RAG | Non-bypassable safety pipeline, ADR-009 blind validator, breadth of QA engines | Raw CDP remediation, architecture boundary tests, honest validation matrix | Windows-first UIA/UWP app launcher, Hybrid Router, Python SDK & MCP server |
| **Primary Coaching Need** | Repo root discipline (`README.md` overwrite), duplicate Rust worker cleanup | Scoping 29-crate/Postgres complexity & breaking bulk commits into PRs | Live Windows UIA/WebView2 verification on a real Windows runner | Moving from root `R&D/` to `doc/R&D/`, secret redaction & blind verification |

---

## 1. Atheek — Branch `origin/atq_dev` ("QA Forge")

### 2-Minute Read Summary

During last week's R&D sprint, Atheek built **QA Forge** on the `atq_dev` branch—a local-first, Windows-oriented AI-assisted QA workbench spanning 154 files and over 33,000 lines of code across Python, TypeScript/React, and Rust. Rather than letting an LLM guess whether a test passed, QA Forge enforces a strict **"chat first, tools first, AI last"** philosophy. Engineers interact through a React/TypeScript chat interface backed by a FastAPI controller, SQLite with Alembic migrations, and bounded LangGraph orchestration. Before any automated test runs, business rules (BA) and test plans must be versioned and explicitly approved by a human, locking exact digests so stale plans cannot execute silently.

To prove the system end-to-end without external dependencies, Atheek built a synthetic checkout and order fixture with both a valid implementation and an intentional "wrong rounding mutant," verifying that his deterministic verifier accurately distinguishes `PASS`, `FAIL`, `INCOMPLETE`, and `BLOCKED` outcomes. Every run produces an immutable ledger (`events.jsonl`, `result.json`, `qa-report.md`) with SHA-256 hashed artifacts and secret-redacted screenshots captured via a custom Python Chrome DevTools Protocol (CDP) driver. He also implemented a revision-aware code knowledge graph (using Python AST and Tree-sitter for JS/TS/TSX), hybrid FTS5 and ChromaDB semantic retrieval, read-only Git impact analysis, and a new Rust CDP JSON-RPC worker (`rust-cdp-worker`) in his second commit.

Equally impressive is Atheek's engineering discipline in `PROGRESS.md`: he transparently logs failing intermediate runs, fixes, independent review findings, and exact test counts (74+ passing backend tests, TypeScript/Vite builds, and live Chrome smoke tests), while honestly marking the isolated Windows guest runner as a remaining blocker (~45% overall roadmap complete). His main areas for coaching are Git/repo hygiene—specifically committing directly to the repository root (which overwrote `main`'s `README.md`), leaving two Rust worker directories (`rust-cdp-worker/` and `workers/cdp-rust/`), and pushing large bulk commits instead of incremental pull requests.

### Capability Assessment

- **Core Strengths:** Systems-level thinking around auditability, human-in-the-loop governance (BA/plan digest locking), full-stack execution (FastAPI + SQLAlchemy 2.0 + LangGraph + React + Rust), and rigorous, honest sprint documentation.
- **Technical Depth:** High. Demonstrates mastery of database migrations, deterministic test oracles, hybrid RAG (FTS5 + ChromaDB), AST/Tree-sitter parsing, and low-level CDP.
- **Areas for Growth / Coaching:** Keep work scoped to designated folders/PRs without overwriting shared root files; consolidate duplicate worker directories; adopt smaller, reviewable commits.
- **Best-Fit Role in SPIL QA Agent:** Lead contributor for **Orchestration, BA/Test-Plan Approval Governance, Evidence Ledger, and Code-Impact RAG**.

---

## 2. Ackaash — Branch `origin/ackaash` ("Autonomous AI-Powered QA Engineering Platform")

### 2-Minute Read Summary

Ackaash delivered the most architecturally expansive prototype of the cohort on the `ackaash` branch: a **Rust-first Autonomous AI-Powered QA Engineering Platform** organized under `doc/ackaash/`, totaling 300 files and over 86,300 lines of code. His workspace comprises **29 Rust crates**, **57 native tools**, **14 PostgreSQL 16 + `pgvector` migrations**, an Axum REST/SSE server, a CLI, and a rebuilt React 18 + TypeScript + Tailwind control-plane dashboard.

What sets Ackaash's work apart is his strict enforcement of architectural invariants. Every action—whether triggered by an LLM agent, the dashboard, or MCP—must flow through a single non-bypassable pipeline (`ToolRegistry` → `ToolExecutor` → `qa-safety` → Owning Engine → Postgres `audit_log`). Following ADR-009, LLM agents propose plans and investigate failures, but a blind `IndependentValidator`—structurally stripped of agent reasoning—computes final verdicts (`confirmed_pass`, `confirmed_fail`, `blocked`, `inconclusive`, `insufficient_evidence`) strictly from deterministic assertions and SHA-256 verified, secret-redacted evidence.

Beyond functional UI testing across custom Rust CDP (Web) and Win32 UIA (Windows Desktop), Ackaash built dedicated crates for pure-Rust SSIM/pixel visual regression (requiring human-approved baselines), WCAG 2.2 accessibility auditing, Core Web Vitals performance budgets, double-gated non-destructive security checks (`qa-security`), API/DB/network engines, and an 8-phase **Interactive Application Explorer** that maps dynamic modals, tabs, and SPA states and detects UI drift across runs. His `PROJECT_ANALYSIS.md` documents 140+ passing tests, zero compiler warnings, and real-world fixes from live Gemini runs (such as preserving `thought_signature` and Tailwind-safe CSS escaping). His primary coaching areas are practical scoping and Git workflow: the entire 10+ phase platform landed in a single massive commit (`8d526d4`), and a 29-crate + PostgreSQL/`pgvector` stack will require careful simplification or modular extraction before the team can maintain it in production.

### Capability Assessment

- **Core Strengths:** Exceptional systems engineering in Rust, security-first design (SSRF guards, fail-closed `CredentialVault`, secret scrubbing), multi-domain QA breadth (functional, visual, a11y, perf, security), and clean trait-based modularity.
- **Technical Depth:** Very High. Rare ability for an intern to architect a 29-crate Rust workspace with `pgvector` memory, pure-Rust image diffing, and custom CDP/UIA drivers.
- **Areas for Growth / Coaching:** Break monumental work into incremental, reviewable milestones/PRs; balance architectural completeness against operational simplicity (e.g., whether SPIL needs Postgres+`pgvector` vs. lightweight local storage).
- **Best-Fit Role in SPIL QA Agent:** Lead contributor for **Core Safety Guardrails, Blind Verdict Validation, Rust CDP/Visual/Accessibility/Security Engines, and Interactive App Mapping**.

---

## 3. Dilshan — Branch `origin/dilshan` ("DP Crawler / `dpcrawl`")

### 2-Minute Read Summary

Dilshan built **DP Crawler (`dpcrawl`)** on the `dilshan` branch (`doc/R&D/Dilshan/`), a 346-file, 73,900-line TypeScript/Node.js 24 platform focused on **safety-first, cross-platform UI crawling and intelligent failure diagnosis**. Rather than relying on brittle AI-only exploration, DP Crawler uses a deterministic discovery and crawl engine paired with a two-level diagnosis architecture: **Level 1** performs deterministic root-cause classification from DOM, console, network, and screenshot evidence, while **Level 2** optionally enriches findings via an LLM without ever mutating the underlying `report.json` evidence.

A standout engineering quality in Dilshan's codebase is **verifiable architectural discipline**. His `src/brain/` and `src/model/` layers are strictly prohibited from importing platform drivers (`playwright`, `electron`, `flaui`), and this rule is continuously enforced by an automated boundary test (`tests/architecture/boundaries.test.ts`) alongside 37 other Vitest unit, integration, and safety test suites and 4 GitHub Actions CI workflows. Furthermore, Dilshan's documentation (`PROJECT_TECHNICAL_AUDIT_REPORT.md` and `POST_AUDIT_REMEDIATION_REPORT.md`) demonstrates mature self-review: he systematically eliminated Playwright coupling in favor of a custom raw CDP implementation for Web and Electron, resolved 20 P0 TypeScript errors down to zero, fixed flattened CDP session routing and `Fetch.requestPaused` interception, and prevented safety-blocked `fetch` errors from polluting reports as false positives.

Crucially, Dilshan practices rigorous **honesty in capability reporting**: his validation matrix marks Web Chromium, Electron 35 Renderer, macOS AppKit, and Java Swing as `PROVEN`, while explicitly flagging Windows Desktop UIA, WebView2, and Java Access Bridge (.NET 8 helpers in `native/windows-worker/`) as `UNPROVEN` until verified on a live Windows runner. His main coaching priorities are executing that live Windows validation for SPIL's Windows/ERP ecosystem, fixing minor hygiene items (like `QA_Capabilities_RnD.md.md`), and adopting smaller PRs.

### Capability Assessment

- **Core Strengths:** Outstanding software engineering hygiene—enforced architectural boundaries, thorough technical self-audits, root-cause debugging of low-level CDP edge cases, CI/CD setup, and zero-hype reporting of proven vs. unproven platforms.
- **Technical Depth:** High. Deep command of TypeScript, raw CDP protocol mechanics, Electron/V8 diagnostics, safety gating (default-deny controls, cross-origin/mutating-GET guards), and React dashboards.
- **Areas for Growth / Coaching:** Prioritize live Windows testing of the `.NET 8` Windows UIA and WebView2 adapters on an approved Windows runner; avoid single-commit bulk drops.
- **Best-Fit Role in SPIL QA Agent:** Lead contributor for **Deterministic Crawling & State Exploration, Two-Level Failure Diagnosis, Architecture/Boundary Testing, and Web/Electron CDP Adapters**.

---

## 4. Senilka — Branch `origin/senilka` ("QA Bot")

### 2-Minute Read Summary

Senilka developed **QA Bot** on the `senilka` branch (`R&D/Senilka/`), a modular, **Windows-first and CLI-first** AI-assisted automation and UI testing platform comprising 142 files and over 36,000 lines of Python and React/TypeScript code. Designed specifically for Windows 10/11 PowerShell workflows, QA Bot avoids Playwright and Selenium in favor of a direct WebSocket CDP browser engine (headed by default so engineers can watch execution live) alongside a dual-backend **Windows Desktop Automation** engine supporting both UI Automation (`uia`) and Win32 (`win32`) via `pywinauto`.

Senilka's implementation shines in practical Windows usability and integration readiness. Rather than hardcoding application paths, his SDK dynamically resolves installed Windows desktop and UWP/Store apps using `PATH` lookups, PowerShell `Get-StartApps`, and `explorer.exe shell:AppsFolder`, and uses Win32 `SendInput` (`KEYEVENTF_UNICODE`) for reliable text entry. When semantic UIA controls are unavailable, a **Hybrid Engine Router** cleanly cascades from `CDP_BROWSER` → `WINDOWS_DESKTOP` → `VISION_FALLBACK` (Tesseract OCR and window-bounded guarded coordinates), logging every routing decision. Beyond CLI (`qa-bot`) and a React/Recharts analytics dashboard, Senilka delivered SQLite run history, semantic workflow recording and replay, a typed **Python SDK (`QABotClient`)**, an official **Python MCP Server (`qa-bot-mcp`)**, and 24 `pytest` test files—while cleanly separating implemented Phases 1–9 from future proposals (like change-aware regression and API contracts) in `QA_Bot_Enhanced_RnD_Proposal.md`.

For next-step coaching, Senilka should relocate his directory from root `R&D/Senilka/` to `doc/R&D/Senilka/` to match team repo conventions, break future work into smaller PRs, and adopt the stronger secret-redaction and independent blind-verification patterns demonstrated by Atheek and Ackaash.

### Capability Assessment

- **Core Strengths:** Pragmatic Windows desktop engineering (UIA + Win32 + UWP/Start Menu discovery + Unicode `SendInput`), clean developer ergonomics (CLI, typed Python SDK, MCP server), and clear distinction between shipped code and future R&D proposals.
- **Technical Depth:** High. Solid Python architecture (`Click`, `Pydantic`, `FastAPI`, `SQLite`, `pywinauto`, `websocket-client`, `mcp`), React/Recharts frontend, and comprehensive 24-file `pytest` suite.
- **Areas for Growth / Coaching:** Follow repository folder conventions (`doc/R&D/`), adopt smaller PR commits, and strengthen cryptographic evidence hashing, secret redaction, and independent result verification.
- **Best-Fit Role in SPIL QA Agent:** Lead contributor for **Windows Native Desktop & ERP UIA/Win32 Automation, Hybrid Engine Routing, Python SDK, and MCP Server Integration**.
