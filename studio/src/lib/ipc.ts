export type TauriInternals = {
  invoke: <T>(cmd: string, args?: Record<string, unknown>) => Promise<T>;
};

export function hasTauriBridge(): boolean {
  const internals = (window as unknown as { __TAURI_INTERNALS__?: TauriInternals })
    .__TAURI_INTERNALS__;
  return Boolean(internals && typeof internals.invoke === 'function');
}

export async function invokeIpc<T>(
  cmd: string,
  args: Record<string, unknown> = {}
): Promise<T> {
  const internals = (window as unknown as { __TAURI_INTERNALS__?: TauriInternals })
    .__TAURI_INTERNALS__;
  if (!internals || typeof internals.invoke !== 'function') {
    throw new Error('Tauri IPC bridge unavailable outside QA Forge Studio desktop shell');
  }
  return internals.invoke<T>(cmd, args);
}

export async function listenIpc<T>(event: string, handler: (payload: T) => void): Promise<() => void> {
  const bridge = (window as unknown as {
    __TAURI__?: { event: { listen: <U>(name: string, callback: (event: { payload: U }) => void) => Promise<() => void> } };
  }).__TAURI__;
  if (!bridge) return () => {};
  return bridge.event.listen<T>(event, ({ payload }) => handler(payload));
}

export type NavViewId =
  | 'workspace'
  | 'overview'
  | 'gitops-diff'
  | 'qa-lab'
  | 'defects'
  | 'code-quality'
  | 'repo-library'
  | 'agents-skills'
  | 'harness'
  | 'settings';

export interface OverviewTelemetry {
  defects_total: number;
  defects_open: number;
  defects_critical_high: number;
  verified_rules: number;
  total_rules: number;
  skills_count: number;
  specialists_count: number;
  mcp_tools_count: number;
  snapshots_count: number;
  defects_by_severity: { severity: string; count: number }[];
  defects_by_source: { source: string; count: number }[];
  guardrails: {
    zero_forbidden_deps: boolean;
    loopback_only_probes: boolean;
    cloud_egress_enabled: boolean;
    dpapi_secret_vault: boolean;
    human_approval_required: boolean;
  };
}

export interface FunctionDiffEntry {
  rel_path: string;
  name: string;
  kind: string;
  change_kind: string;
  signature_before?: string | null;
  signature_after?: string | null;
  visibility_before?: string | null;
  visibility_after?: string | null;
  lines_delta: number;
  complexity_before?: number | null;
  complexity_after?: number | null;
  complexity_delta: number;
  renamed_from?: string | null;
}

export interface FunctionDiffReport {
  base_rev: string;
  head_rev: string;
  base_oid: string;
  head_oid: string;
  files_inspected: number;
  truncated?: boolean;
  changed_paths: string[];
  functions: FunctionDiffEntry[];
  added_count: number;
  removed_count: number;
  signature_changed_count: number;
  body_modified_count: number;
  renamed_count: number;
  skipped_files?: string[];
  buttons?: {
    files_compared: number;
    changes: { change: string; before: ButtonLocation | null; after: ButtonLocation | null }[];
    coverage_gaps: string[];
  };
}

interface ButtonLocation {
  path: string;
  line: number;
  name: string;
}

export interface ImpactedQaPlan {
  impacted_files: string[];
  impacted_symbols: string[];
  impacted_controls: string[];
  recommended_checks: string[];
  rationale: string[];
}

export interface CommitGraphNode {
  oid: string;
  parents: string[];
  refs: string[];
  author: string;
  authored_at: string;
  subject: string;
}

export interface CommitPatchResult {
  oid: string;
  patch: string;
  truncated: boolean;
}

export interface GitOpsDiffBundle {
  diff: FunctionDiffReport;
  impact: ImpactedQaPlan;
  blast_radius?: BlastRadiusReport | null;
  blast_error?: string | null;
  pr_verdict: string;
  pr_summary_markdown: string;
  missing_companions: { path: string; coupling_pct: number; together_count: number }[];
  commits: { oid: string; author: string; authored_at: string; subject: string; side: 'base' | 'head'; files: Record<string, [number, number]> }[];
  history_error: string | null;
  patch: string;
  patch_truncated: boolean;
  patch_error: string | null;
}

export interface ImpactFinding {
  label: string;
  commit: string;
  path: string | null;
  source: string;
  via: string | null;
  provenance: 'observed' | 'inferred' | 'unknown';
}

export interface BlastRadiusReport {
  base_commit: string;
  head_commit: string;
  base_graph_revision: string;
  head_graph_revision: string;
  l1_code: ImpactFinding[];
  l2_dependencies: ImpactFinding[];
  l3_system: ImpactFinding[];
  l4_business: ImpactFinding[];
  l5_tests: { case_id: string; commit: string; disposition: string; reason: string }[];
  unknowns: { path: string | null; reason: string; critical: boolean }[];
  decision: 'no_changes' | 'focused' | 'broaden_regression' | 'unable_to_verify';
  unable_to_verify: boolean;
}

export interface TrajectoryReport {
  total_commits: number;
  fixup_or_revert_commits: number;
  churn_ratio_bps: number;
  risk_level: string;
  hotspot_files: { path: string; commits: number; lines_churned: number }[];
  cross_author_files: string[];
  large_commits: { oid: string; subject: string; lines: number; files: number }[];
}

export interface DefectItem {
  id: string;
  fingerprint: string;
  app_name: string;
  branch: string;
  commit_sha: string;
  tested_date: string;
  tested_by: string;
  assigned_to: string;
  agent_source: string;
  severity: 'critical' | 'high' | 'medium' | 'low';
  status: string;
  title: string;
  expected: string;
  actual: string;
  repro_steps: string[];
  code_suggestion: string;
  file_ref: string | null;
  evidence_paths: string[];
  recurrence_count: number;
  first_seen_ms: number;
  last_seen_ms: number;
  sent_teams_at: number | null;
}

export interface BugSheetExport {
  markdown: string;
  csv: string;
  html: string;
  saved_html_path: string;
  saved_md_path: string;
  saved_csv_path: string;
}

export interface SpecialistItem {
  id: string;
  name: string;
  role: string;
  description: string;
  default_skills: string[];
  allowed_tools: string[];
  risk_tier: string;
  enabled: boolean;
  created_by: string;
}

export interface SkillItem {
  name: string;
  category: string;
  description: string;
  body?: string;
  source?: string;
}

export interface McpToolCatalogItem {
  name: string;
  group: string;
  scopes: string[];
  risk_tier: string;
  requires_approval: boolean;
  senior_project_exclusive: boolean;
  description: string;
}

export interface RepoSnapshotMeta {
  snapshot_id: string;
  repo_id: string;
  branch: string;
  commit_oid: string;
  files_count: number;
  docs_count: number;
  symbols_count: number;
  commits_count: number;
  created_ms: number;
}

export interface RepoLibraryQueryResponse {
  question: string;
  summary: string;
  citations: {
    kind: string;
    path: string;
    title: string;
    snippet: string;
    line_hint?: number | null;
  }[];
}

export interface BranchDeltaResponse {
  from_branch: string;
  to_branch: string;
  added_files: string[];
  modified_files: string[];
  deleted_files: string[];
  markdown_docs_changed: string[];
  symbol_deltas: string[];
}

export interface ConnectorInfo {
  id: string;
  name: string;
  kind: 'ms_teams_webhook' | 'generic_webhook' | 'n8n_webhook';
  enabled: boolean;
  has_secret: boolean;
  last_sent_ms: number | null;
}

export interface NotifyPreviewTicket {
  token: string;
  connector_id: string;
  connector_name: string;
  destination_origin: string;
  payload_preview_json: string;
  expires_in_secs: number;
}
