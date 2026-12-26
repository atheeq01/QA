import * as React from 'react';
import { Bug, Copy, Download, Plus, Send, ShieldCheck } from 'lucide-react';
import { toast } from 'sonner';
import {
  Badge,
  Button,
  Card,
  CardContent,
  CardHeader,
  EmptyState,
  Input,
  Label,
  ModalDialog,
  Page,
  PageHeader,
  SelectNative,
  SlideDrawer,
  StatCard,
  Textarea,
} from '@/components/ui/primitives';
import {
  invokeIpc,
  type BugSheetExport,
  type ConnectorInfo,
  type DefectItem,
  type NotifyPreviewTicket,
} from '@/lib/ipc';
import { formatShortTime } from '@/lib/utils';
import { JiraVerification } from './JiraVerification';

export interface BugDraft {
  title: string;
  severity: 'critical' | 'high' | 'medium' | 'low';
  expected: string;
  actual: string;
  fileRef?: string;
  caseId?: string;
  runId?: string;
  evidenceNote?: string;
}

export function DefectsView({
  repositoryId,
  initialDraft,
  onConsumeDraft,
  onRunTest,
}: {
  repositoryId?: string;
  initialDraft?: BugDraft | null;
  onConsumeDraft?: () => void;
  onRunTest?: () => void;
} = {}) {
  const [defects, setDefects] = React.useState<DefectItem[]>([]);
  const [connectors, setConnectors] = React.useState<ConnectorInfo[]>([]);
  const [loadError, setLoadError] = React.useState<string | null>(null);
  const [loading, setLoading] = React.useState(false);
  const [sevFilter, setSevFilter] = React.useState('all');
  const [statusFilter, setStatusFilter] = React.useState('all');
  const [query, setQuery] = React.useState('');
  const [selected, setSelected] = React.useState<DefectItem | null>(null);
  const [showCreate, setShowCreate] = React.useState(false);
  const [showJira, setShowJira] = React.useState(false);
  const [exportData, setExportData] = React.useState<BugSheetExport | null>(null);

  // New defect form
  const [title, setTitle] = React.useState('');
  const [severity, setSeverity] = React.useState<'critical' | 'high' | 'medium' | 'low'>('high');
  const [agentSource, setAgentSource] = React.useState('qa');
  const [expected, setExpected] = React.useState('');
  const [actual, setActual] = React.useState('');
  const [codeSuggestion, setCodeSuggestion] = React.useState('');
  const [fileRef, setFileRef] = React.useState('');
  const [draftMeta, setDraftMeta] = React.useState<{ caseId?: string; runId?: string; evidenceNote?: string } | null>(null);
  const [saving, setSaving] = React.useState(false);
  const savingRef = React.useRef(false);

  function resetCreateForm() {
    setTitle('');
    setSeverity('high');
    setAgentSource('qa');
    setExpected('');
    setActual('');
    setCodeSuggestion('');
    setFileRef('');
    setDraftMeta(null);
  }

  function openCreateModal() {
    resetCreateForm();
    setShowCreate(true);
  }

  function closeCreateModal() {
    if (savingRef.current) return;
    setShowCreate(false);
    resetCreateForm();
  }

  React.useEffect(() => {
    if (!initialDraft) return;
    setTitle(initialDraft.title);
    setSeverity(initialDraft.severity);
    setAgentSource('qa');
    setExpected(initialDraft.expected);
    setActual(initialDraft.actual);
    setCodeSuggestion('');
    setFileRef(initialDraft.fileRef ?? '');
    setDraftMeta(
      initialDraft.caseId || initialDraft.runId || initialDraft.evidenceNote
        ? { caseId: initialDraft.caseId, runId: initialDraft.runId, evidenceNote: initialDraft.evidenceNote }
        : null
    );
    setShowCreate(true);
    onConsumeDraft?.();
  }, [initialDraft, onConsumeDraft]);

  // Human-confirmed notification dialog
  const [showNotify, setShowNotify] = React.useState(false);
  const [connectorId, setConnectorId] = React.useState('');
  const [notifyNote, setNotifyNote] = React.useState('');
  const [ticket, setTicket] = React.useState<NotifyPreviewTicket | null>(null);

  async function refresh() {
    setLoading(true);
    setLoadError(null);
    try {
      const [list, conns] = await Promise.all([
        invokeIpc<DefectItem[]>('ipc_defects_list', {}),
        invokeIpc<ConnectorInfo[]>('ipc_connectors_list'),
      ]);
      setDefects(list);
      setConnectors(conns);
      if (!connectorId && conns[0]) setConnectorId(conns[0].id);
    } catch (err) {
      setLoadError(String(err));
    } finally {
      setLoading(false);
    }
  }

  React.useEffect(() => {
    void refresh();
  }, []);

  const filtered = defects.filter((d) => {
    if (sevFilter !== 'all' && d.severity !== sevFilter) return false;
    if (statusFilter !== 'all' && d.status !== statusFilter) return false;
    const q = query.trim().toLowerCase();
    if (
      q &&
      !`${d.id} ${d.title} ${d.app_name} ${d.branch} ${d.agent_source} ${d.file_ref ?? ''}`
        .toLowerCase()
        .includes(q)
    ) {
      return false;
    }
    return true;
  });

  async function handleCreate(e: React.FormEvent) {
    e.preventDefault();
    if (savingRef.current) return;
    if (!title.trim()) return;
    if (!expected.trim() || !actual.trim()) {
      toast.error('Enter the expected and observed behavior.');
      return;
    }
    savingRef.current = true;
    setSaving(true);
    try {
      const created = await invokeIpc<DefectItem>('ipc_defect_record', {
        title: title.trim(),
        severity,
        agentSource,
        expected: expected.trim(),
        actual: actual.trim(),
        codeSuggestion: codeSuggestion.trim(),
        fileRef: fileRef.trim() || null,
      });
      toast.success(
        created.recurrence_count > 1
          ? `Deduplicated into ${created.id} (seen ${created.recurrence_count}x)`
          : `Recorded defect ${created.id}`
      );
      setShowCreate(false);
      resetCreateForm();
      await refresh();
    } catch (err) {
      toast.error(String(err));
    } finally {
      savingRef.current = false;
      setSaving(false);
    }
  }

  async function handleUpdateStatus(id: string, status: string) {
    try {
      const updated = await invokeIpc<DefectItem>('ipc_defect_update_status', {
        id,
        status,
      });
      setSelected(updated);
      await refresh();
      toast.success(`${id} marked ${status}`);
    } catch (err) {
      toast.error(String(err));
    }
  }

  async function handleExportBugSheet() {
    try {
      const res = await invokeIpc<BugSheetExport>('ipc_defects_export', {
        severity: sevFilter === 'all' ? null : sevFilter,
        status: statusFilter === 'all' ? null : statusFilter,
      });
      setExportData(res);
      toast.success(`Exported HTML, Markdown & CSV reports to ${res.saved_html_path}`);
    } catch (err) {
      toast.error(String(err));
    }
  }

  async function handlePrepareNotify() {
    if (!connectorId) {
      toast.error('Configure a Teams / Webhook connector in Settings first.');
      return;
    }
    try {
      const ids = selected ? [selected.id] : filtered.slice(0, 10).map((d) => d.id);
      const preview = await invokeIpc<NotifyPreviewTicket>('ipc_prepare_notify', {
        connectorId,
        title: selected
          ? `QA Forge Defect ${selected.id}: ${selected.title}`
          : `QA Forge Defect Summary (${ids.length} items)`,
        summaryMarkdown:
          notifyNote.trim() ||
          (selected
            ? `Severity: ${selected.severity.toUpperCase()}\nExpected: ${selected.expected}\nActual: ${selected.actual}`
            : `Exported ${ids.length} deduplicated defects from QA Forge Studio.`),
        defectIds: ids,
      });
      setTicket(preview);
    } catch (err) {
      toast.error(String(err));
    }
  }

  async function handleConfirmNotify() {
    if (!ticket) return;
    setTicket(null);
    try {
      await invokeIpc('ipc_confirm_notify', { token: ticket.token });
      toast.success(`Notification sent via ${ticket.connector_name}`);
      setShowNotify(false);
      await refresh();
    } catch (err) {
      toast.error(String(err));
    }
  }

  function sevVariant(sev: string) {
    if (sev === 'critical' || sev === 'high') return 'destructive' as const;
    if (sev === 'medium') return 'warning' as const;
    return 'secondary' as const;
  }

  return (
    <Page>
      <PageHeader
        title="Bugs"
        description="Record, review, and track bugs found during testing."
        actions={
          <>
            <Button onClick={openCreateModal}>
              <Plus className="size-3.5" />
              Report bug
            </Button>
            <Button variant="outline" onClick={() => setShowJira((prev) => !prev)}>
              {showJira ? 'Hide Jira import' : 'Import from Jira'}
            </Button>
            <Button variant="outline" onClick={handleExportBugSheet}>
              <Download className="size-3.5" />
              Export
            </Button>
            <Button
              variant="outline"
              onClick={() => {
                setTicket(null);
                setShowNotify(true);
              }}
            >
              <Send className="size-3.5" />
              Notify preview
            </Button>
          </>
        }
      />

      {showJira && <JiraVerification repositoryId={repositoryId} />}

      {/* KPI Row */}
      <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-4">
        <StatCard
          label="Open"
          value={defects.filter((d) => d.status === 'open' || d.status === 'triaged').length}
          hint={`${defects.length} recorded`}
        />
        <StatCard
          label="Critical & High"
          value={defects.filter((d) => d.severity === 'critical' || d.severity === 'high').length}
          hint="High-priority severity"
        />
        <StatCard
          label="With Suggested Fix"
          value={defects.filter((d) => Boolean(d.code_suggestion.trim())).length}
          hint="Copyable remediation patches"
        />
        <StatCard
          label="Resolved / Fixed"
          value={defects.filter((d) => d.status === 'fixed' || d.status === 'resolved').length}
          hint="Verified closed"
        />
      </div>

      {exportData && (
        <Card className="border-primary/30 bg-primary/5">
          <CardContent className="pt-4 flex flex-wrap items-center justify-between gap-2 text-xs">
            <div>
              <span className="font-semibold">Bug Sheet Artifacts Saved: </span>
              <span className="font-mono">{exportData.saved_html_path}</span> ·{' '}
              <span className="font-mono">{exportData.saved_csv_path}</span>
            </div>
            <Button
              size="sm"
              variant="outline"
              onClick={() => {
                void navigator.clipboard.writeText(exportData.markdown);
                toast.success('Bug sheet copied');
              }}
            >
              <Copy className="size-3" /> Copy Markdown
            </Button>
          </CardContent>
        </Card>
      )}

      {/* Filter Bar + Table */}
      <Card>
        <CardHeader>
          <div className="flex flex-wrap items-center gap-2">
            <Input
              className="max-w-xs"
              aria-label="Search bugs"
              placeholder="Search ID, title, file, source..."
              value={query}
              onChange={(e) => setQuery(e.target.value)}
            />
            <SelectNative aria-label="Filter by severity" value={sevFilter} onChange={(e) => setSevFilter(e.target.value)}>
              <option value="all">All Severities</option>
              <option value="critical">Critical</option>
              <option value="high">High</option>
              <option value="medium">Medium</option>
              <option value="low">Low</option>
            </SelectNative>
            <SelectNative aria-label="Filter by status" value={statusFilter} onChange={(e) => setStatusFilter(e.target.value)}>
              <option value="all">All Statuses</option>
              <option value="open">Open</option>
              <option value="triaged">Triaged</option>
              <option value="notified">Notified</option>
              <option value="fixed">Fixed</option>
              <option value="resolved">Resolved</option>
              <option value="false_positive">False Positive</option>
            </SelectNative>
          </div>
        </CardHeader>
        <CardContent>
          {loadError ? (
            <EmptyState
              icon={Bug}
              title="Unable to load bugs"
              description={loadError}
              action={<Button variant="outline" size="sm" disabled={loading} onClick={() => void refresh()}>Try again</Button>}
            />
          ) : defects.length === 0 ? (
            <EmptyState
              icon={Bug}
              title="No bugs recorded yet"
              description="Run a test or report an issue manually."
              action={
                <div className="flex flex-wrap justify-center gap-2">
                  {onRunTest && <Button variant="outline" size="sm" onClick={onRunTest}>Run a test</Button>}
                  <Button size="sm" onClick={openCreateModal}><Plus className="size-3.5" /> Report bug</Button>
                </div>
              }
            />
          ) : filtered.length === 0 ? (
            <EmptyState
              icon={Bug}
              title="No matching bugs"
              description="No bugs match the current search or filters."
              action={<Button variant="outline" size="sm" onClick={() => { setQuery(''); setSevFilter('all'); setStatusFilter('all'); }}>Clear filters</Button>}
            />
          ) : (
            <div className="overflow-x-auto">
              <table className="w-full text-left text-xs border-collapse">
                <thead>
                  <tr className="border-b border-border text-[11px] uppercase text-muted-foreground">
                    <th className="py-2 pr-3">ID</th>
                    <th className="py-2 pr-3">Severity</th>
                    <th className="py-2 pr-3">Title &amp; File</th>
                    <th className="py-2 pr-3">Source</th>
                    <th className="py-2 pr-3">Seen</th>
                    <th className="py-2 pr-3">Status</th>
                    <th className="py-2 text-right">Last Seen</th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-border">
                  {filtered.map((d) => (
                    <tr
                      key={d.id}
                      onClick={() => setSelected(d)}
                      className="cursor-pointer hover:bg-muted/50"
                    >
                      <td className="py-2.5 pr-3 font-mono font-medium">{d.id}</td>
                      <td className="py-2.5 pr-3">
                        <Badge variant={sevVariant(d.severity)}>{d.severity}</Badge>
                      </td>
                      <td className="py-2.5 pr-3">
                        <div className="font-medium text-foreground">{d.title}</div>
                        {d.file_ref && (
                          <div className="font-mono text-[11px] text-muted-foreground">{d.file_ref}</div>
                        )}
                      </td>
                      <td className="py-2.5 pr-3">
                        <Badge variant="outline">@{d.agent_source}</Badge>
                      </td>
                      <td className="py-2.5 pr-3 font-mono">{d.recurrence_count}x</td>
                      <td className="py-2.5 pr-3">
                        <Badge variant={d.status === 'fixed' || d.status === 'resolved' ? 'success' : 'secondary'}>
                          {d.status}
                        </Badge>
                      </td>
                      <td className="py-2.5 text-right text-muted-foreground font-mono">
                        {formatShortTime(d.last_seen_ms)}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </CardContent>
      </Card>

      {/* Slide-Over Defect Detail Drawer */}
      <SlideDrawer
        open={Boolean(selected)}
        onClose={() => setSelected(null)}
        title={selected ? `${selected.id} · ${selected.title}` : ''}
        subtitle={selected ? `SHA-256 ${selected.fingerprint.slice(0, 16)} · @${selected.agent_source}` : ''}
      >
        {selected && (
          <>
            <div className="flex flex-wrap items-center gap-2">
              <Badge variant={sevVariant(selected.severity)}>{selected.severity}</Badge>
              <Badge variant="secondary">Seen {selected.recurrence_count}x</Badge>
              <SelectNative
                value={selected.status}
                onChange={(e) => void handleUpdateStatus(selected.id, e.target.value)}
              >
                <option value="open">Open</option>
                <option value="triaged">Triaged</option>
                <option value="notified" disabled>Notified</option>
                <option value="fixed">Fixed</option>
                <option value="resolved">Resolved</option>
                <option value="false_positive">False Positive</option>
              </SelectNative>
            </div>

            <div className="grid gap-2 rounded-lg border border-border bg-muted/30 p-3 text-xs">
              <div>
                <span className="font-semibold">Expected: </span>
                <span>{selected.expected}</span>
              </div>
              <div>
                <span className="font-semibold text-destructive">Actual: </span>
                <span>{selected.actual}</span>
              </div>
              {selected.file_ref && (
                <div>
                  <span className="font-semibold">File Reference: </span>
                  <span className="font-mono">{selected.file_ref}</span>
                </div>
              )}
            </div>

            {selected.code_suggestion && (
              <div className="space-y-1.5">
                <div className="flex items-center justify-between">
                  <Label>Suggested patch</Label>
                  <Button
                    size="sm"
                    variant="ghost"
                    onClick={() => {
                      void navigator.clipboard.writeText(selected.code_suggestion);
                      toast.success('Copied patch');
                    }}
                  >
                    <Copy className="size-3" /> Copy
                  </Button>
                </div>
                <pre className="overflow-x-auto rounded-lg border border-border bg-background p-3 font-mono text-[11px]">
                  {selected.code_suggestion}
                </pre>
              </div>
            )}

            <div className="pt-2">
              <Button
                onClick={() => {
                  setTicket(null);
                  setShowNotify(true);
                }}
              >
                <Send className="size-3.5" />
                Dispatch {selected.id} to Engineer on Teams / Webhook
              </Button>
            </div>
          </>
        )}
      </SlideDrawer>

      {/* Log Defect Modal */}
      <ModalDialog
        open={showCreate}
        onClose={closeCreateModal}
        title="New defect"
        description="Studio removes detected secrets and uses SHA-256 to identify duplicates."
      >
        <form id="create-defect-form" onSubmit={handleCreate} className="space-y-3">
          <div className="space-y-1">
            <Label>Title</Label>
            <Input value={title} onChange={(e) => setTitle(e.target.value)} required />
          </div>
          <div className="grid grid-cols-2 gap-2">
            <div className="space-y-1">
              <Label>Severity</Label>
              <SelectNative
                className="w-full"
                value={severity}
                onChange={(e) => setSeverity(e.target.value as typeof severity)}
              >
                <option value="critical">Critical</option>
                <option value="high">High</option>
                <option value="medium">Medium</option>
                <option value="low">Low</option>
              </SelectNative>
            </div>
            <div className="space-y-1">
              <Label>Source</Label>
              <SelectNative
                className="w-full"
                value={agentSource}
                onChange={(e) => setAgentSource(e.target.value)}
              >
                <option value="qa">@qa</option>
                <option value="qe">@qe</option>
                <option value="review">@review</option>
                <option value="security">@security</option>
                <option value="api">@api</option>
                <option value="oracle">@oracle</option>
              </SelectNative>
            </div>
          </div>
          <div className="space-y-1">
            <Label>File or line (optional)</Label>
            <Input
              value={fileRef}
              onChange={(e) => setFileRef(e.target.value)}
              placeholder="src/browser/act.rs:142"
            />
          </div>
          <div className="space-y-1">
            <Label>Expected behavior</Label>
            <Input value={expected} onChange={(e) => setExpected(e.target.value)} required />
          </div>
          <div className="space-y-1">
            <Label>Observed behavior</Label>
            <Textarea value={actual} onChange={(e) => setActual(e.target.value)} rows={2} required />
          </div>
          <div className="space-y-1">
            <Label>Suggested patch (optional)</Label>
            <Textarea
              value={codeSuggestion}
              onChange={(e) => setCodeSuggestion(e.target.value)}
              rows={3}
              className="font-mono"
            />
          </div>
          {draftMeta && (
            <div className="rounded-lg border border-border bg-muted/40 p-2.5 text-[11px] text-muted-foreground space-y-0.5">
              {draftMeta.caseId && <div><strong className="text-foreground">Case ID:</strong> {draftMeta.caseId}</div>}
              {draftMeta.runId && <div><strong className="text-foreground">Run ID:</strong> {draftMeta.runId}</div>}
              {draftMeta.evidenceNote && <div><strong className="text-foreground">Evidence reference:</strong> {draftMeta.evidenceNote} (screenshots are not attached automatically)</div>}
            </div>
          )}
          <div className="flex justify-end gap-2 pt-2">
            <Button type="button" variant="outline" disabled={saving} onClick={closeCreateModal}>
              Cancel
            </Button>
            <Button type="submit" disabled={saving}>
              {saving ? 'Saving...' : 'Save bug'}
            </Button>
          </div>
        </form>
      </ModalDialog>

      {/* Human-Confirmed Teams / Webhook Dispatch Modal */}
      <ModalDialog
        open={showNotify}
        onClose={() => setShowNotify(false)}
        title="Send a notification"
        description="Review the destination and message before sending. Studio uses DPAPI to protect the connector URL."
        footer={
          !ticket ? (
            <>
              <Button variant="outline" onClick={() => setShowNotify(false)}>
                Cancel
              </Button>
              <Button onClick={() => void handlePrepareNotify()}>
                <ShieldCheck className="size-3.5" />
                Verify Secret Gate &amp; Preview Payload
              </Button>
            </>
          ) : (
            <>
              <Button variant="outline" onClick={() => setTicket(null)}>
                Back
              </Button>
              <Button onClick={() => void handleConfirmNotify()}>
                <Send className="size-3.5" />
                Confirm &amp; Send Now ({ticket.expires_in_secs}s)
              </Button>
            </>
          )
        }
      >
        {!ticket ? (
          <div className="space-y-3">
            <div className="space-y-1">
              <Label>Connector</Label>
              <SelectNative
                className="w-full"
                value={connectorId}
                onChange={(e) => setConnectorId(e.target.value)}
              >
                {connectors.length === 0 && <option value="">No connectors configured yet (see Settings)</option>}
                {connectors.map((c) => (
                  <option key={c.id} value={c.id}>
                    {c.name} ({c.kind}) {c.has_secret ? '· DPAPI Ready' : '· Missing URL'}
                  </option>
                ))}
              </SelectNative>
            </div>
            <div className="space-y-1">
              <Label>Note</Label>
              <Textarea
                value={notifyNote}
                onChange={(e) => setNotifyNote(e.target.value)}
                placeholder="Optional note for the assignee"
              />
            </div>
          </div>
        ) : (
          <div className="space-y-2 text-xs">
            <Badge variant="success">Secret Masking Gate Passed · Single-Use Token #{ticket.token}</Badge>
            <p className="text-muted-foreground">
              Payload for <strong>{ticket.connector_name}</strong> at {ticket.destination_origin}
            </p>
            <pre className="max-h-56 overflow-auto rounded-lg border border-border bg-background p-3 font-mono text-[11px]">
              {ticket.payload_preview_json}
            </pre>
          </div>
        )}
      </ModalDialog>
    </Page>
  );
}
