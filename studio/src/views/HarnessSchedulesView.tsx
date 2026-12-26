import * as React from 'react';
import { CalendarClock, CheckCircle2, Download, FileText, FolderOpen, Play, ShieldCheck, Upload } from 'lucide-react';
import { toast } from 'sonner';
import {
  Badge,
  Button,
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
  Input,
  Label,
  ModalDialog,
  Page,
  PageHeader,
  SelectNative,
  Textarea,
} from '@/components/ui/primitives';
import { invokeIpc } from '@/lib/ipc';
import { downloadTextFile } from '@/lib/utils';
import { WorkflowCheckpoints } from './WorkflowCheckpoints';

interface WorkspaceRule {
  id: string;
  revision: number;
  target: string;
  statement: string;
  owner: string | null;
  origin: string;
  locator: string;
  state: string;
  cases: string[];
}

interface ExportSummary {
  directory: string;
  verified: number;
  approved: number;
  ba: string;
  qa: string;
  matrix: string;
}

interface OrderRuleReview {
  rule: {
    rule_id: string;
    version: number;
    ba_version: string;
    story_id: string;
    source: string;
    open_questions: string[];
    worked_examples: unknown[];
    outputs: Record<string, unknown>;
  };
  rule_hash: string;
  statement: string;
  previous_statement: string | null;
  approved: boolean;
  blocked_reason: string | null;
}

interface GraphSyncReport {
  commit: string;
  graph_revision: string;
  nodes: number;
  edges: number;
  blocked_rules: string[];
  stale_rules: string[];
  stale_tests: string[];
  stale_evidence: string[];
}

function OrderRuleCard() {
  const [review, setReview] = React.useState<OrderRuleReview | null>(null);
  const [error, setError] = React.useState('');
  const [busy, setBusy] = React.useState(false);
  const [sync, setSync] = React.useState<GraphSyncReport | null>(null);

  async function load() {
    try {
      setReview(await invokeIpc<OrderRuleReview>('ipc_order_rule_review'));
      setError('');
    } catch (err) {
      setError(String(err));
    }
  }

  React.useEffect(() => { void load(); }, []);

  async function approve(current: OrderRuleReview) {
    setBusy(true);
    try {
      setReview(await invokeIpc<OrderRuleReview>('ipc_approve_order_rule', {
        revision: current.rule.version,
        ruleHash: current.rule_hash,
      }));
      setSync(null);
      setError('');
    } catch (err) {
      const message = String(err);
      await load();
      setError(message);
    } finally {
      setBusy(false);
    }
  }

  async function syncKnowledgeGraph() {
    setBusy(true);
    setError('');
    try {
      setSync(await invokeIpc<GraphSyncReport>('ipc_sync_knowledge_graph', { workspace: 'synthetic-billing' }));
    } catch (err) {
      setSync(null);
      setError(String(err));
    } finally {
      setBusy(false);
    }
  }

  return (
    <Card>
      <CardHeader>
        <CardTitle>BA Workspace</CardTitle>
        <CardDescription>Review the business rule used by the synthetic order check.</CardDescription>
      </CardHeader>
      <CardContent className="space-y-3 text-sm">
        {review && <>
          <div className="flex flex-wrap items-center gap-2">
            <strong>{review.rule.rule_id} · Revision {review.rule.version}</strong>
            <Badge variant={review.approved ? 'success' : 'warning'}>
              {review.approved ? 'Eligible for QA' : 'Blocked'}
            </Badge>
          </div>
          <p className="text-muted-foreground">{review.rule.ba_version} · {review.rule.story_id}</p>
          {review.previous_statement && review.previous_statement !== review.statement && (
            <p><strong>Previous revision</strong><br />{review.previous_statement}</p>
          )}
          <blockquote className="border-l-2 border-border pl-3">{review.statement}</blockquote>
          <p className="break-words font-mono text-xs">{review.rule.source}</p>
          <details>
            <summary className="cursor-pointer">Calculation and worked examples</summary>
            <pre className="mt-2 max-h-64 overflow-auto rounded border border-border p-2 text-xs">
              {JSON.stringify({ calculation: review.rule.outputs, examples: review.rule.worked_examples }, null, 2)}
            </pre>
          </details>
          {review.rule.open_questions.map((question) => <p key={question}>{question}</p>)}
          {review.blocked_reason && <p>{review.blocked_reason}</p>}
          <details className="text-xs text-muted-foreground">
            <summary className="cursor-pointer font-medium">Details (rule hash &amp; source)</summary>
            <p className="mt-1 break-all font-mono">{review.rule_hash}</p>
          </details>
          <Button disabled={busy || review.approved || review.rule.open_questions.length > 0}
            onClick={() => void approve(review)}>
            Review in native approval dialog
          </Button>
        </>}
        <Button variant="outline" disabled={busy || !review} onClick={() => void syncKnowledgeGraph()}>
          Validate &amp; Sync Knowledge Graph
        </Button>
        {sync && (
          <div role="status" className="space-y-1 border-t border-border pt-3">
            <p>{sync.nodes} nodes · {sync.edges} links</p>
            <p className="break-all font-mono text-xs">Graph {sync.graph_revision}</p>
            {sync.blocked_rules.length > 0 && <p>Approval required for {sync.blocked_rules.join(', ')}.</p>}
            {sync.stale_rules.length > 0 && <p>Stale rule mappings for {sync.stale_rules.join(', ')}.</p>}
            {sync.stale_tests.length > 0 && <p>Tests needing review include {sync.stale_tests.join(', ')}.</p>}
            {sync.stale_evidence.length > 0 && <p>{sync.stale_evidence.length} prior evidence records are stale.</p>}
          </div>
        )}
        {error && <p role="alert">{error}</p>}
      </CardContent>
    </Card>
  );
}

interface PilotReportLite {
  release_verdict: string;
  platform_capabilities: { platform_id: string; support_status: string; known_limits: string }[];
  verdict_reason_codes: string[];
}

export function HarnessSchedulesView() {
  const [section, setSection] = React.useState<'rules' | 'schedules'>('rules');
  const [workspace, setWorkspace] = React.useState('synthetic-billing');
  const [rules, setRules] = React.useState<WorkspaceRule[]>([]);
  const [selectedRuleKey, setSelectedRuleKey] = React.useState('');
  const [owner, setOwner] = React.useState('');
  const [statement, setStatement] = React.useState('');
  const [exportRes, setExportRes] = React.useState<ExportSummary | null>(null);
  const [pilot, setPilot] = React.useState<PilotReportLite | null>(null);
  const [schedId, setSchedId] = React.useState('nightly-smoke');
  const [schedMins, setSchedMins] = React.useState('60');
  const [busy, setBusy] = React.useState(false);
  const [showImportBa, setShowImportBa] = React.useState(false);
  const [baSourceName, setBaSourceName] = React.useState('BA_REPORT.md');
  const [baOwner, setBaOwner] = React.useState('BA Lead');
  const [baContent, setBaContent] = React.useState('');

  async function refresh() {
    try {
      const r = await invokeIpc<WorkspaceRule[]>('ipc_workspace_rules', { workspace });
      setRules(r);
    } catch {
      // ignore
    }
    try {
      const p = await invokeIpc<PilotReportLite>('ipc_load_evidence');
      setPilot(p);
    } catch {
      // ignore
    }
  }

  React.useEffect(() => {
    void refresh();
  }, [workspace]);

  const activeRule = rules.find((r) => `${r.id}@${r.revision}` === selectedRuleKey);

  function handleSelectRule(key: string) {
    setSelectedRuleKey(key);
    const hit = rules.find((r) => `${r.id}@${r.revision}` === key);
    setOwner(hit?.owner ?? '');
    setStatement(hit?.statement ?? '');
  }

  async function saveDraftOrApprove(approve: boolean) {
    if (!activeRule) return;
    setBusy(true);
    try {
      const changed = approve
        ? await invokeIpc<WorkspaceRule>('ipc_workspace_approve', {
            workspace,
            rule: activeRule.id,
            revision: activeRule.revision,
          })
        : await invokeIpc<WorkspaceRule>('ipc_workspace_save_draft', {
            workspace,
            rule: activeRule.id,
            revision: activeRule.revision,
            statement,
            owner,
          });
      setSelectedRuleKey(`${changed.id}@${changed.revision}`);
      toast.success(approve ? `Approved ${changed.id}@${changed.revision}` : 'Saved rule draft');
      await refresh();
    } catch (err) {
      toast.error(String(err));
    } finally {
      setBusy(false);
    }
  }

  async function handleExport(pdf: boolean) {
    setBusy(true);
    try {
      const res = await invokeIpc<ExportSummary>('ipc_workspace_export', { workspace, pdf });
      setExportRes(res);
      downloadTextFile(`${workspace}-QA.md`, res.qa);
      toast.success(`Exported reports to ${res.directory} (${res.verified}/${res.approved} verified)`);
    } catch (err) {
      toast.error(String(err));
    } finally {
      setBusy(false);
    }
  }

  async function handleOpenExportFolder(directory: string) {
    try {
      await invokeIpc('ipc_open_export_folder', { directory });
    } catch (err) {
      toast.error(String(err));
    }
  }

  async function handleImportBaFile(e: React.ChangeEvent<HTMLInputElement>) {
    const file = e.target.files?.[0];
    if (!file) return;
    setBaSourceName(file.name);
    const text = await file.text();
    setBaContent(text);
  }

  async function handleImportBaSubmit(e: React.FormEvent) {
    e.preventDefault();
    if (!baContent.trim()) {
      toast.error('Select a BA report file or paste the BA requirements first.');
      return;
    }
    setBusy(true);
    try {
      const res = await invokeIpc<{ imported_count: number; source_name: string }>('ipc_workspace_import_ba', {
        workspace,
        sourceName: baSourceName.trim() || 'BA_REPORT.md',
        owner: baOwner.trim() || 'BA Lead',
        content: baContent,
      });
      toast.success(`Imported ${res.imported_count} BA rule(s) from ${res.source_name} as Draft for approval`);
      setShowImportBa(false);
      setBaContent('');
      await refresh();
    } catch (err) {
      toast.error(String(err));
    } finally {
      setBusy(false);
    }
  }

  async function handleSaveSchedule(e: React.FormEvent) {
    e.preventDefault();
    const scheduleId = schedId.trim();
    const minutes = Number(schedMins);
    if (busy) return;
    if (!scheduleId || !Number.isInteger(minutes) || minutes < 5 || minutes > 10080) {
      toast.error('Enter a schedule ID and a whole-minute interval from 5 to 10,080.');
      return;
    }
    setBusy(true);
    try {
      await invokeIpc('ipc_harness_set_schedule', {
        workspace,
        scheduleId,
        minutes,
      });
      toast.success(`Configured ${scheduleId} to run every ${minutes} minutes.`);
    } catch (err) {
      toast.error(String(err));
    } finally {
      setBusy(false);
    }
  }

  async function handleTickSchedule() {
    setBusy(true);
    try {
      const out = await invokeIpc<{ status: string; run_id: string | null } | null>('ipc_harness_tick_schedule', {
        workspace,
        scheduleId: schedId.trim(),
      });
      if (out === null) {
        toast.info('The schedule is not due yet.');
      } else {
        const result = out.run_id ? `Run ${out.run_id}` : 'Scheduled run';
        if (out.status === 'passed') {
          toast.success(`${result} passed.`);
        } else {
          toast.warning(`${result} ended with status ${out.status}.`);
        }
      }
    } catch (err) {
      toast.error(String(err));
    } finally {
      setBusy(false);
    }
  }

  const releaseVerdict = pilot?.release_verdict;
  const releaseStatus = releaseVerdict === 'pass' ? 'success' : releaseVerdict === 'failed' ? 'destructive' : 'warning';

  return (
    <Page>
      <PageHeader
        title="Rules & Automation"
        badge={
          <div className="flex flex-wrap items-center gap-1.5">
            <Badge variant="outline">Demo workspaces</Badge>
            <Badge variant={releaseStatus}>
              Demo gate: {pilot?.release_verdict ?? 'pending'}
            </Badge>
          </div>
        }
        description="Explore demo business rules (what behavior a test verifies) and scheduled tests (when a saved check becomes due)."
        actions={
          <>
            <SelectNative aria-label="Demo workspace" value={workspace} onChange={(e) => setWorkspace(e.target.value)}>
              <option value="synthetic-billing">Demo: synthetic-billing</option>
              <option value="synthetic-ledger">Demo: synthetic-ledger</option>
            </SelectNative>
            <Button variant="secondary" disabled={busy} onClick={() => setShowImportBa(true)}>
              <Upload className="size-3.5" /> Import BA Report
            </Button>
            <Button variant="outline" disabled={busy} onClick={() => void handleExport(false)}>
              <FileText className="size-3.5" /> Export BA &amp; QA (.md)
            </Button>
            <Button disabled={busy} onClick={() => void handleExport(true)}>
              <ShieldCheck className="size-3.5" /> Export with QA PDF
            </Button>
          </>
        }
      />

      <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-border bg-card px-4 py-2.5 text-xs">
        <div className="flex items-center gap-2" role="tablist" aria-label="Rules and automation sections">
          <Button
            size="sm"
            role="tab"
            aria-selected={section === 'rules'}
            variant={section === 'rules' ? 'default' : 'ghost'}
            onClick={() => setSection('rules')}
          >
            Business Rules
          </Button>
          <Button
            size="sm"
            role="tab"
            aria-selected={section === 'schedules'}
            variant={section === 'schedules' ? 'default' : 'ghost'}
            onClick={() => setSection('schedules')}
          >
            Scheduled Tests
          </Button>
        </div>
        <p className="text-muted-foreground">
          Showing built-in demo workspace <strong className="text-foreground">{workspace}</strong>. Real project rules are not loaded here.
          {pilot?.verdict_reason_codes?.length ? ` · Gate reasons: ${pilot.verdict_reason_codes.join(', ')}` : ''}
        </p>
      </div>

      {exportRes && (
        <Card>
          <CardHeader>
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div>
                <CardTitle>Exported Reports ({exportRes.verified}/{exportRes.approved} verified)</CardTitle>
                <CardDescription className="font-mono text-xs break-all">{exportRes.directory}</CardDescription>
              </div>
              <div className="flex flex-wrap items-center gap-2">
                <Button size="sm" variant="outline" onClick={() => downloadTextFile(`${workspace}-BA.md`, exportRes.ba)}>
                  <Download className="size-3.5" /> BA.md
                </Button>
                <Button size="sm" variant="outline" onClick={() => downloadTextFile(`${workspace}-QA.md`, exportRes.qa)}>
                  <Download className="size-3.5" /> QA.md
                </Button>
                <Button size="sm" variant="outline" onClick={() => downloadTextFile(`${workspace}-coverage.md`, exportRes.matrix)}>
                  <Download className="size-3.5" /> coverage.md
                </Button>
                <Button size="sm" variant="secondary" onClick={() => void handleOpenExportFolder(exportRes.directory)}>
                  <FolderOpen className="size-3.5" /> Open Folder
                </Button>
              </div>
            </div>
          </CardHeader>
          <CardContent>
            <pre className="max-h-56 overflow-auto rounded-lg border border-border bg-background p-3 font-mono text-[11px]">
              {exportRes.matrix}
            </pre>
          </CardContent>
        </Card>
      )}

      {section === 'rules' && workspace === 'synthetic-billing' && rules.some((rule) => rule.id === 'ORD-01') && (
        <OrderRuleCard key={rules.find((rule) => rule.id === 'ORD-01')?.revision} />
      )}
      {section === 'rules' && workspace === 'synthetic-billing' && <WorkflowCheckpoints />}

      {section === 'rules' && (
        <Card>
          <CardHeader>
            <CardTitle>Rule revisions ({rules.length})</CardTitle>
            <CardDescription>Select a revision to review its linked tests and approval state.</CardDescription>
          </CardHeader>
          <CardContent className="space-y-3 text-xs">
            <SelectNative
              className="w-full"
              value={selectedRuleKey}
              onChange={(e) => handleSelectRule(e.target.value)}
            >
              <option value="">Select a rule revision...</option>
              {rules.map((r) => (
                <option key={`${r.id}-${r.revision}`} value={`${r.id}@${r.revision}`}>
                  {r.id}@{r.revision} · {r.state} ({r.target})
                </option>
              ))}
            </SelectNative>

            {activeRule && (
              <div className="space-y-2.5 rounded-lg border border-border p-3">
                <div className="flex items-center justify-between">
                  <span className="font-mono text-[11px] text-muted-foreground">
                    {activeRule.origin} · Cases: {activeRule.cases.join(', ') || 'None'}
                  </span>
                  <Badge variant={activeRule.state === 'approved' ? 'success' : 'warning'}>
                    {activeRule.state}
                  </Badge>
                </div>
                <div className="space-y-1">
                  <Label>Owner</Label>
                  <Input value={owner} onChange={(e) => setOwner(e.target.value)} />
                </div>
                <div className="space-y-1">
                  <Label>Rule statement</Label>
                  <Textarea
                    rows={3}
                    value={statement}
                    onChange={(e) => setStatement(e.target.value)}
                  />
                </div>
                <div className="flex gap-2">
                  <Button
                    size="sm"
                    disabled={busy}
                    onClick={() => void saveDraftOrApprove(false)}
                  >
                    Save Draft Revision
                  </Button>
                  {activeRule.state === 'draft' && activeRule.id !== 'ORD-01' && (
                    <Button
                      size="sm"
                      variant="secondary"
                      disabled={busy}
                      onClick={() => void saveDraftOrApprove(true)}
                    >
                      <CheckCircle2 className="size-3.5" /> Approve revision
                    </Button>
                  )}
                </div>
              </div>
            )}
          </CardContent>
        </Card>
      )}

      {section === 'schedules' && (
        <div className="grid gap-4 lg:grid-cols-2 lg:items-start">
          <Card>
            <CardHeader>
              <CardTitle className="flex items-center gap-1.5">
                <CalendarClock className="size-4 text-primary" />
                Scheduled Tests
              </CardTitle>
              <CardDescription>
                Set how often a saved check becomes due. Clicking “Run if due” checks the interval on request; checks do not run unattended in the background.
              </CardDescription>
            </CardHeader>
            <CardContent className="space-y-3 text-xs">
              <form onSubmit={handleSaveSchedule} className="grid grid-cols-3 gap-2 items-end">
                <div className="col-span-2 space-y-1">
                  <Label>Schedule ID</Label>
                  <Input value={schedId} onChange={(e) => setSchedId(e.target.value)} required maxLength={32} />
                </div>
                <div className="space-y-1">
                  <Label>Interval (min)</Label>
                  <Input
                    type="number"
                    min={5}
                    max={10080}
                    required
                    value={schedMins}
                    onChange={(e) => setSchedMins(e.target.value)}
                  />
                </div>
                <Button type="submit" size="sm" variant="outline" disabled={busy}>
                  Save schedule
                </Button>
                <Button
                  type="button"
                  size="sm"
                  className="col-span-2"
                  disabled={busy || !schedId.trim()}
                  onClick={() => void handleTickSchedule()}
                >
                  <Play className="size-3" /> Run if due
                </Button>
              </form>
            </CardContent>
          </Card>

          <Card>
            <CardHeader>
              <CardTitle>Platform support</CardTitle>
              <CardDescription>Based on evidence in .qa-data.</CardDescription>
            </CardHeader>
            <CardContent className="space-y-1.5 text-xs">
              {(pilot?.platform_capabilities ?? []).map((cap) => (
                <div
                  key={cap.platform_id}
                  className="flex flex-wrap items-center justify-between gap-2 border-b border-border py-2"
                >
                  <code className="[overflow-wrap:anywhere]">{cap.platform_id}</code>
                  <Badge variant={cap.support_status === 'verified' ? 'success' : 'secondary'}>
                    {cap.support_status}
                  </Badge>
                </div>
              ))}
              {!pilot && (
                <p className="text-muted-foreground">Run checks to collect platform evidence.</p>
              )}
            </CardContent>
          </Card>
        </div>
      )}

      <ModalDialog
        open={showImportBa}
        onClose={() => setShowImportBa(false)}
        title="Import BA Report (Source of Truth)"
        description="Upload a BA report (.md, .txt, .json) or paste business rules. Imported rules are saved as Draft for human approval before QA runs."
      >
        <form onSubmit={handleImportBaSubmit} className="space-y-3 text-xs">
          <div className="space-y-1">
            <Label htmlFor="ba-file-input">Choose BA report file</Label>
            <Input
              id="ba-file-input"
              type="file"
              accept=".md,.markdown,.txt,.json,.yaml,.yml"
              onChange={(e) => void handleImportBaFile(e)}
            />
          </div>
          <div className="grid gap-3 sm:grid-cols-2">
            <div className="space-y-1">
              <Label htmlFor="ba-source-name">Source / Document name</Label>
              <Input
                id="ba-source-name"
                value={baSourceName}
                onChange={(e) => setBaSourceName(e.target.value)}
                required
              />
            </div>
            <div className="space-y-1">
              <Label htmlFor="ba-owner-name">Accountable BA owner</Label>
              <Input
                id="ba-owner-name"
                value={baOwner}
                onChange={(e) => setBaOwner(e.target.value)}
                required
              />
            </div>
          </div>
          <div className="space-y-1">
            <Label htmlFor="ba-content">BA report content (Markdown, JSON, or bulleted rules)</Label>
            <Textarea
              id="ba-content"
              rows={8}
              value={baContent}
              onChange={(e) => setBaContent(e.target.value)}
              placeholder={"Example:\nBR-01: Orders of at least 10000 minor units receive a 10% discount.\nBR-02: Cancelled orders must not deduct inventory."}
              className="font-mono text-xs"
              required
            />
          </div>
          <div className="flex justify-end gap-2 pt-2">
            <Button type="button" variant="outline" onClick={() => setShowImportBa(false)}>
              Cancel
            </Button>
            <Button type="submit" disabled={busy}>
              <Upload className="size-3.5" /> Import as Source of Truth
            </Button>
          </div>
        </form>
      </ModalDialog>
    </Page>
  );
}
