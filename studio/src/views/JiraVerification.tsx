import React, { useCallback, useEffect, useMemo, useState } from 'react';
import { invokeIpc } from '@/lib/ipc';
import {
  Badge, Button, Card, CardContent, CardDescription, CardHeader, CardTitle,
  Input, Label, SelectNative, Textarea,
} from '@/components/ui/primitives';

interface Side {
  identity: { commit: string; artifact_sha256: string; run_id: string };
  artifact: string;
  evidence_sha256: string;
  cases: {
    name: string; expected_minor: number; ui_minor: number;
    api_minor: number; sqlite_minor: number; verdict: string;
  }[];
}

interface Run {
  run_id: string; revision: number; stage: string; status: string; detail: string;
  waiting_checkpoint: null | { kind: string; question: string; owner: string; requires_answer: boolean };
  escalation_deadline_ms: number | null;
  jira: {
    ticket: { key: string; title: string; description: string };
    triage: { suggestion: string; reason: string };
    confirmed: string | null;
    pair: { repository_id: string; baseline_commit: string; candidate_commit: string } | null;
    approved_story: string | null;
    draft_story: string | null;
    report: {
      verdict: 'Verified' | 'Failed' | 'UnableToVerify';
      recommendation: string; detail: string; baseline: Side | null; candidate: Side | null;
    } | null;
  };
}

interface FixtureContract {
  artifact_path: string;
  target: string;
  story_id: string;
  rule_hash: string;
  cases: string[];
}

const DISPOSITIONS = ['valid_defect', 'duplicate', 'works_as_designed', 'change_request', 'needs_more_info'] as const;
type Disposition = (typeof DISPOSITIONS)[number];

const verdictVariant = (v: string): 'default' | 'destructive' | 'secondary' =>
  v === 'Verified' || v === 'Pass' || v === 'pass' ? 'default' : v === 'Failed' || v === 'Fail' || v === 'fail' ? 'destructive' : 'secondary';

const isAllowed = (d: string, suggestion: string) => (d === 'valid_defect' || d === 'duplicate' ? d === suggestion : true);

const pickDisposition = (confirmed: string | null, suggestion: string): Disposition => {
  if (confirmed && (DISPOSITIONS as readonly string[]).includes(confirmed)) return confirmed as Disposition;
  if ((DISPOSITIONS as readonly string[]).includes(suggestion)) return suggestion as Disposition;
  return 'needs_more_info';
};

const errMsg = (e: unknown) => (e instanceof Error ? e.message : typeof e === 'string' ? e : 'Request failed');

function SideEvidence({ label, side }: { label: string; side: Side | null }) {
  if (!side) {
    return <div className="rounded border border-dashed p-2 text-xs text-muted-foreground"><strong>{label}:</strong> No evidence recorded.</div>;
  }
  return (
    <div className="rounded border p-2 space-y-1.5 text-xs min-w-0">
      <div className="flex items-center justify-between gap-2">
        <span className="font-semibold">{label}</span>
        <Badge variant="outline">{side.cases.length} cases</Badge>
      </div>
      <dl className="grid grid-cols-[auto_1fr] gap-x-2 gap-y-0.5 font-mono text-[11px]">
        {([['Commit', side.identity.commit], ['Build SHA-256', side.identity.artifact_sha256], ['Run ID', side.identity.run_id], ['Evidence', side.artifact], ['Evidence SHA-256', side.evidence_sha256]] as const).map(([k, v]) => (
          <React.Fragment key={k}>
            <dt className="text-muted-foreground">{k}</dt><dd className="break-all select-all">{v}</dd>
          </React.Fragment>
        ))}
      </dl>
      {side.cases.length > 0 && (
        <div className="overflow-x-auto border rounded">
          <table className="w-full text-[11px] border-collapse">
            <thead>
              <tr className="border-b bg-muted/40 text-left">
                <th className="p-1">Case</th><th className="p-1 text-right">Exp</th><th className="p-1 text-right">UI</th>
                <th className="p-1 text-right">API</th><th className="p-1 text-right">SQLite</th><th className="p-1">Verdict</th>
              </tr>
            </thead>
            <tbody>
              {side.cases.map((c) => (
                <tr key={c.name} className="border-b last:border-b-0">
                  <td className="p-1 font-mono break-all">{c.name}</td>
                  <td className="p-1 text-right font-mono">{c.expected_minor}</td>
                  <td className="p-1 text-right font-mono">{c.ui_minor}</td>
                  <td className="p-1 text-right font-mono">{c.api_minor}</td>
                  <td className="p-1 text-right font-mono">{c.sqlite_minor}</td>
                  <td className="p-1"><Badge variant={verdictVariant(c.verdict)}>{c.verdict}</Badge></td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </div>
  );
}

export function JiraVerification({ repositoryId }: { repositoryId?: string }) {
  const [runs, setRuns] = useState<Run[]>([]);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [rawJson, setRawJson] = useState('');
  const [disposition, setDisposition] = useState<Disposition>('needs_more_info');
  const [baseline, setBaseline] = useState('');
  const [candidate, setCandidate] = useState('');
  const [reporterNote, setReporterNote] = useState('');
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [contract, setContract] = useState<FixtureContract | null>(null);

  const selectedRun = useMemo(() => runs.find((r) => r.run_id === selectedId) ?? null, [runs, selectedId]);

  const selectRun = useCallback((run: Run, forceResetNote?: boolean) => {
    const changed = forceResetNote ?? selectedId !== run.run_id;
    setSelectedId(run.run_id);
    setContract(null);
    setDisposition(pickDisposition(run.jira.confirmed, run.jira.triage.suggestion));
    setBaseline(run.jira.pair?.baseline_commit ?? run.jira.report?.baseline?.identity.commit ?? '');
    setCandidate(run.jira.pair?.candidate_commit ?? run.jira.report?.candidate?.identity.commit ?? '');
    if (changed) setReporterNote('');
  }, [selectedId]);

  const mergeRun = useCallback((run: Run) => {
    setRuns((prev) => {
      const idx = prev.findIndex((r) => r.run_id === run.run_id);
      if (idx === -1) return [run, ...prev];
      const next = [...prev];
      next[idx] = run;
      return next;
    });
    selectRun(run);
  }, [selectRun]);

  const loadRuns = useCallback(async () => {
    setBusy('list'); setError(null);
    try {
      const list = await invokeIpc<Run[]>('ipc_jira_list');
      setRuns(list);
      const target = (selectedId && list.find((r) => r.run_id === selectedId)) || list[0] || null;
      if (target) selectRun(target); else setSelectedId(null);
    } catch (e) { setError(errMsg(e)); } finally { setBusy(null); }
  }, [selectedId, selectRun]);

  useEffect(() => { void loadRuns(); /* eslint-disable-next-line react-hooks/exhaustive-deps */ }, []);

  const runAction = async (name: string, fn: () => Promise<void>) => {
    setBusy(name); setError(null);
    try { await fn(); } catch (e) { setError(errMsg(e)); } finally { setBusy(null); }
  };

  const handleIntake = (e: React.FormEvent) => {
    e.preventDefault();
    if (!rawJson.trim()) return;
    void runAction('intake', async () => { mergeRun(await invokeIpc<Run>('ipc_jira_intake', { raw: rawJson.trim() })); setRawJson(''); });
  };

  const handleTriage = () => {
    if (!selectedRun) return;
    if (!isAllowed(disposition, selectedRun.jira.triage.suggestion)) {
      setError(`${disposition} can only be confirmed when suggested by triage.`);
      return;
    }
    void runAction('triage', async () => {
      mergeRun(await invokeIpc<Run>('ipc_jira_triage', { id: selectedRun.run_id, revision: selectedRun.revision, disposition }));
    });
  };

  const effectiveRepoId = selectedRun?.jira.pair?.repository_id || repositoryId?.trim() || '';
  const showVerify = Boolean(
    selectedRun && selectedRun.jira.confirmed === 'valid_defect' &&
    (selectedRun.status === 'ready' || selectedRun.status === 'waiting') && effectiveRepoId
  );
  const noteRequired = Boolean(selectedRun?.waiting_checkpoint?.requires_answer);
  const canVerify = Boolean(showVerify && baseline.trim() && candidate.trim() && (!noteRequired || reporterNote.trim()) && busy === null);

  const handleVerify = (e: React.FormEvent) => {
    e.preventDefault();
    if (!selectedRun || !effectiveRepoId) return;
    if (noteRequired && !reporterNote.trim()) { setError('Reporter note is required for this checkpoint.'); return; }
    void runAction('verify', async () => {
      mergeRun(await invokeIpc<Run>('ipc_jira_verify', {
        id: selectedRun.run_id, revision: selectedRun.revision,
        request: { repository_id: effectiveRepoId, baseline: baseline.trim(), candidate: candidate.trim(), reporter_note: reporterNote.trim() || null },
      }));
    });
  };

  const handleContract = () => {
    if (!selectedRun) return;
    void runAction('contract', async () => {
      setContract(await invokeIpc<FixtureContract>('ipc_jira_contract', { id: selectedRun.run_id, revision: selectedRun.revision }));
    });
  };

  const handleApproveRule = () => {
    if (!selectedRun || selectedRun.waiting_checkpoint?.kind !== 'ba_approval') return;
    void runAction('approve', async () => {
      await invokeIpc<unknown>('ipc_jira_approve_rule', { id: selectedRun.run_id, revision: selectedRun.revision });
      await loadRuns();
    });
  };

  return (
    <Card className="text-sm">
      <CardHeader className="py-3 px-4 flex flex-row flex-wrap items-center justify-between gap-2">
        <div>
          <CardTitle className="text-base">Jira Verification</CardTitle>
          <CardDescription className="text-xs">Intake, triage, and verify Jira defect pairs.</CardDescription>
        </div>
        <div className="flex items-center gap-2">
          <Badge variant="outline">{repositoryId?.trim() ? `repo: ${repositoryId.trim()}` : 'no workspace repo'}</Badge>
          <Button type="button" variant="outline" size="sm" onClick={() => void loadRuns()} disabled={busy !== null}>
            {busy === 'list' ? 'Refreshing...' : 'Refresh'}
          </Button>
        </div>
      </CardHeader>

      <CardContent className="px-4 pb-4 space-y-3">
        {error && <div role="alert" className="rounded border border-destructive px-3 py-2 text-xs text-destructive">{error}</div>}

        <div className="grid grid-cols-1 lg:grid-cols-12 gap-4">
          <div className="lg:col-span-4 space-y-3">
            <form onSubmit={handleIntake} className="space-y-2 border rounded p-3">
              <Label htmlFor="jira-intake-json" className="text-xs font-semibold">Minimal Jira JSON</Label>
              <Textarea
                id="jira-intake-json" rows={4} value={rawJson} onChange={(e) => setRawJson(e.target.value)}
                placeholder='{"key":"PROJ-123","title":"...","description":"...","issue_type":"Bug"}'
                className="font-mono text-xs" disabled={busy !== null}
              />
              <Button type="submit" size="sm" className="w-full" disabled={!rawJson.trim() || busy !== null}>
                {busy === 'intake' ? 'Intaking...' : 'Intake Ticket'}
              </Button>
            </form>

            <div className="border rounded p-3 space-y-2">
              <div className="text-xs font-semibold">Recent Runs ({runs.length})</div>
              <div className="space-y-1.5 max-h-72 overflow-y-auto">
                {runs.length === 0 ? <p className="text-xs text-muted-foreground">No runs found.</p> : runs.map((r) => (
                  <button
                    key={r.run_id} type="button"
                    onClick={() => { setError(null); selectRun(r); }}
                    className={`w-full text-left rounded border p-2 text-xs ${r.run_id === selectedRun?.run_id ? 'border-primary bg-muted/50' : ''}`}
                  >
                    <div className="flex items-center justify-between gap-1">
                      <span className="font-mono font-semibold">{r.jira.ticket.key}</span>
                      <div className="flex gap-1">
                        {r.jira.report && <Badge variant={verdictVariant(r.jira.report.verdict)}>{r.jira.report.verdict}</Badge>}
                        <Badge variant="secondary">{r.status}</Badge>
                      </div>
                    </div>
                    <div className="truncate mt-0.5">{r.jira.ticket.title}</div>
                    <div className="text-[11px] text-muted-foreground font-mono mt-0.5">{r.stage} | rev {r.revision}</div>
                  </button>
                ))}
              </div>
            </div>
          </div>

          <div className="lg:col-span-8 space-y-3">
            {!selectedRun ? (
              <p className="text-xs text-muted-foreground border rounded p-4">Select a run or submit minimal Jira JSON to begin.</p>
            ) : (
              <>
                <div className="border rounded p-3 space-y-1.5 text-xs">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <span className="font-semibold"><span className="font-mono mr-1.5">{selectedRun.jira.ticket.key}</span>{selectedRun.jira.ticket.title}</span>
                    <div className="flex items-center gap-1.5">
                      <Badge variant="outline">{selectedRun.stage}</Badge>
                      <Badge variant="secondary">{selectedRun.status}</Badge>
                      {selectedRun.jira.report && <Badge variant={verdictVariant(selectedRun.jira.report.verdict)}>{selectedRun.jira.report.verdict}</Badge>}
                    </div>
                  </div>
                  <div className="font-mono text-[11px] text-muted-foreground break-all">
                    run_id: {selectedRun.run_id} | rev {selectedRun.revision}
                  {selectedRun.escalation_deadline_ms !== null && ` | deadline: ${new Date(selectedRun.escalation_deadline_ms).toLocaleString()} (${selectedRun.escalation_deadline_ms})`}
                </div>
                {selectedRun.jira.ticket.description && <p className="text-muted-foreground whitespace-pre-wrap">{selectedRun.jira.ticket.description}</p>}
                {selectedRun.detail && <div className="font-mono text-[11px] bg-muted/40 rounded p-1.5">{selectedRun.detail}</div>}
              </div>

                {selectedRun.waiting_checkpoint && (
                  <div className="border rounded p-3 space-y-2 text-xs">
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <span className="font-semibold">Checkpoint: {selectedRun.waiting_checkpoint.kind}</span>
                      <div className="flex gap-1.5">
                        <Badge variant="outline">owner: {selectedRun.waiting_checkpoint.owner}</Badge>
                        {selectedRun.waiting_checkpoint.requires_answer && <Badge variant="secondary">requires answer</Badge>}
                      </div>
                    </div>
                    <p>{selectedRun.waiting_checkpoint.question}</p>
                    {selectedRun.jira.draft_story && <p className="rounded bg-muted p-2">Draft story · {selectedRun.jira.draft_story}</p>}
                    {selectedRun.waiting_checkpoint.kind === 'ba_approval' && (
                      <div className="space-y-2 pt-2 border-t">
                        <Button type="button" size="sm" onClick={handleApproveRule} disabled={busy !== null}>
                          {busy === 'approve' ? 'Approving...' : 'Approve Rule'}
                        </Button>
                      </div>
                    )}
                  </div>
                )}

                <div className="grid grid-cols-1 md:grid-cols-2 gap-3">
                  <div className="border rounded p-3 space-y-2 text-xs">
                    <div className="font-semibold">
                      Triage (suggested: {selectedRun.jira.triage.suggestion}{selectedRun.jira.confirmed ? `, confirmed: ${selectedRun.jira.confirmed}` : ''})
                    </div>
                    {selectedRun.jira.triage.reason && <p className="text-muted-foreground">{selectedRun.jira.triage.reason}</p>}
                    <Label htmlFor="jira-disposition" className="text-xs">Disposition</Label>
                    <SelectNative id="jira-disposition" value={disposition} onChange={(e) => setDisposition(e.target.value as Disposition)} disabled={busy !== null}>
                      {DISPOSITIONS.map((d) => (
                        <option key={d} value={d} disabled={!isAllowed(d, selectedRun.jira.triage.suggestion)}>{d}</option>
                      ))}
                    </SelectNative>
                    <Button type="button" size="sm" variant="outline" onClick={handleTriage} disabled={busy !== null || selectedRun.jira.confirmed !== null || selectedRun.status !== 'waiting' || !isAllowed(disposition, selectedRun.jira.triage.suggestion)}>
                      {busy === 'triage' ? 'Saving...' : 'Confirm Triage'}
                    </Button>
                  </div>

                  {showVerify && (
                    <form onSubmit={handleVerify} className="border rounded p-3 space-y-2 text-xs">
                      <div className="font-semibold">{selectedRun.jira.pair ? 'Pinned Pair Recheck' : 'Verify Pair'}</div>
                      <div className="font-mono text-[11px] text-muted-foreground break-all">repository_id: {effectiveRepoId}</div>
                      <div className="grid grid-cols-2 gap-2">
                        <div>
                          <Label htmlFor="jira-baseline" className="text-xs">Baseline</Label>
                          <Input id="jira-baseline" value={baseline} onChange={(e) => setBaseline(e.target.value)} className="font-mono text-xs" disabled={busy !== null} />
                        </div>
                        <div>
                          <Label htmlFor="jira-candidate" className="text-xs">Candidate</Label>
                          <Input id="jira-candidate" value={candidate} onChange={(e) => setCandidate(e.target.value)} className="font-mono text-xs" disabled={busy !== null} />
                        </div>
                      </div>
                      <div>
                        <Label htmlFor="jira-reporter-note" className="text-xs">Reporter note {noteRequired ? '(required)' : '(optional)'}</Label>
                        <Textarea id="jira-reporter-note" rows={2} value={reporterNote} onChange={(e) => setReporterNote(e.target.value)} required={noteRequired} className="text-xs" disabled={busy !== null} />
                      </div>
                      <Button type="submit" size="sm" className="w-full" disabled={!canVerify}>
                        {busy === 'verify' ? 'Verifying...' : selectedRun.jira.pair ? 'Recheck Pinned Pair' : 'Run Verification'}
                      </Button>
                    </form>
                  )}
                </div>

                {selectedRun.jira.confirmed === 'valid_defect' && (
                  <div className="border rounded p-3 space-y-2 text-xs">
                    {selectedRun.jira.approved_story && <p>Approved story {selectedRun.jira.approved_story}</p>}
                    {!effectiveRepoId && <p>Select a registered Git repository in QA Chat to verify a pair.</p>}
                    <Button type="button" size="sm" variant="outline" disabled={busy !== null} onClick={handleContract}>
                      Show fixture contract
                    </Button>
                    {contract && (
                      <dl className="grid grid-cols-[auto_1fr] gap-x-2 gap-y-1 break-all">
                        <dt>Artifact path</dt><dd className="font-mono">{contract.artifact_path}</dd>
                        <dt>Story</dt><dd>{contract.story_id}</dd>
                        <dt>Target</dt><dd>{contract.target}</dd>
                        <dt>Rule hash</dt><dd className="font-mono">{contract.rule_hash}</dd>
                        <dt>Required cases</dt><dd>{contract.cases.join(', ')}</dd>
                      </dl>
                    )}
                  </div>
                )}

                {selectedRun.jira.report && (
                  <div className="border rounded p-3 space-y-2 text-xs">
                    <div className="flex items-center justify-between gap-2">
                      <span className="font-semibold">Evidence & Verdict</span>
                      <Badge variant={verdictVariant(selectedRun.jira.report.verdict)}>{selectedRun.jira.report.verdict}</Badge>
                    </div>
                    {selectedRun.jira.report.recommendation && <p className="font-medium">{selectedRun.jira.report.recommendation}</p>}
                    {selectedRun.jira.report.detail && <p className="text-muted-foreground whitespace-pre-wrap">{selectedRun.jira.report.detail}</p>}
                    <div className="grid grid-cols-1 lg:grid-cols-2 gap-3">
                      <SideEvidence label="Baseline" side={selectedRun.jira.report.baseline} />
                      <SideEvidence label="Candidate" side={selectedRun.jira.report.candidate} />
                    </div>
                  </div>
                )}
              </>
            )}
          </div>
        </div>
      </CardContent>
    </Card>
  );
}
