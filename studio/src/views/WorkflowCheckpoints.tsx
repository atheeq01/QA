import * as React from 'react';
import { Badge, Button, Card, CardContent, CardDescription, CardHeader, CardTitle, Input, Label, SelectNative } from '@/components/ui/primitives';
import { invokeIpc } from '@/lib/ipc';

const entries = {
  repository: { label: 'Repository', reference: 'qa-forge-synthetic' },
  user_story: { label: 'User story', reference: 'ORD-01/order-submission' },
  jira_ticket: { label: 'Jira reference', reference: '' },
} as const;
type EntryKind = keyof typeof entries;

const statuses = {
  ready: 'Ready',
  waiting: 'Waiting for checkpoint',
  running: 'Running',
  evidence_collected: 'Evidence collected',
  failed: 'Failed',
  blocked: 'Blocked',
  unable_to_verify: 'Unable to verify',
} as const;

interface BusinessRun {
  run_id: string;
  revision: number;
  entry_point: { kind: EntryKind; reference: string };
  stage: string;
  status: keyof typeof statuses;
  waiting_checkpoint: {
    kind: string;
    question: string;
    owner: string;
    requires_answer: boolean;
  } | null;
  escalation_deadline_ms: number | null;
  retry_counts: Record<string, number>;
  bindings: Record<string, string | null>;
  responses: { checkpoint: string; answer: string; source: string; reviewed_revision: number; recorded_at_ms: number }[];
  evidence: { variation: string; status: string; artifact: string }[];
  detail: string;
}

const labels: Record<string, string> = {
  commit_id: 'Repository commit', ba_version: 'BA version', rule_hash: 'Approved rule hash',
  graph_revision: 'Graph revision', test_plan_id: 'Test plan', fixture_hash: 'Fixture hash', build_digest: 'Build digest',
};

function words(value: string) {
  return value.replaceAll('_', ' ');
}

export function WorkflowCheckpoints() {
  const [runs, setRuns] = React.useState<BusinessRun[]>([]);
  const [selected, setSelected] = React.useState('');
  const [kind, setKind] = React.useState<EntryKind>('repository');
  const [reference, setReference] = React.useState<string>(entries.repository.reference);
  const [busy, setBusy] = React.useState(false);
  const [error, setError] = React.useState('');
  const [now, setNow] = React.useState(Date.now);
  const [answer, setAnswer] = React.useState('');
  const run = runs.find((item) => item.run_id === selected) ?? runs[0];
  const expired = run?.escalation_deadline_ms != null && now >= run.escalation_deadline_ms;

  const mountedRef = React.useRef(true);
  const inFlightRef = React.useRef(false);
  React.useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const refresh = React.useCallback(async () => {
    if (inFlightRef.current) return;
    inFlightRef.current = true;
    try {
      const latest = await invokeIpc<BusinessRun[]>('ipc_business_runs');
      if (!mountedRef.current) return;
      setRuns((current) => {
        const revisions = new Map(current.map((item) => [item.run_id, item]));
        return latest.map((item) => {
          const existing = revisions.get(item.run_id);
          return existing && existing.revision > item.revision ? existing : item;
        });
      });
    } catch (err) {
      if (mountedRef.current) setError(String(err));
    } finally {
      inFlightRef.current = false;
    }
  }, []);

  React.useEffect(() => { void refresh(); }, [refresh]);
  React.useEffect(() => {
    if (run?.escalation_deadline_ms == null) return;
    const timer = window.setInterval(() => setNow(Date.now()), 1_000);
    return () => window.clearInterval(timer);
  }, [run?.escalation_deadline_ms]);
  React.useEffect(() => {
    if (expired) void refresh();
  }, [expired, refresh]);
  React.useEffect(() => {
    if (run?.status !== 'running') return;
    const timer = window.setInterval(() => void refresh(), 3_000);
    return () => window.clearInterval(timer);
  }, [run?.status, refresh]);

  function remember(updated: BusinessRun) {
    setRuns((current) => [updated, ...current.filter((item) => item.run_id !== updated.run_id)]);
    setSelected(updated.run_id);
    setNow(Date.now());
    setAnswer('');
  }

  async function start(event: React.FormEvent<HTMLFormElement>) {
    event.preventDefault();
    setBusy(true);
    setError('');
    try {
      const entry = { kind, reference: reference.trim() };
      remember(await invokeIpc<BusinessRun>('ipc_start_business_run', { entry }));
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  }

  async function advance(current: BusinessRun, response?: string) {
    setBusy(true);
    setError('');
    try {
      remember(await invokeIpc<BusinessRun>('ipc_advance_business_run', {
        id: current.run_id, revision: current.revision, answer: response ?? null,
      }));
    } catch (err) {
      setError(String(err));
      await refresh();
    } finally {
      setBusy(false);
    }
  }

  const checkpoint = run?.waiting_checkpoint;
  const decision = checkpoint?.kind === 'triage_confirmation'
    ? { label: 'Confirm defect', value: 'valid_defect' }
    : checkpoint?.kind === 'clarification'
      ? { label: 'Use synthetic order story', value: 'ORD-01/order-submission' }
      : null;
  const remaining = run?.escalation_deadline_ms == null ? 0 : Math.max(0, Math.ceil((run.escalation_deadline_ms - now) / 1_000));

  return (
    <Card>
      <CardHeader>
        <CardTitle>Clarification Panel</CardTitle>
        <CardDescription>Start a synthetic QA run or return to a saved checkpoint.</CardDescription>
      </CardHeader>
      <CardContent className="space-y-5 text-sm">
        <form className="grid gap-3 sm:grid-cols-[minmax(9rem,1fr)_minmax(12rem,2fr)_auto] sm:items-end" onSubmit={start}>
          <div className="space-y-1">
            <Label htmlFor="business-run-kind">Entry point</Label>
            <SelectNative id="business-run-kind" value={kind} onChange={(event) => {
              const next = event.target.value as EntryKind;
              setKind(next);
              setReference(entries[next].reference);
            }}>
              {Object.entries(entries).map(([key, item]) => <option key={key} value={key}>{item.label}</option>)}
            </SelectNative>
          </div>
          <div className="space-y-1">
            <Label htmlFor="business-run-reference">Reference</Label>
            <Input id="business-run-reference" value={reference} maxLength={96} required
              onChange={(event) => setReference(event.target.value)} />
          </div>
          <Button type="submit" disabled={busy || !reference.trim()}>Start run</Button>
        </form>
        {run && (
          <div className="space-y-4 border-t border-border pt-4">
            <div className="flex flex-wrap items-end justify-between gap-3">
              <div className="min-w-0 space-y-1">
                <Label htmlFor="business-run-resume">Recent runs</Label>
                <SelectNative id="business-run-resume" value={run.run_id} disabled={busy} onChange={(event) => {
                  setSelected(event.target.value);
                  setAnswer('');
                  setNow(Date.now());
                }}>
                  {runs.map((item) => <option key={item.run_id} value={item.run_id}>{item.entry_point.reference} · {item.run_id}</option>)}
                </SelectNative>
              </div>
              <Badge variant={run.status === 'failed' ? 'destructive' : run.status === 'waiting' || run.status === 'blocked' || run.status === 'unable_to_verify' ? 'warning' : 'secondary'}>
                {statuses[run.status]}
              </Badge>
            </div>
            <div className="space-y-1">
              <p className="font-medium capitalize">{words(run.stage)}</p>
              {!checkpoint && <p>{run.detail}</p>}
              {run.escalation_deadline_ms != null && (
                <p className="tabular-nums text-muted-foreground">
                  {expired ? 'Deadline reached' : `${Math.floor(remaining / 60)}m ${remaining % 60}s remaining`}
                </p>
              )}
            </div>
            {checkpoint && (
              <div className="space-y-2 rounded-md border border-border p-3">
                <p>{checkpoint.question}</p>
                <p className="text-muted-foreground">{checkpoint.owner} · {run.retry_counts[checkpoint.kind] ?? 0} retries</p>
                {!decision && (
                  <div className="space-y-1">
                    <Label htmlFor="checkpoint-response">Checkpoint note (optional)</Label>
                    <Input id="checkpoint-response" value={answer} maxLength={500} onChange={(event) => setAnswer(event.target.value)} />
                  </div>
                )}
                <Button disabled={busy || expired || (checkpoint.requires_answer && !decision)}
                  onClick={() => void advance(run, decision?.value ?? answer)}>
                  {decision?.label ?? 'Recheck prerequisite'}
                </Button>
              </div>
            )}
            {run.status === 'ready' && (
              <Button disabled={busy} onClick={() => void advance(run)}>
                {run.stage === 'execute' ? 'Run synthetic check' : 'Continue'}
              </Button>
            )}
            <details>
              <summary className="cursor-pointer">Known facts and evidence</summary>
              <dl className="mt-2 grid gap-x-4 gap-y-1 sm:grid-cols-[auto_minmax(0,1fr)]">
                <dt>{entries[run.entry_point.kind].label}</dt><dd className="break-all">{run.entry_point.reference}</dd>
                {Object.entries(run.bindings).map(([key, value]) => (
                  <React.Fragment key={key}>
                    <dt>{labels[key] ?? words(key)}</dt>
                    <dd className="break-all font-mono text-xs">{value ?? 'Unavailable'}</dd>
                  </React.Fragment>
                ))}
              </dl>
              {run.responses.length > 0 && (
                <ul className="mt-3 space-y-1">
                  {run.responses.map((item) => (
                    <li key={item.reviewed_revision} className="break-words">
                      {words(item.checkpoint)} · {item.answer} · {words(item.source)} · {new Date(item.recorded_at_ms).toLocaleString()}
                    </li>
                  ))}
                </ul>
              )}
              {run.evidence.length > 0 && (
                <ul className="mt-3 space-y-1">
                  {run.evidence.map((item) => <li key={item.variation}>{words(item.variation)} · {item.status}</li>)}
                </ul>
              )}
            </details>
          </div>
        )}
        {error && <p role="alert">{error}</p>}
      </CardContent>
    </Card>
  );
}
