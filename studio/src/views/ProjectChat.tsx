import { splitTestLogin, type TestLogin } from '@/lib/testLogin';
import { useEffect, useRef, useState, type FormEvent } from 'react';
import { createPortal } from 'react-dom';
import { runtimeVerdict } from '@/lib/runtimeVerdict';
import { ArrowUp, ChevronDown, FolderOpen, GitBranch, GitCompareArrows, Plus, Square } from 'lucide-react';
import { Button, Input, Label, Textarea } from '@/components/ui/primitives';
import { StatusBadge } from '@/components/ui/StatusBadge';
import { buildLiveTimeline, presentRunOutcome, progressPercentage, reconcileProgress, resolveCancellationOutcome } from '@/lib/chatPresentation';
import { InlineMarkdown, MarkdownContent } from '@/components/MarkdownContent';
import { invokeIpc, listenIpc, type GitOpsDiffBundle } from '@/lib/ipc';
import type { ProjectHealthReport, ProjectSessionSnapshot } from '@/components/ProjectStartupPanel';
import type { CodeWorkspace } from '@/lib/workspace';
import { ReportKnowledgePanel, type ReportHit } from './ReportKnowledgePanel';
import { Dialog } from 'radix-ui';
import { ConversationSidebar } from './ConversationSidebar';
import { ConfirmAction, modalBackdrop, modalSurface } from '@/components/ui/ConfirmAction';
import { reportSearchMode, reportSearchStrategy } from '@/lib/report-retrieval';
import type { BugDraft } from './DefectsView';

type Case = { id: string; title: string; status: string; expected: string; observed: string };
type Run = { cases: Case[]; directory: string; screenshot: string | null; qa: string };
type Focus = { name: string; path: string; line?: number };
type Observation = { path: string; line: number; detail: string };
type SourceDetail = Focus & { start_line: number; end_line: number; signature: string; excerpt?: string; summary: string; behavior: Observation[]; calls: Observation[]; test_drafts: string[] };
type Explanation = { summary: string; functions: SourceDetail[] };
type QualityFinding = { id: string; rule: string; severity: string; path: string; lines: [number, number]; symbolId: string; impact: string; suggestedFix: string; regressionTest: string; status: string };
type Quality = { files_scanned: number; total_functions: number; parse_error_files: number; parse_error_paths: string[];
  high_complexity: { name: string; path: string; start_line: number; cyclomatic_complexity: number }[];
  boundary_violations: { rule: string; from_path: string; detail: string }[];
  review?: { snapshot: string; findings: QualityFinding[]; design_risks: QualityFinding[]; gaps: { kind: string; detail: string }[]; llm_status: string } | null };
type RuntimeCheck = { title: string; status: string; detail: string; cleanup: boolean; kind?: string | null };
type WorkflowStep = { title: string; tool: string | null; status: string; summary: string; artifacts: string[]; checks?: RuntimeCheck[] };
type GraphDecl = { name: string; path: string; line: number };
type BlastRadius = {
  seed_targets?: string[];
  connected_files?: { path: string; hop: number; reason: string }[];
  connected_routes?: { name: string; path: string; reason: string }[];
  connected_operations?: { name: string; path: string; reason: string }[];
  ba_rules?: string[];
};
type GraphSummary = {
  areas: number; files: number; symbols: number; call_sites: number;
  routes?: GraphDecl[]; mcp_tools?: GraphDecl[]; buttons?: GraphDecl[]; forms?: GraphDecl[];
  traced_paths?: string[];
  blast_radius?: BlastRadius;
  routing_intent?: string; routing_rationale?: string;
  run_ui?: boolean; run_backend_mcp?: boolean; scan_backend_logs?: boolean;
};
type BackendIncident = { fingerprint: string; framework: string; severity: string; count: number; exception_type?: string | null; sample_message: string };
type BackendLogsSummary = {
  scanned_files: string[]; total_events: number; warnings: number; http_4xx: number; http_5xx: number;
  panics: number; tracebacks: number; expected_rejections: number; unexpected_errors: number;
  incident_groups?: BackendIncident[];
};
type NetworkLabSummary = {
  total_requests: number; failed_requests: number; http_4xx: number; http_5xx: number;
  requests?: { url: string | null; method?: string | null; status: number; duration_ms?: number | null; ttfb_ms?: number | null; resource_type?: string; request_id?: string | null; error?: string; failed?: boolean }[];
  timings?: { url: string; method: string; transport: string; count: number; min_ms: number; median_ms: number; max_ms: number; p95_ms: number | null }[];
  ipc_probes?: { operation: string; round_trip_ms: number; application_success?: boolean | null; timed_out: boolean }[];
};
type ConsoleIssuesSummary = {
  errors: number; warnings: number; exceptions: number;
  items?: { level: string; source: string; message: string }[];
};
type Workflow = {
  run_id?: string;
  verdict?: string;
  planner: string; directory: string; page: Run | null; code: SourceDetail[] | null; screenshot: string | null;
  captures: [string, string][];
  draft_cases: { id: string; title: string; expected: string; evidence: string; steps: string[] }[] | null;
  graph_summary?: GraphSummary | null;
  backend_logs?: BackendLogsSummary | null;
  network_lab?: NetworkLabSummary | null;
  console_issues?: ConsoleIssuesSummary | null;
  steps: WorkflowStep[];
};
type GitRange = { base: string; head: string };
type SourceReference = { revision: string; path: string; symbol: string; first_line: number; last_line: number };
type GitReply = { text: string; ranges: GitRange[]; evidence: SourceReference[] };
type ExecutionSettings = { web: { url?: string; status?: number; text?: string; inspect_buttons?: boolean; engine?: "react"; allow_writes?: boolean } | null; base: string; head: string };
type Reply = { text: string; findings?: string[]; run?: Run; code?: SourceDetail[]; workflow?: Workflow; workflowRequest?: string; reports?: ReportHit[]; commitReport?: string; images?: [string, string][]; git?: Omit<GitReply, 'text'>; compose?: string; execution?: ExecutionSettings; localEvidence?: boolean };
type ChatIntent = 'greeting' | 'conversation' | 'project' | 'source_analysis' | 'report' | 'report_draft' | 'execution' | 'git' | 'git_follow_up';
type RunEvent =
  | { sequence: number; kind: 'phase'; label: string }
  | { sequence: number; kind: 'tool_started'; tool: string }
  | { sequence: number; kind: 'tool_finished'; call: number; outcome: 'completed' | 'invalid_arguments' | 'error' | 'cancelled'; duration_ms: number }
  | { sequence: number; kind: 'finished'; cancelled: boolean };
type Progress = {
  awaiting_login?: boolean;
  saved_login_available?: boolean;
  account_setup?: string | null;
  revision: number;
  elapsed_ms?: number;
  cancelled?: boolean;
  workspace_id?: string | null;
  turn_sequence?: number | null;
  plan?: string[];
  phases: string[]; files_done: number | null; files_total: number | null;
  model_requests: number; usage_reports: number; input_tokens: number; output_tokens: number;
  reasoning_tokens?: number;
  events?: RunEvent[];
  message_preview?: string | null;
};
type Turn = { id: number; request: string; reply?: Reply; progress?: Progress };
type ActiveRun = { turn: number; id?: number; stopRequested: boolean; stopError?: string; stop?: Promise<void> };
type SavedChat = { id: string; title?: string; pinned?: boolean; updated_ms?: number; turns: Turn[] };
type PreparedTurn = { sequence: number; title: string; provider_scope: string; route: ChatIntent; execute: boolean; history: { prompt: string; verdict: string; response: string; blocker?: string | null; focus: Focus[] }[]; follow_up: Reply | null; resolved?: { execute: boolean; objective?: string; execution?: ExecutionSettings } };

function savedChats(key: string): SavedChat[] {
  try {
    const value: unknown = JSON.parse(localStorage.getItem(key) ?? '[]');
    return Array.isArray(value) ? value.filter(chat => typeof chat?.id === 'string' && Array.isArray(chat.turns)).slice(0, 8) : [];
  } catch {
    return [];
  }
}

function GitEvidence({ workspaceId, ranges, evidence, findings }: { workspaceId: string; ranges: GitRange[]; evidence: SourceReference[]; findings?: string[] }) {
  const [source, setSource] = useState<SourceReference>();
  const [preview, setPreview] = useState('');
  const dialog = useRef<HTMLDialogElement>(null);
  const request = useRef(0);
  async function open(reference: SourceReference) {
    const ticket = ++request.current;
    setSource(reference);
    setPreview('Loading source at the recorded revision…');
    dialog.current?.showModal();
    try {
      const text = await invokeIpc<string>('ipc_preview_git_chat_source', { id: workspaceId, source: reference });
      if (ticket === request.current) setPreview(text);
    } catch (error) {
      if (ticket === request.current) setPreview(String(error));
    }
  }
  return <details className="group rounded-lg border border-border bg-background" data-testid="git-chat-evidence">
    <summary className="flex min-h-10 cursor-pointer list-none items-center gap-2 rounded-lg px-3 py-2 font-medium hover:bg-muted/50 focus-visible:outline focus-visible:outline-2 focus-visible:-outline-offset-2 [&::-webkit-details-marker]:hidden">
      <GitCompareArrows aria-hidden="true" className="size-4 shrink-0 text-muted-foreground" />
      Git evidence
      <ChevronDown aria-hidden="true" className="ml-auto size-4 shrink-0 text-muted-foreground motion-safe:transition-transform group-open:rotate-180" />
    </summary>
    <div className="space-y-3 border-t border-border px-3 py-3">
      <ul aria-label="Compared revisions" className="flex flex-wrap gap-x-4 gap-y-1 text-xs text-muted-foreground">
        {ranges.map(({ base, head }) => <li key={`${base}:${head}`} className="font-mono" title={`${base} → ${head}`}>
          {base.slice(0, 8)} → {head.slice(0, 8)}
        </li>)}
      </ul>
      {!!evidence.length && <ul aria-label="Changed source" className="divide-y divide-border">
        {evidence.map((reference, index) => <li key={index}>
          <button type="button" className="block w-full rounded py-2 text-left hover:bg-muted/50 focus-visible:outline" onClick={() => void open(reference)}>
            <span className="block break-words font-medium">{reference.symbol}</span>
            <span className="block break-all text-xs text-muted-foreground">{reference.path}:{reference.first_line} · {reference.revision.slice(0, 8)}</span>
          </button>
        </li>)}
      </ul>}
      {!!findings?.length && <ul aria-label="Comparison findings" className="list-disc space-y-1 pl-5">
        {findings.map((finding, index) => <li key={index}><InlineMarkdown text={finding} /></li>)}
      </ul>}
    </div>
    <dialog aria-label="Source at the compared revision" ref={dialog} onClose={() => { request.current++; setSource(undefined); }} className="m-auto max-h-[85dvh] w-[min(90vw,56rem)] overflow-auto rounded-lg border border-border bg-card p-4 text-foreground backdrop:bg-black/70">
      <div className="flex items-center justify-between gap-3">
        <h2 className="break-all text-sm font-semibold">{source?.path} · {source?.revision.slice(0, 8)}</h2>
        <form method="dialog"><Button size="sm" variant="outline">Close source</Button></form>
      </div>
      {source && <pre className="mt-3 overflow-x-auto rounded bg-muted p-3 text-xs leading-relaxed"><code>{preview}</code></pre>}
    </dialog>
  </details>;
}

function PrivateLoginPrompt({ runId, workspaceId, sequence, savedLoginAvailable, stop }: {
  runId: number; workspaceId: string; sequence: number; savedLoginAvailable?: boolean; stop: () => void;
}) {
  const [sending, setSending] = useState(false);
  const [error, setError] = useState('');
  async function resume(testLogin?: string[]) {
    if (sending) return;
    setSending(true);
    setError('');
    try {
      await invokeIpc<void>('ipc_answer_qa_login', { runId, workspaceId, sequence, testLogin });
    } catch (failure) {
      setError(typeof failure === 'string' ? failure : 'Could not resume the private login.');
      setSending(false);
    }
  }
  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (sending) return;
    const fields = new FormData(event.currentTarget);
    event.currentTarget.reset();
    void resume([String(fields.get('account')).trim(), String(fields.get('secret'))]);
  }
  return <form onSubmit={submit} className="space-y-3 rounded-xl border border-border bg-card p-3 text-sm">
    <p role="status" className="font-medium">The app is asking you to sign in</p>
    <p className="text-xs text-muted-foreground">{savedLoginAvailable
      ? 'Use your saved web test login or enter new credentials to replace it.'
      : 'Enter a test account to continue. Studio can remember web test logins for this page.'}</p>
    <div className="grid gap-3 sm:grid-cols-2">
      <label className="space-y-1 text-xs">Test username<Input name="account" required maxLength={256} autoComplete="off" disabled={sending} /></label>
      <label className="space-y-1 text-xs">Test password<Input name="secret" type="password" required maxLength={512} autoComplete="new-password" disabled={sending} /></label>
    </div>
    {error && <p role="alert" className="text-xs text-destructive">{error}</p>}
    <div className="flex justify-end gap-2">
      <Button type="button" size="sm" variant="outline" onClick={stop}>Stop</Button>
      {savedLoginAvailable && <Button type="button" size="sm" variant="outline" disabled={sending} onClick={() => void resume()}>Use saved login</Button>}
      <Button type="submit" size="sm" disabled={sending}>{sending ? 'Resuming…' : 'Continue test'}</Button>
    </div>
  </form>;
}

function EvidenceImage({ src, label }: { src: string; label: string }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [expanded, setExpanded] = useState(false);
  return <>
    <button className="block aspect-video max-h-80 w-full cursor-zoom-in overflow-hidden rounded border border-border bg-background focus-visible:outline" type="button" aria-label={`Enlarge ${label}`} onClick={() => { dialog.current?.showModal(); setExpanded(true); }}>
      <img loading="lazy" className="h-full w-full object-contain" alt={label} src={src} />
    </button>
    <dialog ref={dialog} onClose={() => setExpanded(false)} className="m-auto max-h-[90dvh] max-w-[94vw] overflow-auto rounded-md border border-border bg-card p-4 text-foreground backdrop:bg-black/70">
      <form method="dialog" className="mb-3 flex justify-end"><Button size="sm" variant="outline">Close screenshot</Button></form>
      {expanded && <img className="h-auto max-w-none" alt={label} src={src} />}
    </dialog>
  </>;
}

function tokenStatus(progress: Progress | undefined, active: boolean) {
  if (!progress?.model_requests) return active ? 'Local work · 0 model tokens so far' : 'Local work · 0 model tokens';
  if (!progress.usage_reports) return active ? 'Waiting for model token counts' : 'Model token counts unavailable';
  const suffix = progress.usage_reports < progress.model_requests ? ' · Some usage unreported' : '';
  const reasoning = progress.reasoning_tokens ? ` · ${progress.reasoning_tokens.toLocaleString()} reasoning` : '';
  return `${progress.input_tokens.toLocaleString()} input · ${progress.output_tokens.toLocaleString()} output${reasoning} tokens${suffix}`;
}

function ToolActivity({ events }: { events: RunEvent[] }) {
  const calls = events.filter(event => event.kind === 'tool_started');
  if (calls.length === 0) return null;
  return <ul className="mt-3 space-y-1 border-t border-border pt-2 font-mono">
    {calls.map(call => {
      const result = events.find(event => event.kind === 'tool_finished' && event.call === call.sequence);
      return <li key={call.sequence} className={result?.kind === 'tool_finished' && result.outcome !== 'completed' ? 'text-foreground' : undefined}>
        {call.tool} {result?.kind === 'tool_finished' && <span>· {result.outcome.replaceAll('_', ' ')} · {result.duration_ms} ms</span>}
      </li>;
    })}
  </ul>;
}

function workflowVerdict(workflow: Workflow) {
  const runtime = workflow.steps.find(step => step.tool === 'project_replay_erp' || step.tool === 'project_run_universal_qa');
  const outcome = presentRunOutcome({ workflow });
  if (outcome.contradictoryEvidence) {
    return `Conflicting verification results. ${outcome.reason}`;
  }
  if (workflow.verdict && workflow.verdict !== 'Passed' && (!runtime || runtime.status === 'passed')) {
    return `**${workflow.verdict}**\n${outcome.reason === workflow.verdict ? 'See recorded checks and evidence.' : outcome.reason}`;
  }
  if (runtime) return runtimeVerdict(runtime);
  const results = workflow.steps.flatMap<{ status: string }>(step => step.checks?.filter(check => !check.cleanup || check.status !== 'passed') ?? [step]);
  const failed = results.filter(check => check.status === 'failed').length;
  const passed = results.filter(check => check.status === 'passed').length;
  const errors = results.filter(check => check.status === 'error').length;
  const blocked = results.filter(check => check.status === 'blocked').length;
  const incomplete = results.filter(check => ['incomplete', 'inconclusive'].includes(check.status)).length;
  const cancelled = results.some(check => check.status === 'cancelled');
  const summary = [cancelled && 'Cancelled', failed && `${failed} failed`, errors && `${errors} errors`, blocked && `${blocked} blocked`, incomplete && `${incomplete} inconclusive`, passed && `${passed} passed`].filter(Boolean).join(' · ');
  return summary || 'Analysis complete';
}

function isTestAccountQuestion(prompt: string) {
  return /\bforge-qa-admin\b/i.test(prompt)
    && /\b(password|user\s?name|credentials)\b/i.test(prompt)
    && !/^(?:(?:please|can you|could you)\s+)*(?:run|test|verify|check|sign in|log in|use)\b/i.test(prompt);
}

function WorkflowResult({ workflow }: { workflow: Workflow }) {
  const [copyStatus, setCopyStatus] = useState('');
  const checks = workflow.steps.flatMap(step => step.checks ?? []).filter(check => !check.cleanup || check.status !== 'passed');
  const visibleChecks = [...checks.filter(check => check.status !== 'passed'), ...checks.filter(check => check.status === 'passed')];
  const unresolved = workflow.steps.filter(step => !step.checks?.length && ['failed', 'error', 'blocked', 'incomplete', 'inconclusive', 'cancelled'].includes(step.status));
  const directory = workflow.directory.replace(/^\\\\\?\\/, '');
  const screenshotCount = workflow.captures.length + Number(!!workflow.screenshot);
  const replays = workflow.steps.filter(step => step.tool === 'approved_web_replay');
  const evidence = workflow.draft_cases?.length ? 'QA.md, test-cases.json, mcp-evidence.json' : 'QA.md, mcp-evidence.json';
  const hasTechnicalDetails = Boolean(
    workflow.steps.length
    || workflow.graph_summary
    || workflow.backend_logs
    || workflow.network_lab
    || workflow.console_issues
  );

  return <section className="min-w-0 space-y-3" data-testid="project-chat-workflow" aria-label="QA results">
    {visibleChecks.length > 0 && <details className="rounded-lg border border-border bg-background/60 p-3">
      <summary className="cursor-pointer font-medium">Checks ({visibleChecks.length})</summary>
      <ul className="mt-2 divide-y divide-border" aria-label="Executed checks">
      {visibleChecks.map(check => <li key={check.title} className="py-2 first:pt-0 last:pb-0">
        <div className="flex items-start justify-between gap-3">
          <strong className="font-medium">{check.title}</strong>
          {check.status === 'observed' ? <span className="text-xs text-muted-foreground">Observed</span> : <StatusBadge status={check.status} />}
        </div>
        {check.status !== 'passed' && <p className="mt-1 text-muted-foreground">{check.detail}</p>}
      </li>)}
      </ul>
    </details>}
    {unresolved.map(step => <p key={step.title} className="text-xs text-muted-foreground"><strong>{step.title}</strong> · {step.summary}</p>)}
    {screenshotCount > 0 && <details className="rounded-lg border border-border bg-background/60 p-3">
      <summary className="cursor-pointer font-medium">Evidence · Screenshots ({screenshotCount})</summary>
      <div className="mt-3 space-y-3">
        {workflow.screenshot && <EvidenceImage label="Approved synthetic replay" src={workflow.screenshot} />}
        {workflow.captures.map(([label, src]) => <figure key={label} className="space-y-1">
          <figcaption className="text-sm capitalize">{label}</figcaption>
          <EvidenceImage label={`Application screen captured during ${label}`} src={src} />
        </figure>)}
      </div>
    </details>}
    {!!workflow.draft_cases?.length && <details className="rounded-lg border border-border bg-background/60 p-3">
      <summary className="cursor-pointer font-medium">Evidence · Draft test cases ({workflow.draft_cases.length})</summary>
      <ul className="mt-2 space-y-3">{workflow.draft_cases.map(test => <li key={test.id}>
        <strong>{test.id} {test.title}</strong>
        <p>{test.expected}</p>
        <ol className="list-decimal pl-5">{test.steps.map((step, index) => <li key={index}>{step}</li>)}</ol>
        <p className="text-xs text-muted-foreground">{test.evidence}</p>
      </li>)}</ul>
    </details>}
    {hasTechnicalDetails && <details className="rounded-lg border border-border bg-background/60 p-3" data-testid="technical-details">
      <summary className="cursor-pointer font-medium">Technical details</summary>
      <div className="mt-3 space-y-3 text-xs">
        <div>
          <p className="font-medium text-foreground">Plan and execution ({workflow.steps.length} steps · planner {workflow.planner})</p>
          {replays.length > 0 && <p>Synthetic fixture replays only · {replays.filter(step => step.status === 'passed').length} passed of {replays.length}</p>}
          <ol className="mt-2 space-y-2">
            {workflow.steps.map(step => <li key={step.title} className="rounded border border-border/70 p-2">
              <div className="flex flex-wrap items-center justify-between gap-2"><strong>{step.title}</strong>{step.status === 'completed' ? <span className="text-xs text-muted-foreground">Completed</span> : <StatusBadge status={step.status} />}</div>
              {step.summary && <p className="mt-1 whitespace-pre-line text-muted-foreground">{step.summary}</p>}
              {!!step.checks?.length && <ul className="mt-1 list-disc space-y-1 pl-5">
                {step.checks.map(check => <li key={check.title}><strong>{check.title}</strong> · {check.detail}</li>)}
              </ul>}
              {step.tool && <code className="block mt-1 text-muted-foreground">MCP · {step.tool}</code>}
              {step.artifacts.map(path => <code key={path} className="block break-all text-muted-foreground">{path}</code>)}
            </li>)}
          </ol>
        </div>
        {workflow.graph_summary && <div className="space-y-1.5 border-t border-border pt-2">
          <p className="font-medium text-foreground">Graph and routing ({workflow.graph_summary.routes?.length ?? 0} routes · {workflow.graph_summary.mcp_tools?.length ?? 0} backend MCP tools)</p>
          {workflow.graph_summary.routing_rationale && <p className="text-muted-foreground">{workflow.graph_summary.routing_rationale}</p>}
          <p className="text-muted-foreground">
            {workflow.graph_summary.areas} areas · {workflow.graph_summary.files} files · {workflow.graph_summary.symbols} symbols · {workflow.graph_summary.call_sites} call sites
            {workflow.graph_summary.routing_intent ? ` · intent: ${workflow.graph_summary.routing_intent}` : ''}
          </p>
          {!!workflow.graph_summary.traced_paths?.length && <ul className="list-disc space-y-1 pl-5">
            {workflow.graph_summary.traced_paths.map((chain, i) => <li key={i}><code className="break-all">{chain}</code></li>)}
          </ul>}
          {workflow.graph_summary.blast_radius && (!!workflow.graph_summary.blast_radius.connected_routes?.length || !!workflow.graph_summary.blast_radius.connected_files?.length) && <div className="space-y-1 pt-1">
            <p className="font-medium">Blast radius ({workflow.graph_summary.blast_radius.connected_files?.length ?? 0} connected files · {workflow.graph_summary.blast_radius.connected_routes?.length ?? 0} UI routes)</p>
            {!!workflow.graph_summary.blast_radius.connected_routes?.length && <ul className="list-disc space-y-0.5 pl-5">
              {workflow.graph_summary.blast_radius.connected_routes.map((r, i) => <li key={i}><code>{r.name}</code> ({r.reason})</li>)}
            </ul>}
            {!!workflow.graph_summary.blast_radius.connected_files?.length && <ul className="list-disc space-y-0.5 pl-5">
              {workflow.graph_summary.blast_radius.connected_files.slice(0, 10).map((f, i) => <li key={i}><code>{f.path}</code> · hop {f.hop} ({f.reason})</li>)}
            </ul>}
            {!!workflow.graph_summary.blast_radius.ba_rules?.length && <ul className="list-disc space-y-0.5 pl-5 text-muted-foreground">
              {workflow.graph_summary.blast_radius.ba_rules.map((rule, i) => <li key={i}>{rule}</li>)}
            </ul>}
          </div>}
        </div>}
        {workflow.backend_logs && <div className="space-y-1.5 border-t border-border pt-2">
          <p className="font-medium text-foreground">Backend logs ({workflow.backend_logs.total_events} events · {workflow.backend_logs.unexpected_errors} unexpected errors)</p>
          <p className="text-muted-foreground">
            Files: {workflow.backend_logs.scanned_files.join(', ') || 'none'} · Warnings: {workflow.backend_logs.warnings} · HTTP 5xx: {workflow.backend_logs.http_5xx} · Panics: {workflow.backend_logs.panics} · Expected rejections: {workflow.backend_logs.expected_rejections}
          </p>
          {!!workflow.backend_logs.incident_groups?.length && <ul className="list-disc space-y-1 pl-5">
            {workflow.backend_logs.incident_groups.map(group => <li key={group.fingerprint}>
              <strong>{group.severity}</strong> ({group.count}x) {group.exception_type ? `${group.exception_type}: ` : ''}{group.sample_message}
            </li>)}
          </ul>}
        </div>}
        {workflow.network_lab && <div className="space-y-1.5 border-t border-border pt-2">
          <p className="font-medium text-foreground">API performance ({workflow.network_lab.total_requests} responses · {workflow.network_lab.failed_requests} failures)</p>
          <p className="text-muted-foreground">HTTP 4xx: {workflow.network_lab.http_4xx} · HTTP 5xx: {workflow.network_lab.http_5xx}</p>
          {!!workflow.network_lab.timings?.length && <div className="overflow-x-auto">
            <table className="w-full text-left">
              <caption className="sr-only">Completed request timing summary</caption>
              <thead><tr><th scope="col">Operation</th><th scope="col">Samples</th><th scope="col">Median</th><th scope="col">Maximum</th></tr></thead>
              <tbody>{workflow.network_lab.timings.map(item => <tr key={`${item.transport} ${item.method} ${item.url}`} className="border-t border-border">
                <td className="max-w-72 break-all py-1 pr-3"><code>{item.method} {item.url}</code><span className="block text-muted-foreground">{item.transport.replaceAll('_', ' ')}</span></td>
                <td className="pr-3 tabular-nums">{item.count}</td>
                <td className="whitespace-nowrap pr-3 tabular-nums">{item.median_ms.toFixed(1)} ms</td>
                <td className="whitespace-nowrap tabular-nums">{item.max_ms.toFixed(1)} ms</td>
              </tr>)}</tbody>
            </table>
          </div>}
          {!!workflow.network_lab.requests?.length && <ul className="list-disc space-y-1 pl-5">
            {workflow.network_lab.requests.map((req, idx) => <li key={idx} className="break-all">
              <strong>{req.status || 'ERR'}</strong> {req.method} {req.url ?? 'Unknown request'}{req.duration_ms != null ? ` · ${req.duration_ms.toFixed(1)} ms` : ''}{req.ttfb_ms != null ? ` · first byte ${req.ttfb_ms.toFixed(1)} ms` : ''}{req.request_id ? ` · request ID ${req.request_id}` : ''}{req.error ? ` · ${req.error}` : ''}
            </li>)}
          </ul>}
          {!!workflow.network_lab.ipc_probes?.length && <ul className="list-disc space-y-1 pl-5" aria-label="Direct IPC comparisons">
            {workflow.network_lab.ipc_probes.map((probe, idx) => <li key={idx}>
              <code>{probe.operation}</code> · {probe.round_trip_ms.toFixed(1)} ms · {probe.timed_out ? 'Timed out' : probe.application_success === true ? 'Application success' : probe.application_success === false ? 'Application error' : 'Outcome unavailable'}
            </li>)}
          </ul>}
        </div>}
        {workflow.console_issues && <div className="space-y-1.5 border-t border-border pt-2">
          <p className="font-medium text-foreground">Browser console issues ({workflow.console_issues.errors} errors · {workflow.console_issues.warnings} warnings · {workflow.console_issues.exceptions} exceptions)</p>
          {!!workflow.console_issues.items?.length && <ul className="list-disc space-y-1 pl-5">
            {workflow.console_issues.items.map((item, idx) => <li key={idx}><strong>[{item.level}]</strong> ({item.source}) {item.message}</li>)}
          </ul>}
        </div>}
      </div>
    </details>}
    <div className="flex flex-wrap items-center justify-between gap-2 border-t border-border pt-3">
      <details className="min-w-0 flex-1">
        <summary className="cursor-pointer font-medium">Saved report files</summary>
        <p className="mt-2 text-xs text-muted-foreground">{evidence}</p>
        <code className="block break-all text-xs text-muted-foreground">{directory}</code>
      </details>
      <Button variant="outline" size="sm" onClick={() => void navigator.clipboard.writeText(directory).then(() => setCopyStatus('Copied'), () => setCopyStatus('Copy failed'))}>Copy report folder</Button>
      <span role="status" className="text-xs text-muted-foreground">{copyStatus}</span>
    </div>
  </section>;
}

function detectedDesktopExecutables(reason: string | null | undefined): string[] {
  if (!reason) return [];
  const match = reason.match(/\(detected:\s*([^)]+)\)/i);
  if (!match) return [];
  return match[1]
    .split(',')
    .map((item) => item.trim())
    .filter((item) => item.length > 0 && item.toLowerCase().endsWith('.exe'));
}

function isRunningCheckQuestion(prompt: string): boolean {
  const normalized = prompt.trim();
  return /\b(app|project|server|frontend|backend|site|service)\b.*\b(runn?ing|up|alive|started|ready|reachable|listening|available)\b|\b(is|check|verify)\b.*\b(app|project|server|frontend|backend)\b.*\b(runn?ing|up|started|working)\b/i.test(normalized);
}

export function ProjectChat({ workspace, opening, openFolder, openFiles, importRepository, drawerOpen = false, onSelectConversation, onCreateBug, mission, startupSession, onOpenStartupPanel, onStopStartup }: {
  workspace?: CodeWorkspace; opening: boolean; openFolder: () => void; openFiles: () => void;
  importRepository?: (url: string) => Promise<CodeWorkspace>;
  drawerOpen?: boolean;
  onSelectConversation?: () => void;
  onCreateBug?: (draft: BugDraft) => void;
  mission?: { prompt: string };
  startupSession?: ProjectSessionSnapshot | null;
  onOpenStartupPanel?: () => void;
  onStopStartup?: () => void;
}) {
  const [showImport, setShowImport] = useState(false);
  const [repoUrl, setRepoUrl] = useState('');
  const [importError, setImportError] = useState('');
  const historyKey = `qa-forge.project-chat.v1.${workspace?.id ?? 'general'}`;
  const [archive, setArchive] = useState(() => savedChats(historyKey));
  const [conversationId, setConversationId] = useState(() => archive[0]?.id ?? crypto.randomUUID());
  const [request, setRequest] = useState('');
  const pendingLogin = useRef<{ objective: string; login: TestLogin; expires: number } | null>(null);
  const [testAccounts, setTestAccounts] = useState<{ role: string; username: string; password: string }[]>([
    { role: '', username: '', password: '' },
  ]);
  const [clearAllOpen, setClearAllOpen] = useState(false);
  const [clearAllBusy, setClearAllBusy] = useState(false);
  const [clearAllError, setClearAllError] = useState('');
  useEffect(() => {
    pendingLogin.current = null;
  }, [conversationId, historyKey]);
  const [turns, setTurns] = useState<Turn[]>(() => archive[0]?.turns ?? []);
  const [busy, setBusy] = useState(false);
  const [stopping, setStopping] = useState(false);
  const [stopError, setStopError] = useState<string | null>(null);
  const [loadingHistory, setLoadingHistory] = useState(true);
  const [historyError, setHistoryError] = useState('');
  const [historyAction, setHistoryAction] = useState<{ mode: 'rename' | 'delete'; id: string }>();
  const [titleDraft, setTitleDraft] = useState('');
  const [actionError, setActionError] = useState('');
  const [inspecting, setInspecting] = useState(false);
  const [atLatest, setAtLatest] = useState(true);
  const [progress, setProgress] = useState<Progress>();
  const [connectionLost, setConnectionLost] = useState(false);
  const [stage, setStage] = useState('');
  const active = useRef<ActiveRun | null>(null);
  const nextTurn = useRef((turns.at(-1)?.id ?? -1) + 1);
  const recentSource = useRef<Focus[]>([]);
  const [url, setUrl] = useState('');
  const [phrase, setPhrase] = useState('');
  const [status, setStatus] = useState('200');
  const [base, setBase] = useState('HEAD~1');
  const [commitReportQuery, setCommitReportQuery] = useState('');
  const [head, setHead] = useState('HEAD');
  const [setup, setSetup] = useState(false);
  const [branches, setBranches] = useState<string[]>([]);
  const [sidebarHost, setSidebarHost] = useState<HTMLElement | null>(null);
  const logRef = useRef<HTMLDivElement>(null);
  const end = useRef<HTMLDivElement>(null);
  const followEnd = useRef(true);
  function syncScrollState() {
    const el = logRef.current;
    if (!el) return;
    const distanceFromBottom = el.scrollHeight - el.scrollTop - el.clientHeight;
    const nearBottom = distanceFromBottom <= 48;
    followEnd.current = nearBottom;
    setAtLatest(nearBottom);
  }
  useEffect(() => {
    const mobileHost = drawerOpen ? document.getElementById('forge-mobile-history') : null;
    setSidebarHost(mobileHost ?? document.getElementById('forge-sidebar-history'));
  }, [drawerOpen]);
  useEffect(() => {
    if (followEnd.current && logRef.current) {
      logRef.current.scrollTop = logRef.current.scrollHeight;
    }
  }, [turns, busy, progress?.message_preview]);
  useEffect(() => {
    syncScrollState();
    window.addEventListener('resize', syncScrollState);
    return () => window.removeEventListener('resize', syncScrollState);
  }, [turns.length]);
  useEffect(() => { if (mission) setRequest(mission.prompt); }, [mission]);
  useEffect(() => {
    let mounted = true;
    setLoadingHistory(true);
    void invokeIpc<SavedChat[]>('ipc_list_workspace_chats', {
      workspaceId: workspace?.id, legacy: savedChats(historyKey),
    }).then(chats => {
      if (!mounted) return;
      try { localStorage.removeItem(historyKey); } catch { /* A later import is idempotent. */ }
      setArchive(chats);
      const last = chats[0];
      if (last) {
        setConversationId(last.id);
        setTurns(last.turns);
        nextTurn.current = (last.turns.at(-1)?.id ?? -1) + 1;
      }
    }).catch(error => {
      if (mounted) setHistoryError(String(error));
    }).finally(() => {
      if (mounted) setLoadingHistory(false);
    });
    return () => { mounted = false; };
  }, [historyKey, workspace?.id]);
  useEffect(() => {
    if (!setup || !workspace?.git) return;
    let active = true;
    void invokeIpc<string[]>('ipc_repo_lib_branches', { repoTarget: workspace.id })
      .then(items => { if (active) setBranches(items); })
      .catch(() => { if (active) setBranches([]); });
    return () => { active = false; };
  }, [setup, workspace?.git, workspace?.id]);
  const currentScopeRef = useRef({ workspaceId: workspace?.id ?? null, conversationId });
  currentScopeRef.current = { workspaceId: workspace?.id ?? null, conversationId };

  useEffect(() => {
    setAnalysisBanner(null);
    if (active.current) {
      active.current = null;
      setBusy(false);
      setStopping(false);
      setProgress(undefined);
    }
  }, [workspace?.id]);

  useEffect(() => () => {
    const job = active.current;
    if (!job) return;
    job.stopRequested = true;
    if (job.id !== undefined) {
      job.stop = invokeIpc<void>('ipc_stop_qa_request', { runId: job.id }).catch(() => {});
    }
  }, []);

  function displayChat(id: string, selected: Turn[]) {
    followEnd.current = true;
    setAtLatest(true);
    setConversationId(id);
    setTurns(selected);
    setRequest('');
    setProgress(undefined);
    setHistoryAction(undefined);
    setUrl('');
    setPhrase('');
    setStatus('200');
    setBase('HEAD~1');
    setHead('HEAD');
    setCommitReportQuery('');
    recentSource.current = [...selected].reverse().find(turn => turn.reply?.code?.length)
      ?.reply?.code?.slice(0, 3).map(fn => ({ path: fn.path, name: fn.name, line: fn.start_line })) ?? [];
    nextTurn.current = (selected.at(-1)?.id ?? -1) + 1;
  }

  async function switchChat(id?: string) {
    if (active.current || loadingHistory) return;
    setLoadingHistory(true);
    try {
      const args = { workspaceId: workspace?.id, conversationId: id ?? crypto.randomUUID() };
      if (id) {
        displayChat(id, await invokeIpc<Turn[]>('ipc_load_workspace_chat', args));
      } else {
        await invokeIpc<void>('ipc_create_workspace_chat', args);
        setArchive(previous => [{ id: args.conversationId, updated_ms: Date.now(), turns: [] }, ...previous]);
        displayChat(args.conversationId, []);
      }
      setHistoryError('');
    } catch (error) {
      setHistoryError(String(error));
    } finally {
      setLoadingHistory(false);
    }
  }

  async function manageChat(mode: 'rename' | 'pin' | 'delete', id: string) {
    const chat = archive.find(item => item.id === id);
    if (!chat || active.current || loadingHistory) return;
    if (mode !== 'pin') {
      setTitleDraft(chat.title ?? '');
      setActionError('');
      setHistoryAction({ mode, id });
      return;
    }
    setLoadingHistory(true);
    try {
      await invokeIpc<void>('ipc_pin_workspace_chat', { workspaceId: workspace?.id, conversationId: id, pinned: !chat.pinned });
      setArchive(previous => previous.map(item => item.id === id ? { ...item, pinned: !chat.pinned } : item));
      setHistoryError('');
    } catch (error) {
      setHistoryError(String(error));
    } finally {
      setLoadingHistory(false);
    }
  }

  async function changeHistory() {
    if (!historyAction || active.current || loadingHistory) return;
    setLoadingHistory(true);
    setActionError('');
    try {
      const args = { workspaceId: workspace?.id, conversationId: historyAction.id };
      if (historyAction.mode === 'rename') {
        const title = await invokeIpc<string>('ipc_rename_workspace_chat', { ...args, title: titleDraft.trim() });
        setArchive(previous => previous.map(chat => chat.id === historyAction.id ? { ...chat, title } : chat));
      } else {
        const chats = await invokeIpc<SavedChat[]>('ipc_delete_workspace_chat', args);
        setArchive(chats);
        if (historyAction.id === conversationId) displayChat(chats[0]?.id ?? crypto.randomUUID(), chats[0]?.turns ?? []);
      }
      setHistoryAction(undefined);
    } catch (error) {
      setActionError(String(error));
    } finally {
      setLoadingHistory(false);
    }
  }

  function stopRun() {
    const job = active.current;
    if (!job || job.stopRequested) return;
    job.stopRequested = true;
    setStopping(true);
    setStopError(null);
    if (job.id !== undefined) {
      job.stop = invokeIpc<void>('ipc_stop_qa_request', { runId: job.id }).catch((err) => {
        const msg = String(err);
        job.stopError = msg;
        if (active.current === job) {
          setStopError(msg);
          setStopping(false);
        }
      });
    }
  }

  async function run(event: FormEvent) {
    event.preventDefault();
    await submitRequest(request);
  }

  async function approveAndRunDesktopExe(exePath: string, requestText: string) {
    if (!workspace?.id || active.current || loadingHistory || historyAction) return;
    try {
      const loaded = await invokeIpc<Record<string, unknown>>('ipc_get_runtime_profile', { id: workspace.id });
      const nextProfile = {
        ...loaded,
        app_type: 'tauri',
        base_url: null,
        ready_url: null,
        build: null,
        api_checks: [],
        start: { command: exePath, args: [], cwd: '', timeout_secs: 60 },
      };
      await invokeIpc('ipc_save_runtime_profile', { id: workspace.id, profile: nextProfile });
      await submitRequest(requestText);
    } catch (reason) {
      setStopError(String(reason));
    }
  }

  async function submitRequest(rawPrompt: string, browserQa = false) {
    const { prompt, login, invalid } = splitTestLogin(rawPrompt);
    const validRows = testAccounts.filter(
      acc => acc.username.trim().length > 0 && acc.password.length > 0
    );
    const configuredAccounts = validRows.map((acc, idx) => ({
      role: acc.role.trim() || (validRows.length === 1 ? 'user' : `account_${idx + 1}`),
      username: acc.username.trim(),
      password: acc.password,
    }));
    const hasIncompleteRow = testAccounts.some(
      acc => Boolean(acc.username.trim()) !== Boolean(acc.password)
    );
    if (browserQa && (!workspace || invalid || login)) {
      setStopError('Browser QA requires an opened project and a goal without credentials.');
      return;
    }
    if (invalid || hasIncompleteRow || ((login || configuredAccounts.length > 0) && !workspace)) {
      pendingLogin.current = null;
      setSetup(true);
      setRequest('');
      setStopError('Open a test project and complete both username and password for each test account. Credentials are never saved as a message.');
      return;
    }
    if (active.current || loadingHistory || historyAction || !prompt) return;
    const pending = pendingLogin.current;
    pendingLogin.current = null;
    const firstAccount = configuredAccounts[0];
    const testLogin = login ?? (firstAccount ? [firstAccount.username, firstAccount.password] as TestLogin : pending && pending.objective === prompt && pending.expires > Date.now() ? pending.login : undefined);
    const runWorkspaceId = workspace?.id ?? null;
    const runConversationId = conversationId;
    const isCurrentScope = () =>
      currentScopeRef.current.workspaceId === runWorkspaceId
      && currentScopeRef.current.conversationId === runConversationId;
    const job: ActiveRun = { turn: nextTurn.current++, stopRequested: false };
    active.current = job;
    setRequest('');
    setBusy(true);
    setStopError(null);
    setStage('Retrieving conversation and QA evidence');
    setProgress(undefined);
    setTurns(previous => [...previous, { id: job.turn, request: prompt }]);
    let timer: ReturnType<typeof setInterval> | undefined;
    let unlisten: (() => void) | undefined;
    let finalProgress: Progress | undefined;
    let sequence: number | undefined;
    let savedTitle: string | undefined;
    let modelOnly = false;
    let terminal = false;
    let reply: Reply;
    try {
      const recentGit = [...turns].reverse().find(turn => turn.reply?.git?.ranges.length)?.reply?.git;
      const prepared = await invokeIpc<PreparedTurn>('ipc_begin_workspace_turn', {
        workspaceId: workspace?.id, conversationId, question: prompt, browserQa,
      });
      sequence = prepared.sequence;
      savedTitle = prepared.title;
      if (job.stopRequested) throw new Error('Request stopped.');
      const runId = await invokeIpc<number>('ipc_begin_qa_request', {
        conversationId: prepared.provider_scope,
        workspaceId: runWorkspaceId,
        sequence,
      });
      job.id = runId;
      if (job.stopRequested) {
        job.stop = invokeIpc<void>('ipc_stop_qa_request', { runId }).catch((err) => {
          const msg = String(err);
          job.stopError = msg;
          if (active.current === job) {
            setStopError(msg);
            setStopping(false);
          }
        });
        throw new Error('Request stopped.');
      }
      let polling = false;
      const applyProgress = (snapshot: Progress) => {
        if (
          active.current === job
          && isCurrentScope()
          && (!snapshot.workspace_id || snapshot.workspace_id === runWorkspaceId)
          && (snapshot.turn_sequence == null || snapshot.turn_sequence === sequence)
        ) {
          setConnectionLost(false);
          setProgress((prev) => reconcileProgress(prev, snapshot, terminal) as Progress | undefined);
        }
      };
      unlisten = await listenIpc<{ run_id: number; snapshot: Progress }>('qa-run-progress', update => {
        if (update.run_id === runId) applyProgress(update.snapshot);
      }).catch(() => undefined);
      timer = setInterval(async () => {
        if (polling || terminal) return;
        polling = true;
        try {
          const snapshot = await invokeIpc<Progress>('ipc_qa_request_progress', { runId });
          applyProgress(snapshot);
        } catch {
          if (active.current === job && isCurrentScope() && !terminal) {
            setConnectionLost(true);
          }
        } finally {
          polling = false;
        }
      }, 1200);
      const intent = prompt.replace(/^(?:(?:then|now|please|can you|could you)\s+)+/i, '');
      const { route, history, follow_up: followUp } = prepared;
      setStage(followUp ? 'Preparing an answer from saved evidence'
        : route === 'execution' ? 'Preparing a QA test'
        : route === 'source_analysis' ? 'Analyzing source code'
        : 'Preparing a reply');
      modelOnly = !followUp && (route === 'conversation' || route === 'greeting');
      const previousWorkflow = [...turns].reverse().find(turn => turn.reply?.workflow);
      if (!browserQa && followUp?.compose) {
        setRequest(followUp.compose);
        if (testLogin && isCurrentScope()) {
          const entry = { objective: followUp.compose, login: testLogin, expires: Date.now() + 120000 };
          pendingLogin.current = entry;
          window.setTimeout(() => { if (pendingLogin.current === entry) pendingLogin.current = null; }, 120000);
          followUp.text += ' The private login is available for two minutes for this exact request in this chat.';
        }
        if (followUp.execution) {
          setSetup(true);
          setUrl(followUp.execution.web?.url ?? '');
          setPhrase(followUp.execution.web?.text ?? '');
          setStatus(String(followUp.execution.web?.status ?? 200));
          setBase(followUp.execution.base);
          setHead(followUp.execution.head);
        }
      }
      const activeStartupUrl = startupSession?.running && startupSession.workspace_id === workspace?.id
        ? (startupSession.primary_frontend_url ?? '')
        : '';
      const effectiveUrl = url.trim() || activeStartupUrl;
      if (browserQa && workspace) {
        setStage('Preparing browser QA');
        modelOnly = false;
        const execution: ExecutionSettings = { web: { engine: 'react', url: effectiveUrl || undefined, allow_writes: true }, base: '', head: '' };
        const workflow = await invokeIpc<Workflow>('ipc_run_project_qa', {
          testAccounts: configuredAccounts.length > 0 ? configuredAccounts : null,
          request: { workspace_id: workspace.id, prompt, web: execution.web },
          runId, conversationId, sequence,
        });
        reply = { text: workflowVerdict(workflow), workflow, workflowRequest: prompt, execution };
      } else if (isTestAccountQuestion(prompt)) {
        reply = { text: 'QA Forge generates short-lived credentials for isolated test accounts. Test credentials are available only through approved secret references.' };
      } else if (workspace && isRunningCheckQuestion(prompt)) {
        setStage('Verifying running project services');
        const report = await invokeIpc<ProjectHealthReport>('ipc_verify_project_startup', { id: workspace.id });
        const lines = [report.summary];
        for (const check of report.checks) {
          const statusLabel = check.process_alive ? 'alive' : 'stopped';
          const pidLabel = check.pid ? `PID ${check.pid}` : 'no PID';
          const urlLabel = check.url ? ` · ${check.url}` : '';
          lines.push(`- **${check.name}** (${check.role}) — ${statusLabel}, ${pidLabel}${urlLabel}: ${check.detail}`);
        }
        reply = { text: lines.join('\n') };
      } else if (followUp || route === 'conversation' || route === 'greeting') {
        reply = followUp ?? { text: await invokeIpc<string>('ipc_answer_conversation', { question: prompt, history, runId }) };
      } else {
      if (!workspace) throw new Error('Open a project for this request.');
      const projectId = workspace.id;
      const aboutPriorOrGit = /\b(previous|last|earlier|above|prior|response|reply|output|verdict|failure|failed|error|git|diff|diffs|commit|commits|history)\b/i.test(intent);
      const explain = (/^(explain|trace|walk (?:me )?through|what does|analy[sz]e (?:the |this )?code)\b/i.test(intent)
        || (route === 'source_analysis' && /\b(buttons?|form)\b/i.test(intent)))
        && !/^explain (?:the )?(?:project structure|file structure|knowledge graph|function graph)[.!?]?$/i.test(intent)
        && !aboutPriorOrGit;
      const isQuestionOpening = /^(what|what's|which|who|whom|whose|when|where|why|how|is|are|was|were|did|does|do|has|have|had|summarize|describe|tell me|list)\b/i.test(intent);
      const requestsExecution = prepared.execute;
      const gitRefPair = prompt.match(/\bfrom\s+([\w./~^@-]+)\s+to\s+([\w./~^@-]+)/i)
        ?? prompt.match(/\bbetween\s+([\w./~^@-]+)\s+and\s+([\w./~^@-]+)/i);
      const revisionComparison = Boolean(gitRefPair) && /\b(git|branches?|revisions?|commits?|diff|changes?|changed|compare)\b/i.test(intent);
      const explicitGitOpsCard = !isQuestionOpening
        && !/^why\b/i.test(intent)
        && !/\b(difference|differences|diff|diffs|explain|summarize|summary|tell me|what changed)\b/i.test(intent)
        && (/\b(gitops|function[- ]diff|compare (?:git )?revisions)\b/i.test(intent)
          || (/\b(git|changes)\b/i.test(intent) && Boolean(gitRefPair)));
      const previousReview = /\b(previous|last|prior)\s+(?:git |branch |code )?review\b/i.test(intent);
      const buttonDiff = /\bbuttons?\b/i.test(intent) && /\b(changed?|changes|added|removed|diff|branch|compare)\b/i.test(intent);
      const commitReview = /^\/commit-qa\b/i.test(intent)
        || /\b(?:run|review|test|verify|check)\s+(?:(?:the|this|a|new|latest|candidate)\s+){0,3}(?:commit|revision)\b/i.test(intent);

      async function runWorkflow(executionPrompt = prompt, draftOnly = false): Promise<Reply> {
        const target = executionPrompt.match(/https?:\/\/[^\s]+/i)?.[0] ?? effectiveUrl;
        const web = target ? { url: target, status: Number(status), text: phrase.trim(), inspect_buttons: true, allow_writes: true } : null;
        const execution = (prepared.resolved?.execute && prepared.resolved.execution) ||
          { web, base: gitRefPair?.[1] ?? base.trim(), head: gitRefPair?.[2] ?? head.trim() };
        const workflow = await invokeIpc<Workflow>('ipc_run_project_qa', { draftOnly, testLogin: draftOnly ? null : testLogin, testAccounts: draftOnly || configuredAccounts.length === 0 ? null : configuredAccounts, request: {
          workspace_id: projectId, prompt: executionPrompt, ...execution, history,
        }, runId, conversationId, sequence });
        if (workflow.code?.length) {
          recentSource.current = workflow.code.slice(0, 3).map(fn => ({ path: fn.path, name: fn.name, line: fn.start_line }));
        }
        return {
          text: draftOnly && workflow.draft_cases?.length ? `Drafted ${workflow.draft_cases.length} project test cases.` : workflowVerdict(workflow),
          workflow, workflowRequest: executionPrompt, execution: draftOnly ? undefined : execution, code: workflow.code ?? undefined, run: workflow.page ?? undefined,
        };
      }
      if (route === 'report_draft') {
        reply = await runWorkflow(prompt, true);
      } else if (route === 'report') {
        const result = await invokeIpc<{ answer: string; reports: ReportHit[] }>('ipc_answer_report_turn', {
          workspaceId: projectId, conversationId, sequence, runId,
          preferGemini: reportSearchMode() === 'gemini',
          strategy: reportSearchStrategy(),
        });
        reply = { text: result.answer, reports: result.reports, localEvidence: true };
      } else if (commitReview) {
        const review = await invokeIpc<{ head_oid: string; markdown: string; directory: string }>('ipc_review_commit', {
          runId,
          request: {
            workspace_id: workspace.id,
            base: gitRefPair?.[1].replace(/\.$/, '') ?? base.trim(),
            head: gitRefPair?.[2].replace(/\.$/, '') ?? head.trim(),
            report_query: commitReportQuery.trim() || null,
            gemini: reportSearchMode() === 'gemini',
            run_candidate: requestsExecution && /^(?:run|test|verify|check)\b/i.test(intent),
            run_checkout_reference: false,
          },
        });
        if (!job.stopRequested) localStorage.setItem(`qa-forge.git-review.${workspace.id}`, review.head_oid);
        reply = { text: review.markdown, commitReport: review.directory };
      } else if ((route === 'git' || route === 'git_follow_up') && !buttonDiff && !previousReview && !explicitGitOpsCard) {
        const result = await invokeIpc<GitReply>('ipc_investigate_git', {
          id: projectId, question: prompt, history, runId,
          ranges: route === 'git_follow_up' ? recentGit?.ranges ?? [] : [],
        });
        reply = { text: result.text, git: { ranges: result.ranges, evidence: result.evidence } };
      } else if (requestsExecution && recentGit && /\b(?:those|these|the)\s+(?:(?:high-priority|selected)\s+)?tests\b/i.test(intent) && !previousWorkflow) {
        reply = { text: 'The Git investigation has no selected runnable tests. Choose an approved test case or specify the workflow and expected result.' };
      } else if (requestsExecution && !buttonDiff && !previousReview && !revisionComparison) {
        reply = await runWorkflow(prepared.resolved?.objective ?? prompt);
      } else if (explain && !buttonDiff && !previousReview && !revisionComparison) {
        const followUp = /^(?:explain|trace|analy[sz]e)\s+(?:(?:the|this)\s+)?(?:code|source|it|those functions|these functions)[.!?]?$/i.test(intent);
        const result = await invokeIpc<Explanation>('ipc_explain_project', { id: workspace.id, question: intent, focus: followUp ? recentSource.current : [], runId });
        if (result.functions.length) recentSource.current = result.functions.map(fn => ({ path: fn.path, name: fn.name, line: fn.start_line }));
        reply = { text: result.summary, code: result.functions };
      } else if (explicitGitOpsCard || buttonDiff || previousReview || revisionComparison) {
        const reviewKey = `qa-forge.git-review.${workspace.id}`;
        const lastReviewedHead = previousReview ? localStorage.getItem(reviewKey) : null;
        if (previousReview && !gitRefPair && !lastReviewedHead) {
          throw new Error('Run a Git comparison for this project first, or provide both revision names.');
        }
        const compared = await invokeIpc<GitOpsDiffBundle>('ipc_gitops_func_diff', {
          repoTarget: workspace.id, baseRev: gitRefPair?.[1].replace(/\.$/, '') ?? lastReviewedHead ?? base.trim(), headRev: gitRefPair?.[2].replace(/\.$/, '') ?? head.trim(), runId,
        });
        const { diff } = compared;
        if (!job.stopRequested) localStorage.setItem(reviewKey, diff.head_oid);
        const buttons = diff.buttons;
        const buttonSummary = buttons?.files_compared
          ? ` The source comparison found ${buttons.changes.length} button changes.`
          : buttonDiff ? ' The comparison found no changed React files to check for buttons.' : '';
        const files = diff.changed_paths.length;
        const functions = diff.functions.length;
        reply = { text: `The comparison found ${files} changed ${files === 1 ? 'file' : 'files'} and ${functions} changed ${functions === 1 ? 'function' : 'functions'}.${buttonSummary}`,
          git: { ranges: [{ base: diff.base_oid, head: diff.head_oid }], evidence: [] },
          findings: [
            ...(buttons?.changes ?? []).slice(0, 12).map(button => {
              const location = (part: typeof button.before) => part ? `${part.name} (${part.path}:${part.line})` : '';
              return [`Button ${button.change}`, location(button.before), location(button.after)].filter(Boolean).join(' · ');
            }),
            ...(buttons?.coverage_gaps ?? []).slice(0, 4).map(gap => `Button coverage gap · ${gap}`),
            ...(diff.truncated ? ['Git comparison reached its file limit.'] : []),
            ...(compared.blast_radius?.l2_dependencies ?? []).slice(0, 5).map(item => `Blast radius · ${item.label}${item.path ? ` (${item.path})` : ''}`),
            ...(compared.blast_error ? [`Blast radius unavailable · ${compared.blast_error}`] : []),
            ...diff.functions.slice(0, 10).map(fn => `${fn.rel_path} · ${fn.name} · ${fn.change_kind.replaceAll('_', ' ')}`),
            ...(compared.commits ?? []).slice(0, 8).map(commit => `${commit.author} · ${commit.authored_at.slice(0, 10)} · ${commit.subject}`),
            ...(diff.skipped_files ?? []).slice(0, 5).map(path => `Coverage gap · ${path}`),
            ...(diff.functions.length ? ['Review tests for the changed functions and rerun behavior affected by signature changes.'] : []),
          ] };
      } else if (/\bcode quality\b|\bcomplexity\b|\barchitecture boundaries\b/i.test(prompt) && !isQuestionOpening) {
        const quality = await invokeIpc<Quality>('ipc_code_quality_overview', { target: workspace.id, runId });
        const findings = quality.review?.findings ?? [];
        const designRisks = quality.review?.design_risks ?? [];
        const focus = [
          ...findings.map(f => ({ path: f.path, name: f.symbolId.split('::').pop() ?? f.rule, line: f.lines[0] })),
          ...designRisks.map(f => ({ path: f.path, name: f.symbolId.split('::').pop() ?? f.rule, line: f.lines[0] })),
        ].slice(0, 3);
        if (job.stopRequested) throw new Error('Request stopped.');
        let source: Explanation | undefined;
        let sourceError: string | undefined;
        if (focus.length) {
          try {
            source = await invokeIpc<Explanation>('ipc_explain_project', { id: workspace.id, question: '', focus, runId });
          } catch (error) {
            if (job.stopRequested || String(error).includes('Request stopped.')) throw error;
            sourceError = String(error);
          }
        }
        recentSource.current = focus;
        const parseCount = quality.parse_error_files;
        const snapshotLabel = quality.review?.snapshot ? ` (snapshot ${quality.review.snapshot})` : '';
        reply = { text: `Scanned ${quality.files_scanned} source files and ${quality.total_functions} functions${snapshotLabel}. Found ${findings.length} behavioral defect(s) and ${designRisks.length} SOLID design risk(s). ${parseCount} ${parseCount === 1 ? 'file had' : 'files had'} parser errors. Optional complexity diagnostics: ${quality.high_complexity.length} function(s) with CC >= 10.`,
          code: source?.functions,
          findings: [
            ...(sourceError ? [`Source walkthrough unavailable. ${sourceError}`] : []),
            ...findings.slice(0, 6).map(f => `[${f.severity}/${f.status}] ${f.path}:${f.lines[0]} (${f.rule}) · ${f.impact} Fix: ${f.suggestedFix} Test: ${f.regressionTest}`),
            ...designRisks.slice(0, 4).map(f => `[design_risk] ${f.path}:${f.lines[0]} (${f.rule}) · ${f.impact} Remedy: ${f.suggestedFix}`),
            ...(quality.review?.gaps ?? []).slice(0, 4).map(g => `Coverage gap (${g.kind}) · ${g.detail}`),
            ...(quality.parse_error_paths ?? []).slice(0, 5).map(path => `Parser coverage gap · ${path}`),
            ...quality.boundary_violations.slice(0, 6).map(item => `${item.from_path} · ${item.rule} · ${item.detail}`),
          ] };
      } else if (/^(show |explain )?(the )?(project structure|file structure|knowledge graph|function graph)[.!?]?$/i.test(prompt)) {
        reply = { text: `The selected project has ${workspace.analysis?.areas ?? 0} top-level areas and ${workspace.analysis?.surfaces ?? 0} workflow declarations. Project files contains the structure report, graphs, and draft test cases.` };
      } else {
        const answer = await invokeIpc<string>('ipc_ask_project', { id: workspace.id, question: prompt, history, runId });
        reply = { text: answer };
      }
      }
    } catch (error) {
      reply = { text: `I couldn’t complete this request. ${String(error)}` };
    } finally {
      terminal = true;
      clearInterval(timer);
      unlisten?.();
      await job.stop;
      if (job.id !== undefined) {
        finalProgress = await invokeIpc<Progress>('ipc_finish_qa_request', { runId: job.id }).catch(() => undefined);
      }
      setConnectionLost(false);
    }
    const resolved = resolveCancellationOutcome({
      stopRequested: job.stopRequested,
      stopError: job.stopError,
      finalProgress,
      reply,
    });
    const finalReply = resolved.cancellationState === 'confirmed'
      ? { text: resolved.reply.text, workflow: reply.workflow, localEvidence: true }
      : { ...resolved.reply, localEvidence: resolved.cancellationState === 'unconfirmed' ? true : !modelOnly };
    const completed = turns.concat({ id: sequence ?? job.turn, request: prompt, reply: finalReply, progress: finalProgress });
    if (sequence !== undefined) {
      const { images: _images, ...localReply } = finalReply;
      const workflow = localReply.workflow && {
        ...localReply.workflow, screenshot: null, captures: [],
        page: localReply.workflow.page && { ...localReply.workflow.page, screenshot: null },
      };
      try {
        await invokeIpc<void>('ipc_finish_workspace_turn', {
          workspaceId: runWorkspaceId, conversationId: runConversationId, sequence, progress: finalProgress,
          reply: { ...localReply, workflow, run: localReply.run && { ...localReply.run, screenshot: null } },
        });
        if (isCurrentScope()) setHistoryError('');
      } catch (error) {
        if (isCurrentScope()) {
          setHistoryError(`Answer generated, but not saved to conversation history. ${String(error)}`);
        }
      }
    }
    if (!isCurrentScope()) return;
    active.current = null;
    setBusy(false);
    setStopping(false);
    setTurns(completed);
    setArchive(previous => {
      const chat = previous.find(item => item.id === conversationId);
      return [{ ...chat, id: conversationId, title: savedTitle ?? chat?.title, updated_ms: Date.now(), turns: completed }, ...previous.filter(item => item.id !== conversationId)];
    });
  }

  const selectedTitle = archive.find(chat => chat.id === conversationId)?.title || 'New conversation';
  const actionTitle = archive.find(chat => chat.id === historyAction?.id)?.title || 'Untitled chat';
  const [analyzingProject, setAnalyzingProject] = useState(false);
  const [analysisBanner, setAnalysisBanner] = useState<{ summary: string; details: string[]; llmSummary?: string; error?: string } | null>(null);
  const latestWorkflow = [...turns].reverse().find(turn => turn.reply?.workflow)?.reply?.workflow;

  async function analyzeFullProject() {
    if (!workspace || busy || analyzingProject) return;
    const targetWorkspaceId = workspace.id;
    const targetWorkspacePath = workspace.path;
    setAnalyzingProject(true);
    setAnalysisBanner(null);
    try {
      const restored = await invokeIpc<{ path?: string; analysis?: { areas?: number; surfaces?: number; directory?: string } }>('ipc_restore_code_folder', { id: targetWorkspaceId });
      await invokeIpc('ipc_index_project_reports', { id: targetWorkspaceId }).catch(() => undefined);
      const caps = await invokeIpc<{
        web?: { supported?: boolean };
        desktop?: { supported?: boolean };
        backend_api?: { supported?: boolean };
        database?: { supported?: boolean };
        existing_tests?: { runners?: string[] };
        missing_environment?: string[];
      }>('ipc_discover_target_capabilities', { id: targetWorkspaceId });
      const llmSummary = await invokeIpc<string>('ipc_ask_project', {
        id: targetWorkspaceId,
        question: 'Summarize this project architecture, main user flows, entry points, and top QA priorities from the indexed project graph.',
        history: [],
      }).catch(() => undefined);
      if (currentScopeRef.current.workspaceId !== targetWorkspaceId) return;
      const areas = restored.analysis?.areas ?? 0;
      const surfaces = restored.analysis?.surfaces ?? 0;
      const runners = caps.existing_tests?.runners?.length ?? 0;
      const details = [
        `Folder: ${restored.path ?? targetWorkspacePath}`,
        `Indexed: ${areas} project areas, ${surfaces} workflow declarations`,
        `Capabilities: Web=${caps.web?.supported ? 'yes' : 'no'}, API=${caps.backend_api?.supported ? 'yes' : 'no'}, DB=${caps.database?.supported ? 'yes' : 'no'}, Desktop=${caps.desktop?.supported ? 'yes' : 'no'}, Test runners=${runners}`,
      ];
      if (caps.missing_environment && caps.missing_environment.length > 0) {
        details.push(`Missing/attention: ${caps.missing_environment.join(', ')}`);
      }
      const readyTargets: string[] = ['QA questions'];
      if (caps.web?.supported) readyTargets.push('browser runs');
      if (caps.desktop?.supported) readyTargets.push('desktop runs');
      const readyText = readyTargets.length > 1
        ? `${readyTargets.slice(0, -1).join(', ')}, or ${readyTargets[readyTargets.length - 1]}`
        : readyTargets[0];
      setAnalysisBanner({
        summary: `Full project analyzed and indexed. Ready for ${readyText}.`,
        details,
        llmSummary: llmSummary?.trim() || undefined,
      });
    } catch (err) {
      if (currentScopeRef.current.workspaceId !== targetWorkspaceId) return;
      setAnalysisBanner({
        summary: 'Full project analysis failed.',
        details: [],
        error: err instanceof Error ? err.message : String(err),
      });
    } finally {
      setAnalyzingProject(false);
    }
  }
  const sidebarNode = <ConversationSidebar embedded={!!sidebarHost} chats={archive} selected={conversationId}
    disabled={busy || loadingHistory || !!historyAction}
    create={() => { void switchChat(); onSelectConversation?.(); }}
    select={id => { void switchChat(id); onSelectConversation?.(); }}
    clearAll={() => {
      if (busy || loadingHistory || !!historyAction) return;
      setClearAllError('');
      setClearAllOpen(true);
    }}
    manage={(mode, id) => void manageChat(mode, id)} />;
  return <section className="mx-auto flex min-h-0 w-full max-w-[112rem] flex-1 flex-col items-stretch gap-3 overflow-hidden px-4 pb-3 pt-3 md:flex-row md:gap-4 lg:px-6" data-testid="project-chat">
    {sidebarHost ? createPortal(sidebarNode, sidebarHost) : sidebarNode}
    <div className="mx-auto flex min-h-0 w-full max-w-[960px] min-w-0 flex-1 flex-col overflow-hidden">
    <header className="flex shrink-0 flex-wrap items-start justify-between gap-3 border-b border-border pb-3">
      <div className="min-w-0">
        <h1 className="truncate text-base font-semibold" aria-label="QA Chat"><span className="sr-only">QA Chat </span>{selectedTitle}</h1>
        <p className="mt-0.5 truncate text-xs text-muted-foreground" title={workspace?.path}>{workspace?.path ?? 'No project selected'}</p>
      </div>
      <div className="flex flex-wrap items-center gap-2">
        {workspace && <Button type="button" variant="outline" size="sm" data-testid="project-chat-analyze-full" disabled={busy || analyzingProject || loadingHistory || !!historyAction} onClick={() => void analyzeFullProject()}>{analyzingProject ? 'Analyzing project…' : 'Analyze full project'}</Button>}
        <Button type="button" variant="outline" size="sm" disabled={busy || loadingHistory || !!historyAction} onClick={() => void switchChat()}><Plus className="size-4" /> New chat</Button>
        {latestWorkflow && <Button type="button" variant="ghost" size="sm" aria-expanded={inspecting} onClick={() => setInspecting(!inspecting)}>Evidence</Button>}
      </div>
    </header>
    <ConfirmAction open={historyAction?.mode === 'delete'} title="Delete conversation?" label="Delete chat" busy={loadingHistory} error={actionError}
      close={() => setHistoryAction(undefined)} confirm={() => void changeHistory()}
      description={<><p>Permanently delete <strong>{actionTitle}</strong> and its conversation history?</p><p>Project files, knowledge graphs, saved QA reports and test evidence will remain available.</p></>} />
    <Dialog.Root open={historyAction?.mode === 'rename'} onOpenChange={open => { if (!open && !loadingHistory) setHistoryAction(undefined); }}>
      <Dialog.Portal><Dialog.Overlay className={modalBackdrop} /><Dialog.Content className={modalSurface} onEscapeKeyDown={event => { if (loadingHistory) event.preventDefault(); }}>
        <Dialog.Title className="text-lg font-semibold">Rename chat</Dialog.Title>
        <Dialog.Description className="mt-1 text-sm text-muted-foreground">Set a title for this conversation.</Dialog.Description>
        <form className="mt-4 space-y-3" onSubmit={event => { event.preventDefault(); void changeHistory(); }}>
          <Input aria-label="Conversation title" maxLength={72} value={titleDraft} onChange={event => setTitleDraft(event.target.value)} />
          {actionError && <p role="alert" className="text-sm text-destructive">{actionError}</p>}
          <div className="flex justify-end gap-2"><Dialog.Close asChild><Button type="button" variant="outline" disabled={loadingHistory}>Cancel</Button></Dialog.Close>
            <Button type="submit" disabled={!titleDraft.trim() || loadingHistory}>Save title</Button></div>
        </form>
      </Dialog.Content></Dialog.Portal>
    </Dialog.Root>
    {loadingHistory && <p className="pt-2 text-sm text-muted-foreground">Restoring conversations…</p>}
    {historyError && <p role="alert" className="pt-2 text-sm text-destructive">{historyError}</p>}
      {workspace && <ReportKnowledgePanel key={workspace.id} workspaceId={workspace.id} compose={setRequest} openFiles={openFiles} />}
      {analysisBanner && (
        <div className="mt-2 shrink-0 max-h-[38vh] overflow-y-auto rounded-lg border border-border bg-card p-3 text-xs" data-testid="project-chat-analysis-banner">
          <div className="flex items-center justify-between gap-2">
            <strong className={analysisBanner.error ? 'text-destructive' : 'text-foreground'}>{analysisBanner.summary}</strong>
            <Button type="button" variant="ghost" size="sm" onClick={() => setAnalysisBanner(null)}>Dismiss</Button>
          </div>
          {analysisBanner.error && <p className="mt-1 text-destructive">{analysisBanner.error}</p>}
          {analysisBanner.details.length > 0 && (
            <ul className="mt-1.5 space-y-0.5 text-muted-foreground">
              {analysisBanner.details.map((line, index) => <li key={index}>{line}</li>)}
            </ul>
          )}
          {analysisBanner.llmSummary && (
            <details open className="mt-2 border-t border-border/60 pt-2">
              <summary className="cursor-pointer font-medium text-foreground">Project summary</summary>
              <MarkdownContent className="mt-2 text-xs leading-relaxed" text={analysisBanner.llmSummary} />
            </details>
          )}
        </div>
      )}
      <div ref={logRef} onScroll={syncScrollState} className="min-h-0 flex-1 space-y-6 overflow-y-auto break-words py-4 pr-1" role="log" aria-label="QA conversation">
        {turns.length === 0 && <div className="space-y-4 rounded-xl border border-border bg-card p-5">
          <div className="space-y-1.5">
            <h2 className="text-lg font-semibold">{workspace ? 'What should I test?' : 'Choose a project'}</h2>
            <p className="max-w-[72ch] text-sm text-muted-foreground">
              {workspace
                ? 'Describe a check. QA Forge reads the code and README files, plans the check and starts supported local services.'
                : 'Open a folder or choose a repository. Explore code and run supported local checks without an API key.'}
            </p>
          </div>
          {!workspace && (
            <div className="flex flex-wrap gap-2">
              <Button variant="default" size="sm" disabled={opening} onClick={openFolder}>
                <FolderOpen className="size-4" /> {opening ? 'Analyzing project…' : 'Open project folder'}
              </Button>
              {importRepository && (
                <Button variant="outline" size="sm" aria-expanded={showImport} disabled={opening} onClick={() => setShowImport(value => !value)}>
                  <GitBranch className="size-4" /> Import repository
                </Button>
              )}
            </div>
          )}
          {!workspace && showImport && importRepository && (
            <form className="max-w-xl space-y-2" onSubmit={async event => {
              event.preventDefault();
              if (opening || !repoUrl.trim()) return;
              setImportError('');
              try { await importRepository(repoUrl.trim()); }
              catch (error) { setImportError(String(error)); }
            }}>
              <Label htmlFor="chat-import-url">Public GitHub or Azure DevOps URL</Label>
              <div className="flex flex-wrap gap-2">
                <Input id="chat-import-url" className="min-w-48 flex-1" type="url" required maxLength={512} value={repoUrl}
                  placeholder="https://github.com/owner/repository" onChange={event => setRepoUrl(event.target.value)} />
                <Button type="submit" size="sm" disabled={opening || !repoUrl.trim()}>{opening ? 'Importing...' : 'Import and analyze'}</Button>
              </div>
              {importError && <p role="alert" className="text-sm text-destructive">{importError}</p>}
            </form>
          )}
          {workspace && <div className="flex flex-wrap gap-2">
            {['Start and check this project', 'Explain this project.', 'Check the login button', 'Show available tests.', ...(workspace.git ? ['Review the latest Git changes.'] : [])].map(prompt =>
              <Button key={prompt} variant="outline" size="sm" onClick={() => setRequest(prompt)}>{prompt}</Button>)}
          </div>}
        </div>}
        {turns.map(turn => {
          const outcome = turn.reply ? presentRunOutcome({ workflow: turn.reply.workflow, run: turn.reply.run, fallbackText: turn.reply.text, projectId: workspace?.id, runId: turn.id }) : null;
          const browserFinding = turn.reply?.workflow?.steps
            .flatMap(step => step.checks ?? [])
            .find(check => check.title === 'browser-objective' && check.status === 'passed')?.detail;
          const summaryOnly = outcome?.hasRun && outcome.verdict && outcome.reason &&
            turn.reply?.text.replace(/^\s*\*{0,2}(blocked|failed|passed|inconclusive|unable to verify)\*{0,2}\s*/i, '').trim() === outcome.reason.trim();
          return <article key={turn.id} className="space-y-4">
          <div className="ml-auto w-fit max-w-[90%] whitespace-pre-wrap break-words rounded-xl rounded-br-sm border border-border bg-muted px-4 py-2.5 text-sm leading-relaxed">{turn.request}</div>
          {!turn.reply && !busy && <div className="flex items-center gap-2 text-sm text-muted-foreground">No response was saved.
            <Button type="button" variant="ghost" size="sm" onClick={() => setRequest(turn.request)}>Restore request</Button></div>}
          {turn.reply && <div className="min-w-0 space-y-3 py-1 text-sm sm:px-1" data-testid="project-chat-reply">
            {outcome?.hasRun && outcome.verdict && (
              <div className="space-y-2 rounded-xl border border-border bg-card p-4" data-testid="run-outcome-summary">
                <div className="flex flex-wrap items-center gap-2">
                  <StatusBadge status={outcome.verdict} label={outcome.mixed ? 'Mixed results' : outcome.incomplete ? 'Incomplete' : undefined} />
                  {outcome.warnings.length > 0 && <StatusBadge status="warning" label={`${outcome.warnings.length} warning${outcome.warnings.length === 1 ? '' : 's'}`} />}
                  {outcome.caseCounts && (
                    <span className="text-xs text-muted-foreground tabular-nums">
                      {outcome.caseCounts.total} {outcome.caseCounts.total === 1 ? 'case' : 'cases'}
                      {outcome.caseCounts.passed > 0 ? ` · ${outcome.caseCounts.passed} passed` : ''}
                      {outcome.caseCounts.failed > 0 ? ` · ${outcome.caseCounts.failed} failed` : ''}
                      {outcome.caseCounts.warning > 0 ? ` · ${outcome.caseCounts.warning} warning` : ''}
                      {outcome.caseCounts.blocked > 0 ? ` · ${outcome.caseCounts.blocked} blocked` : ''}
                      {outcome.caseCounts.inconclusive > 0 ? ` · ${outcome.caseCounts.inconclusive} inconclusive` : ''}
                      {outcome.caseCounts.error > 0 ? ` · ${outcome.caseCounts.error} error` : ''}
                      {outcome.caseCounts.pending > 0 ? ` · ${outcome.caseCounts.pending} pending` : ''}
                      {outcome.caseCounts.skipped > 0 ? ` · ${outcome.caseCounts.skipped} skipped` : ''}
                      {outcome.caseCounts.cancelled > 0 ? ` · ${outcome.caseCounts.cancelled} cancelled` : ''}
                      {outcome.caseCounts.unknown > 0 ? ` · ${outcome.caseCounts.unknown} unknown` : ''}
                    </span>
                  )}
                  {outcome.supportingChecks.length > 0 && (
                    <span className="text-xs text-muted-foreground">· {outcome.supportingChecks.length} supporting</span>
                  )}
                </div>
                {browserFinding && outcome.verdict !== 'passed' && !outcome.contradictoryEvidence && (
                  <p className="text-xs leading-relaxed" data-testid="browser-finding">
                    <strong>Browser observation</strong> ? {browserFinding}
                  </p>
                )}
                {outcome.contradictoryEvidence && (
                  <p className="text-xs font-medium text-destructive">Inconsistent primary evidence detected — review the failing check below.</p>
                )}
                {outcome.failureReasons.length > 0 && outcome.verdict !== 'passed' ? (
                  <div data-testid="run-outcome-failures" className="space-y-1 rounded-lg border border-destructive/35 bg-destructive/10 px-3 py-2 text-xs text-destructive">
                    <p className="font-semibold">
                      {outcome.verdict === 'blocked'
                        ? 'Why it was blocked:'
                        : outcome.verdict === 'inconclusive'
                        ? 'Why it was inconclusive:'
                        : 'Why it failed:'}
                    </p>
                    {outcome.failureReasons.map((item, idx) => <p key={idx}>• {item}</p>)}
                  </div>
                ) : (
                  outcome.reason && <p className="max-w-[80ch] text-sm text-foreground">{outcome.reason}</p>
                )}
                {outcome.warnings.length > 0 && (
                  <div data-testid="run-outcome-warnings" className="space-y-1 rounded-lg border border-amber-500/35 bg-amber-500/10 px-3 py-2 text-xs text-amber-800 dark:text-amber-300">
                    <p className="font-semibold">Warnings:</p>
                    {outcome.warnings.map((w, idx) => <p key={idx}>• {w}</p>)}
                  </div>
                )}
                {outcome.skippedReasons.length > 0 && (
                  <p className="text-xs text-muted-foreground">Skipped: {outcome.skippedReasons.join(' · ')}</p>
                )}
                {outcome.nextAction && outcome.nextAction !== 'Check the missing prerequisite.' && <p className="text-xs text-muted-foreground"><strong>Next step:</strong> {outcome.nextAction}</p>}
                {outcome.verdict === 'blocked' && detectedDesktopExecutables(outcome.reason).length > 0 && (
                  <div className="flex flex-wrap items-center gap-2 pt-1">
                    <p className="w-full text-xs">Runs a copy under your Windows account with fresh LocalDB. Approve only trusted packages that use the supplied DefaultConnection. Host files and network remain accessible.</p>
                    {detectedDesktopExecutables(outcome.reason).map((exe) => (
                      <Button
                        key={exe}
                        type="button"
                        variant="outline"
                        size="sm"
                        disabled={busy}
                        onClick={() => void approveAndRunDesktopExe(exe, turn.reply?.workflowRequest || turn.request)}
                      >
                        Approve &amp; Run {exe}
                      </Button>
                    ))}
                  </div>
                )}
                {outcome.cleanupFailures.length > 0 && (
                  <div role="alert" className="rounded-lg border border-[#9A3412]/30 bg-[#FFF7ED] px-3 py-2 text-xs text-[#9A3412] dark:border-[#FB923C]/35 dark:bg-[#2D1D12] dark:text-[#FB923C]">
                    <strong>Cleanup needs attention:</strong> {outcome.cleanupFailures.map(c => c.detail).join(' · ')}
                  </div>
                )}
                {onCreateBug && (outcome.verdict === 'failed' || outcome.verdict === 'error' || (outcome.caseCounts?.failed ?? 0) > 0) && (
                  <div className="flex flex-wrap items-center gap-2 pt-1">
                    <Button
                      type="button"
                      variant="outline"
                      size="sm"
                      data-testid="create-bug-from-failure"
                      onClick={() => {
                        const cases = turn.reply?.workflow?.page?.cases ?? turn.reply?.run?.cases ?? [];
                        const failedCase = cases.find((c) => c.status === 'failed' || c.status === 'error');
                        const dir = turn.reply?.workflow?.directory ?? turn.reply?.run?.directory;
                        const runId = turn.reply?.workflow?.run_id?.trim() || undefined;
                        onCreateBug({
                          title: failedCase?.title?.trim() || turn.request.slice(0, 80),
                          severity: outcome.verdict === 'error' ? 'critical' : 'high',
                          expected: failedCase?.expected?.trim() ?? '',
                          actual: failedCase?.observed?.trim() || outcome.reason,
                          caseId: failedCase?.id?.trim() || undefined,
                          runId,
                          evidenceNote: dir ? dir.replace(/^\\\\\?\\/, '') : undefined,
                        });
                      }}
                    >
                      Create bug
                    </Button>
                    {turn.reply?.workflow && (
                      <Button type="button" variant="ghost" size="sm" onClick={() => setInspecting(true)}>
                        View evidence
                      </Button>
                    )}
                  </div>
                )}
              </div>
            )}
            {turn.reply.commitReport && <Button variant="outline" size="sm" onClick={() => void navigator.clipboard.writeText(`${turn.reply?.commitReport}/QA.md`)}>Copy QA report path</Button>}
            {turn.reply.reports?.map((hit, index) => <details key={`${hit.name}:${hit.sha256}:${hit.start_line}:${index}`} className="min-w-0 rounded-md border border-border p-2">
              <summary className="cursor-pointer break-words font-medium">[R{index + 1}] {hit.name} · lines {hit.start_line}–{hit.end_line}</summary>
              <p className="mt-1 text-xs text-muted-foreground">{hit.origin.replaceAll('_', ' ')} · {hit.kind.replaceAll('_', ' ')} · SHA-256 {hit.sha256.slice(0, 12)}</p>
              <p className="mt-2 whitespace-pre-wrap break-words">{hit.text}</p>
            </details>)}
            {turn.reply.text.startsWith('**Local Git comparison**\n') && turn.reply.text.includes('```diff')
                ? <details className="rounded-md border border-border p-3">
                    <summary className="cursor-pointer font-medium">Show saved Git comparison</summary>
                    <MarkdownContent className="mt-3" text={turn.reply.text} />
                  </details>
                : !summaryOnly && <MarkdownContent className="text-base leading-relaxed" text={turn.reply.text} />}
            {workspace && turn.reply.git && !!(turn.reply.git.ranges.length || turn.reply.git.evidence.length) &&
              <GitEvidence workspaceId={workspace.id} ranges={turn.reply.git.ranges} evidence={turn.reply.git.evidence} findings={turn.reply.findings} />}
              {turn.progress && (turn.progress.model_requests > 0 || turn.reply.workflow) && <p className="text-xs text-muted-foreground" data-testid="project-chat-tokens">
              {tokenStatus(turn.progress, false)}
            </p>}
            {!!turn.progress?.phases.length && <details className="border-t border-border pt-2 text-xs text-muted-foreground">
              <summary className="cursor-pointer">Activity</summary>
              <ol className="mt-2 list-decimal space-y-1 pl-5">{turn.progress.phases.map((phase, index) => <li key={index}>{phase}</li>)}</ol>
              <ToolActivity events={turn.progress.events ?? []} />
            </details>}
            {turn.reply.text.startsWith('I couldn’t complete this request.') && <Button type="button" variant="ghost" size="sm" onClick={() => setRequest(turn.request)}>Restore request</Button>}
            <Button type="button" variant="ghost" size="sm" aria-label="Copy response" onClick={() => void navigator.clipboard.writeText(turn.reply?.text ?? '')}>Copy response</Button>
            {!turn.reply.git && !!turn.reply.findings?.length && <ul className="space-y-2 border-l border-border pl-4">{turn.reply.findings.map((finding, i) => <li key={i} className="break-words"><InlineMarkdown text={finding} /></li>)}</ul>}
            {turn.reply.images?.map(([label, src]) => <EvidenceImage key={label} label={label} src={src} />)}
            {turn.reply.workflow && <WorkflowResult workflow={turn.reply.workflow} />}
            {!!turn.reply.code?.length && <details>
              <summary className="cursor-pointer font-medium">Source evidence ({turn.reply.code.length})</summary>
              <div data-testid="project-chat-code" className="mt-2 space-y-3">
              {turn.reply.code.map(fn => <article key={`${fn.path}:${fn.start_line}`} className="space-y-2 rounded-lg border border-border p-4">
                <h3 className="font-semibold">{fn.name}</h3>
                <code className="block break-all text-xs text-muted-foreground">{fn.path}:{fn.start_line}–{fn.end_line}</code>
                <code className="block break-words text-xs">{fn.signature}</code>
                {fn.excerpt && <details>
                  <summary className="cursor-pointer">Source excerpt</summary>
                  <pre className="mt-2 max-w-full overflow-x-auto rounded-md bg-muted p-3 text-xs"><code>{fn.excerpt}</code></pre>
                </details>}
                <p><InlineMarkdown text={fn.summary} /></p>
                <ul className="list-disc space-y-1 pl-5">{fn.behavior.map((fact, index) => <li key={index} className="break-words">
                  <InlineMarkdown text={fact.detail} /> <span className="text-xs text-muted-foreground">Line {fact.line}</span>
                </li>)}</ul>
                {!!fn.calls.length && <details><summary className="cursor-pointer">Call sites</summary>
                  <ul className="mt-2 space-y-1">{fn.calls.map((fact, index) => <li key={index} className="break-words">
                    <InlineMarkdown text={fact.detail} /> <code className="text-xs text-muted-foreground">{fact.path}:{fact.line}</code>
                  </li>)}</ul>
                </details>}
                {!!fn.test_drafts.length && <details><summary className="cursor-pointer">Suggested tests</summary>
                  <ul className="mt-2 list-disc space-y-1 pl-5">{fn.test_drafts.map(test => <li key={test}>{test}</li>)}</ul>
                </details>}
              </article>)}
              </div>
            </details>}
            {turn.reply.run && <div className="space-y-3 rounded-lg border border-border p-4">
              <h3 className="font-semibold">Checks and evidence</h3>
              <ul className="divide-y divide-border">{turn.reply.run.cases.map(item => <li key={item.id} className="py-2">
                <div className="flex flex-wrap items-center justify-between gap-2"><strong>{item.title}</strong>
                  <StatusBadge status={item.status} /></div>
                <p className="mt-1 text-muted-foreground">{item.observed}</p>
                {item.status !== 'passed' && <p className="mt-1 text-muted-foreground">{item.expected}</p>}
              </li>)}</ul>
              {turn.reply.run.screenshot && <img className="w-full rounded border border-border" alt="Returned HTML rendered for the accessibility check" src={turn.reply.run.screenshot} />}
              <div className="flex flex-wrap items-start justify-between gap-2"><div className="min-w-0"><p>QA.md · test-cases.json{turn.reply.run.screenshot ? ' · page.png' : ''}</p>
                <code className="break-all text-xs text-muted-foreground">{turn.reply.run.directory}</code></div>
                <Button variant="outline" size="sm" onClick={() => void navigator.clipboard.writeText(turn.reply?.run?.directory ?? '')}>Copy path</Button></div>
            </div>}
          </div>}
        </article>;
        })}
        {busy && progress?.message_preview && !stopping && <MarkdownContent text={progress.message_preview} />}
        {busy && (() => {
          const pct = progressPercentage(progress);
          const timeline = buildLiveTimeline(progress);
          const currentLabel = connectionLost
            ? 'Status unavailable — reconnecting…'
            : stopError
              ? 'Cancellation could not be confirmed. The test may still be running.'
              : stopping
                ? 'Stopping… waiting for confirmation'
                : progress?.phases.at(-1) ?? stage;
          return (
            <div role="status" aria-live="polite" data-testid="project-chat-progress" className="space-y-2.5 rounded-xl border border-border bg-card p-4 text-sm">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex items-center gap-2 min-w-0">
                  <StatusBadge
                    status={connectionLost ? 'inconclusive' : stopError ? 'error' : stopping ? 'pending' : 'running'}
                    label={connectionLost ? 'Status unavailable' : stopError ? 'Stop unconfirmed' : stopping ? 'Stopping' : 'Running'}
                  />
                  <span className="truncate font-medium">{currentLabel}</span>
                </div>
                {progress?.elapsed_ms != null && (
                  <span className="text-xs text-muted-foreground tabular-nums">{(progress.elapsed_ms / 1000).toFixed(1)}s</span>
                )}
              </div>
              {stopError && (
                <p role="alert" className="text-xs text-destructive">{stopError}</p>
              )}
              {pct !== null ? (
                <div className="space-y-1">
                  <div className="h-1.5 w-full overflow-hidden rounded-full bg-muted">
                    <div className="h-full bg-primary transition-all" style={{ width: `${pct}%` }} />
                  </div>
                  <p className="text-xs text-muted-foreground tabular-nums">Indexing files: {progress?.files_done ?? 0} of {progress?.files_total} ({pct}%)</p>
                </div>
              ) : (
                <div className="h-1.5 w-full overflow-hidden rounded-full bg-muted" aria-hidden="true">
                  <div className="h-full w-1/3 rounded-full bg-primary/70 motion-safe:animate-pulse" />
                </div>
              )}
              {timeline.length > 0 && (
                <ul className="space-y-1 text-xs" aria-label="Live execution steps">
                  {timeline.map((step) => (
                    <li key={step.key} className="flex items-center justify-between gap-2 text-muted-foreground">
                      <span className="truncate">{step.status === 'passed' ? '✓' : step.status === 'running' ? '●' : '✕'} {step.label}</span>
                      <span className="shrink-0 tabular-nums">
                        {step.durationMs != null ? `${(step.durationMs / 1000).toFixed(1)}s` : step.status === 'running' ? 'Running' : ''}
                      </span>
                    </li>
                  ))}
                </ul>
              )}
            </div>
          );
        })()}
        <div ref={end} className="h-px shrink-0" />
      </div>
      <div className="shrink-0 border-t border-border/60 bg-background pb-1 pt-2">
      {startupSession?.running && startupSession.workspace_id === workspace?.id && (
        <div data-testid="chat-running-banner" className="mb-2 flex flex-wrap items-center justify-between gap-2 rounded-lg border border-border bg-card px-3 py-1.5 text-xs">
          <span>
            Running: <code>{startupSession.primary_frontend_url ?? startupSession.primary_backend_url ?? 'active'}</code>
          </span>
          <div className="flex items-center gap-1.5">
            {onOpenStartupPanel && (
              <Button type="button" variant="ghost" size="sm" onClick={onOpenStartupPanel}>Details</Button>
            )}
            {onStopStartup && (
              <Button type="button" variant="outline" size="sm" onClick={onStopStartup}>Stop</Button>
            )}
          </div>
        </div>
      )}
      {!atLatest && <div className="mb-2 flex justify-center"><Button type="button" variant="outline" size="sm" onClick={() => {
        followEnd.current = true;
        setAtLatest(true);
        if (logRef.current) logRef.current.scrollTop = logRef.current.scrollHeight;
      }}>Jump to latest</Button></div>}
      {busy && !stopping && progress?.awaiting_login && workspace && progress.workspace_id === workspace.id
        && progress.turn_sequence != null && active.current?.id != null
        ? <PrivateLoginPrompt key={active.current.id} runId={active.current.id} workspaceId={workspace.id} sequence={progress.turn_sequence} savedLoginAvailable={progress.saved_login_available} stop={stopRun} />
        : busy && !stopping && progress?.account_setup && progress.workspace_id === workspace?.id
        ? <div role="status" className="space-y-2 rounded-xl border border-border bg-card p-3 text-sm">
            <strong>Waiting for account setup</strong>
            <p>{progress.account_setup}</p>
            <p className="text-xs text-muted-foreground">Use a disposable test account in the opened application. Keep the password out of chat.</p>
            <Button type="button" size="sm" variant="outline" onClick={stopRun}>Stop</Button>
          </div>
        : <form className="min-w-0 rounded-xl border border-border bg-card p-2 focus-within:border-muted-foreground/60 sm:p-3" onSubmit={run}>
        {setup && <div className="mb-3 space-y-2 px-1">
          <div className="flex items-center justify-between gap-2">
            <span className="text-xs font-medium text-muted-foreground">Run options</span>
            <Button type="button" variant="ghost" size="sm" aria-label="Close test target settings" onClick={() => setSetup(false)}>Close</Button>
          </div>
          <div className="space-y-2">
            <div className="flex items-center justify-between gap-2">
              <span className="text-xs text-muted-foreground">Test accounts (kept locally for this session, never saved in chat)</span>
              {testAccounts.length < 8 && (
                <Button type="button" variant="outline" size="sm" onClick={() => setTestAccounts(prev => [...prev, { role: '', username: '', password: '' }])}>
                  + Add account
                </Button>
              )}
            </div>
            {testAccounts.map((acc, idx) => (
              <div key={idx} className="grid gap-2 sm:grid-cols-[1fr_1.4fr_1.2fr_auto] items-end">
                <label className="space-y-1 text-xs">
                  Role (optional)
                  <Input
                    value={acc.role}
                    placeholder="Optional (e.g. Doctor)"
                    autoComplete="off"
                    onChange={e => setTestAccounts(prev => prev.map((row, i) => i === idx ? { ...row, role: e.target.value } : row))}
                  />
                </label>
                <label className="space-y-1 text-xs">
                  Email / Username
                  <Input
                    value={acc.username}
                    placeholder="user@example.com"
                    autoComplete="off"
                    onChange={e => setTestAccounts(prev => prev.map((row, i) => i === idx ? { ...row, username: e.target.value } : row))}
                  />
                </label>
                <label className="space-y-1 text-xs">
                  Password
                  <Input
                    type="password"
                    value={acc.password}
                    autoComplete="new-password"
                    onChange={e => setTestAccounts(prev => prev.map((row, i) => i === idx ? { ...row, password: e.target.value } : row))}
                  />
                </label>
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  onClick={() => setTestAccounts(prev => prev.length === 1 ? [{ role: '', username: '', password: '' }] : prev.filter((_, i) => i !== idx))}
                >
                  Remove
                </Button>
              </div>
            ))}
            <label className="block space-y-1 text-xs">Local test URL (optional)<Input value={url} onChange={e => setUrl(e.target.value)} placeholder="Detect from project" /></label>
          </div>
          <details className="text-xs"><summary className="cursor-pointer py-1 text-muted-foreground">HTTP expectations{workspace?.git ? ' and Git refs' : ''}</summary>
          <div className="grid gap-3 pt-2 sm:grid-cols-2">
          <label className="space-y-1 text-xs">Expected response text<Input value={phrase} onChange={e => setPhrase(e.target.value)} /></label>
          <label className="space-y-1 text-xs">Expected HTTP status<Input type="number" min={200} max={599} value={status} onChange={e => setStatus(e.target.value)} /></label>
          {workspace?.git && <><div className="grid grid-cols-2 gap-2"><label className="min-w-0 space-y-1 text-xs">Git base<Input list="chat-git-refs" value={base} onChange={e => setBase(e.target.value)} /></label>
            <label className="min-w-0 space-y-1 text-xs">Git head<Input list="chat-git-refs" value={head} onChange={e => setHead(e.target.value)} /></label>
            <datalist id="chat-git-refs">{branches.map(branch => <option key={branch} value={branch} />)}</datalist>
          </div>
          <label className="min-w-0 space-y-1 text-xs">Commit review report search<Input value={commitReportQuery} onChange={e => setCommitReportQuery(e.target.value)} placeholder="Optional requirement or story ID" /></label></>}
          </div></details>
        </div>}
        <Label htmlFor="project-chat-input" className="sr-only">Message</Label>
        <Textarea id="project-chat-input" data-testid="project-chat-input" className="min-h-[70px] border-0 bg-transparent shadow-none" maxLength={1200} value={request}
          onKeyDown={event => { if (event.key === 'Enter' && !event.shiftKey && !event.nativeEvent.isComposing) { event.preventDefault(); event.currentTarget.form?.requestSubmit(); } }}
          onChange={e => setRequest(e.target.value)} placeholder="Ask a question or request a test…" />
        <div className="mt-2 flex flex-wrap items-center justify-between gap-2">
          {workspace && <Button type="button" variant="ghost" size="sm" aria-expanded={setup} onClick={() => setSetup(value => !value)}>
            {(() => {
              const count = testAccounts.filter(a => a.username.trim() && a.password).length;
              return count > 0 ? `Run options (${count} account${count === 1 ? '' : 's'})` : 'Run options';
            })()}
          </Button>}
          {workspace && !busy && <Button type="button" variant="outline" size="sm"
            disabled={loadingHistory || !!historyAction || !request.trim()}
            onClick={() => void submitRequest(request, true)}>Run browser QA</Button>}
          {busy
            ? <Button type="button" variant="outline" data-testid="project-chat-stop" disabled={stopping} onClick={stopRun}><Square className="size-4" />{stopping ? 'Stopping…' : 'Stop'}</Button>
            : <Button className="ml-auto" type="submit" data-testid="project-chat-send" aria-label="Send message" disabled={loadingHistory || !!historyAction || !request.trim()}><ArrowUp className="size-4" /> Send</Button>}
        </div>
      </form>}
      </div>
    </div>
    {inspecting && latestWorkflow && <aside aria-label="Evidence inspector" className="min-h-0 min-w-0 overflow-y-auto rounded-xl border border-border bg-card p-3 lg:w-[22rem] lg:max-w-[40vw] lg:resize-x">
      <div className="mb-2 flex items-center justify-between"><h2 className="text-sm font-semibold">Evidence inspector</h2><Button variant="ghost" size="sm" onClick={() => setInspecting(false)}>Close</Button></div>
      <WorkflowResult workflow={latestWorkflow} />
    </aside>}
    <ConfirmAction
      open={clearAllOpen}
      title="Clear all chats?"
      label="Clear all chats"
      busy={clearAllBusy}
      error={clearAllError}
      close={() => { if (!clearAllBusy) setClearAllOpen(false); }}
      description={<><p>This permanently deletes all saved chats and conversation history for this project.</p><p>Source files, defects, and imported reports stay available.</p></>}
      confirm={() => {
        if (clearAllBusy) return;
        setClearAllBusy(true);
        setClearAllError('');
        void invokeIpc<number>('ipc_clear_all_workspace_chats', { workspaceId: workspace?.id ?? null })
          .then(() => {
            try { localStorage.removeItem(historyKey); } catch { /* ignore */ }
            setArchive([]);
            setTurns([]);
            setConversationId(crypto.randomUUID());
            setClearAllOpen(false);
          })
          .catch(err => setClearAllError(String(err)))
          .finally(() => setClearAllBusy(false));
      }}
    />
  </section>;
}
