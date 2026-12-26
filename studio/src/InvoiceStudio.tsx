import { FormEvent, useEffect, useRef, useState } from 'react';
import { invokeIpc } from '@/lib/ipc';
import LegacyStudio from './App';
import WorkspaceReview from './WorkspaceReview';
import './invoice.css';

const target = 'invoice-fixture';
const prompt = 'Test whether Print saves my entire invoice.';
const completedSteps = [
  ['Actual Print control activated', 'Clicked Print'],
  ['Chrome Save as PDF and Windows Save As completed', 'Saved the PDF'],
  ['PDF compared with the independent invoice manifest', 'Compared pages and rows with the approved invoice'],
] as const;
const profiles = [
  ['good', 'A4 · Complete invoice'],
  ['first_page', 'A4 · Seed missing pages'],
  ['duplicate', 'A4 · Seed duplicate page'],
  ['clipped', 'A4 · Seed clipped total'],
  ['wrong_total', 'A4 · Seed incorrect total'],
  ['alternative', 'Letter · Full invoice'],
  ['range', 'A4 · Page 2 only'],
  ['boundary_11', 'A4 · 11-line invoice'],
  ['boundary_12', 'A4 · 12-line invoice'],
  ['boundary_13', 'A4 · 13-line invoice'],
  ['cancel', 'Cancel at the fixture'],
  ['corrupt', 'Seed corrupt download'],
];

interface Scope {
  workspace: string;
  target: string;
  subject: string;
  rule: string;
  case_id: string;
  case_revision: number;
  profile_revision: number;
  build: string;
  run_id: string;
  transaction: string;
}

interface Approval {
  token: number;
  build: string;
  case_id: string;
  target: string;
  subject: string;
  rule: string;
  workspace: string;
}

interface Run {
  scope: Scope;
  status: string;
  cancelled: boolean;
  previous_run: string | null;
  expected_pages: number | null;
  actual_pages: number | null;
  missing: string[];
  duplicate: string[];
  pages: { page: number; expected: string[]; actual: string[]; unreadable: string[]; actual_total: string[] }[];
  assertions: { name: string; status: string; expected: unknown; actual: unknown; expectation_sha256: string }[];
  timeline: string[];
  browser: string | null;
  diagnostic: string | null;
  pdf: { sha256: string; bytes: number } | null;
  previews: { file: string; sha256: string }[];
}

type Entry = { kind: 'request' | 'reply'; text: string } | { kind: 'run'; run: Run };
const emptyThread: Entry[] = [];

function lineRange(ids: string[]) {
  if (ids.length === 0) return 'None';
  const groups: string[] = [];
  let start = ids[0];
  let end = start;
  for (const id of ids.slice(1)) {
    if (Number(id.slice(1)) === Number(end.slice(1)) + 1) end = id;
    else {
      groups.push(start === end ? start : `${start}–${end}`);
      start = end = id;
    }
  }
  groups.push(start === end ? start : `${start}–${end}`);
  return groups.join(', ');
}

function verdict(run: Run) {
  if (run.cancelled) return 'Cancelled';
  if (run.status === 'passed') return run.scope.case_id === 'P06' ? 'Page range verified' : 'Invoice verified';
  if (run.status === 'failed') return run.missing.length ? 'Invoice incomplete' : 'Invoice differs from expected';
  if (run.status === 'blocked') return 'Print check blocked';
  if (run.status === 'error') return 'Evidence could not be verified';
  return 'Invoice check incomplete';
}

function Inspector({ run, onClose }: { run: Run; onClose: () => void }) {
  const [page, setPage] = useState(1);
  const [preview, setPreview] = useState('');
  const [error, setError] = useState('');
  const heading = useRef<HTMLHeadingElement>(null);
  useEffect(() => { heading.current?.focus(); }, []);
  useEffect(() => {
    setPreview('');
    setError('');
    if (!run.previews[page - 1]) return;
    let active = true;
    invokeIpc<string>('ipc_invoice_artifact', { runId: run.scope.run_id, page })
      .then(bytes => { if (active) setPreview(`data:image/png;base64,${bytes}`); })
      .catch(reason => { if (active) setError(String(reason)); });
    return () => { active = false; };
  }, [page, run]);

  async function download() {
    try {
      const base64 = await invokeIpc<string>('ipc_invoice_artifact', { runId: run.scope.run_id, page: null });
      const bytes = Uint8Array.from(atob(base64), c => c.charCodeAt(0));
      const url = URL.createObjectURL(new Blob([bytes], { type: 'application/pdf' }));
      const link = document.createElement('a');
      link.href = url;
      link.download = `${run.scope.subject}-${run.scope.run_id}.pdf`;
      link.click();
      window.setTimeout(() => URL.revokeObjectURL(url), 1000);
    } catch (reason) { setError(String(reason)); }
  }

  const pageData = run.pages.find(p => p.page === page);
  return <aside className="invoice-inspector" aria-labelledby="inspector-title" data-testid="invoice-inspector"
    onKeyDown={event => { if (event.key === 'Escape') onClose(); }}>
    <div className="inspector-header">
      <h2 id="inspector-title" tabIndex={-1} ref={heading}>Advanced inspector</h2>
      <button type="button" onClick={onClose} data-testid="invoice-close-inspector">Back to chat</button>
    </div>
    <h3>{run.scope.subject} · {run.scope.case_id}</h3>
    <p className="run-id">{run.scope.run_id}</p>
    {run.pages.length > 0 && <label className="inspect-page">Evidence page
      <select value={page} onChange={event => setPage(Number(event.target.value))}>
        {run.pages.map(item => <option key={item.page} value={item.page}>Page {item.page}{run.previews[item.page - 1] ? '' : ' · Missing'}</option>)}
      </select>
    </label>}
    {preview && <img className="invoice-page-preview" data-testid="invoice-page-preview" src={preview} alt={`Delivered PDF page ${page}`} />}
    {pageData && !run.previews[page - 1] && <p className="invoice-difference">Page {page} is missing from the PDF.</p>}
    {pageData && <table className="invoice-diff-table">
      <thead><tr><th scope="col">Expected line</th><th scope="col">Delivered line</th></tr></thead>
      <tbody>{Array.from({ length: Math.max(pageData.expected.length, pageData.actual.length) }, (_, i) => {
        const actual = pageData.actual[i];
        return <tr key={i} className={pageData.expected[i] !== actual || pageData.unreadable.includes(actual) ? 'invoice-difference' : undefined}>
          <td>{pageData.expected[i] ?? '—'}</td><td>{actual ?? 'Missing'}</td>
        </tr>;
      })}</tbody>
    </table>}
    {pageData && pageData.unreadable.length > 0 && <p className="invoice-difference">Unreadable: {pageData.unreadable.join(', ')}</p>}
    {error && <p role="alert">{error}</p>}
    {run.pdf && <>
      <button type="button" className="invoice-primary" onClick={download}>Save delivered PDF</button>
      <p className="run-id">SHA-256 {run.pdf.sha256}</p>
    </>}
    <details open><summary>Rule and target</summary>
      <dl className="invoice-meta">
        <dt>Rule</dt><dd>{run.scope.rule} · approved invoice acceptance dataset</dd>
        <dt>Expectation</dt><dd>Independent manifest · docs/evidence/INV-QA-004.csv</dd>
        <dt>Target</dt><dd>{run.scope.target}</dd>
        <dt>Build</dt><dd>{run.scope.build}</dd>
        <dt>Browser</dt><dd>{run.browser ?? 'Unavailable'}</dd>
        <dt>Transaction</dt><dd>{run.scope.transaction}</dd>
        {run.previous_run && <><dt>Prior run</dt><dd>{run.previous_run}</dd></>}
      </dl>
    </details>
    <details><summary>Assertions ({run.assertions.length})</summary>
      {run.assertions.map(assertion => <section key={assertion.name} className="invoice-assertion">
        <strong>{assertion.name.replaceAll('_', ' ')} · {assertion.status}</strong>
        <p>Expected {JSON.stringify(assertion.expected)}</p>
        <p>Actual {JSON.stringify(assertion.actual)}</p>
      </section>)}
    </details>
    <details><summary>Run timeline</summary><ol>{run.timeline.map((step, index) => <li key={index}>{step}</li>)}</ol></details>
    {run.diagnostic && <p>{run.diagnostic}</p>}
  </aside>;
}

export default function InvoiceStudio({ mission, onMissionLoaded }: {
  mission?: { prompt: string; target: string };
  onMissionLoaded: () => void;
}) {
  const [activeTarget, setTarget] = useState(target);
  const [profile, setProfile] = useState('good');
  const [threads, setThreads] = useState<Record<string, Entry[]>>({});
  const [approval, setApproval] = useState<Approval | null>(null);
  const [selected, setSelected] = useState<Run | null>(null);
  const [reviewOpen, setReviewOpen] = useState(false);
  const [currentBuild, setCurrentBuild] = useState('');
  const [staleRuns, setStaleRuns] = useState<string[]>([]);
  const [input, setInput] = useState('');
  const [webDraft, setWebDraft] = useState<{ prompt: string }>();
  const [busy, setBusy] = useState('');
  const [error, setError] = useState('');
  const composer = useRef<HTMLInputElement>(null);
  const transcript = useRef<HTMLDivElement>(null);
  const evidenceTrigger = useRef<HTMLElement | null>(null);
  const workspace = profile === 'alternative' ? 'synthetic-ledger' : 'synthetic-billing';
  const entries = threads[workspace] ?? emptyThread;

  function setEntries(update: (previous: Entry[]) => Entry[]) {
    setThreads(previous => ({ ...previous, [workspace]: update(previous[workspace] ?? []) }));
  }

  async function restore(next: string) {
    const result = await invokeIpc<{runs: Run[]; current_build: string; stale: string[]; messages: { request: string; response: string }[]}>('ipc_invoice_restore');
    setCurrentBuild(result.current_build);
    setStaleRuns(previous => [...new Set([...previous, ...result.stale])]);
    setThreads(previous => {
      if (previous[next]) return previous;
      const restored = result.runs.slice().reverse().map(run => ({ kind: 'run', run } as const));
      const messages: Entry[] = result.messages.flatMap(message => [
        { kind: 'request' as const, text: message.request },
        { kind: 'reply' as const, text: message.response },
      ]);
      return { ...previous, [next]: [
        ...messages,
        ...restored,
        ...(restored.length ? [{ kind: 'reply', text: 'Run history restored.' } as const] : []),
      ] };
    });
  }

  useEffect(() => {
    let active = true;
    composer.current?.focus({ preventScroll: true });
    restore('synthetic-billing').catch(reason => { if (active) setError(String(reason)); });
    return () => { active = false; };
  }, []);

  useEffect(() => { transcript.current?.scrollTo({ top: transcript.current.scrollHeight }); }, [entries, approval, busy, activeTarget]);

  useEffect(() => {
    if (!mission) return;
    let active = true;
    void select(mission.target, profile).then(selected => {
      if (!active) return;
      if (selected) {
        if (mission.target === target) setInput(mission.prompt);
        else setWebDraft({ prompt: mission.prompt });
      }
      onMissionLoaded();
    });
    return () => { active = false; };
  }, [mission]);

  async function select(next: string, mode: string) {
    setBusy('Updating scope');
    setError('');
    try {
      await invokeIpc('ipc_conversation_scope', { target: next, mode });
      setTarget(next);
      setProfile(mode);
      setApproval(null);
      setSelected(null);
      setReviewOpen(false);
      if (next === target) await restore(mode === 'alternative' ? 'synthetic-ledger' : 'synthetic-billing');
      return true;
    } catch (reason) { setError(String(reason)); return false; }
    finally { setBusy(''); }
  }

  async function send(event: FormEvent) {
    event.preventDefault();
    if (!input.trim() || busy) return;
    const message = input.trim();
    setInput('');
    setBusy('Reading your message');
    setError('');
    setEntries(previous => [...previous, { kind: 'request', text: message }]);
    try {
      const result = await invokeIpc<{text: string; approval: Approval | null; evidence: Run | null}>('ipc_invoice_turn', { message });
      setEntries(previous => [...previous, { kind: 'reply', text: result.text }]);
      if (result.approval) {
        setApproval(result.approval);
        setCurrentBuild(result.approval.build);
      }
      if (result.evidence && /evidence/i.test(message)) openEvidence(result.evidence, composer.current);
    } catch (reason) { setError(String(reason)); }
    finally { setBusy(''); }
  }

  async function confirm() {
    if (!approval || busy) return;
    const token = approval.token;
    setApproval(null);
    setBusy('Running invoice Print check');
    setError('');
    try {
      const run = await invokeIpc<Run>('ipc_invoice_confirm', { token });
      setEntries(previous => [...previous, { kind: 'run', run }]);
    } catch (reason) { setError(String(reason)); }
    finally { setBusy(''); composer.current?.focus(); }
  }

  async function cancel() {
    try {
      await invokeIpc('ipc_invoice_cancel');
      if (approval) {
        setApproval(null);
        setEntries(previous => [...previous, { kind: 'reply', text: 'Confirmation cancelled.' }]);
        composer.current?.focus();
      } else setBusy('Cancelling invoice Print check');
    } catch (reason) { setError(String(reason)); }
  }

  function openEvidence(run: Run, trigger: HTMLElement | null) {
    evidenceTrigger.current = trigger;
    setSelected(run);
  }

  function closeEvidence() {
    setSelected(null);
    setReviewOpen(false);
    window.requestAnimationFrame(() => evidenceTrigger.current?.focus());
  }

  return <>
    <div className="invoice-studio" hidden={activeTarget !== target} data-testid={activeTarget === target ? 'studio-app-ready' : undefined}>
      <a className="invoice-skip" href="#invoice-composer">Skip to composer</a>
      <header className="invoice-header">
        <div className="invoice-scope">
          <label className="workspace-name">Workspace
            <select data-testid="workspace-picker" value={workspace} disabled={!!busy} onChange={event =>
              void select(target, event.target.value === 'synthetic-ledger' ? 'alternative' : 'good')}>
              <option value="synthetic-billing">Synthetic billing</option>
              <option value="synthetic-ledger">Synthetic ledger</option>
            </select>
          </label>
          <label>Target <select data-testid="invoice-target-picker" value={activeTarget} disabled={!!busy}
            onChange={event => void select(event.target.value, event.target.value === target ? profile : 'good')}>
            <option value={target}>Invoice browser fixture</option>
            <option value="web-fixture">Web form fixture</option>
            <option value="tauri-fixture">Tauri desktop fixture</option>
            <option value="winforms-fixture">WinForms fixture</option>
            <option value="wpf-fixture">WPF fixture</option>
          </select></label>
        </div>
      </header>
      <div className={selected || reviewOpen ? 'invoice-workspace with-inspector' : 'invoice-workspace'}>
        <section className="invoice-conversation" aria-label="Invoice conversation">
          <div className="invoice-thread-header">
            <div><h1>Invoice Print</h1><p><code>INV-QA-004</code> <span aria-hidden="true">·</span> {profiles.find(p => p[0] === profile)?.[1]}</p></div>
            <div className="invoice-thread-tools">
            <button type="button" data-testid="studio-rules" onClick={event => {
              evidenceTrigger.current = event.currentTarget;
              setSelected(null);
              setReviewOpen(true);
            }}>Rules &amp; reports</button>
            <details className="invoice-settings">
              <summary>Fixture settings</summary>
              <label>Print case
                <select value={profile} disabled={!!busy} data-testid="invoice-profile" onChange={event => void select(target, event.target.value)}>
                  {profiles.filter(([id]) => (id === 'alternative') === (workspace === 'synthetic-ledger')).map(([id, label]) =>
                    <option key={id} value={id}>{label}</option>
                  )}
                </select>
              </label>
            </details>
            </div>
          </div>
          <div className="invoice-transcript" data-testid="invoice-transcript" ref={transcript} role="log" aria-label="Conversation messages" aria-live="polite">
            {entries.length === 0 && <div className="invoice-empty">
              <h3>What would you like to check?</h3>
              <p className="text-muted-foreground">Check the saved PDF or ask about a previous run.</p>
              <div className="flex flex-wrap gap-2">
                {[[ 'Test invoice print', prompt ], [ 'Show evidence', 'Show me the evidence' ]].map(([label, suggestion]) =>
                  <button key={label} type="button" onClick={() => { setInput(suggestion); composer.current?.focus(); }}>{label}</button>
                )}
              </div>
            </div>}
            {entries.map((entry, index) => entry.kind === 'run' ? <article className="invoice-result" key={entry.run.scope.run_id}
              data-testid="invoice-result" data-run-id={entry.run.scope.run_id}>
              <p className="invoice-result-label">{entry.run.scope.subject} <span aria-hidden="true">·</span> {entry.run.scope.case_id}</p>
              <h3 className={entry.run.status === 'passed' ? 'text-success' : entry.run.status === 'failed' ? 'text-destructive' : undefined}>{verdict(entry.run)}</h3>
              {completedSteps.some(([event]) => entry.run.timeline.includes(event)) && (
                <ul className="invoice-steps" aria-label="Completed steps">
                  {completedSteps.filter(([event]) => entry.run.timeline.includes(event)).map(([event, label]) => (
                    <li key={event}><span className="text-success" aria-hidden="true">✓</span>{label}</li>
                  ))}
                </ul>
              )}
              {entry.run.assertions.length > 0 && <details>
                <summary>Check results</summary>
                <ul className="invoice-steps">
                  {entry.run.assertions.map(check => <li key={check.name}>
                    <span className={check.status === 'passed' ? 'text-success' : check.status === 'failed' ? 'text-destructive' : 'text-muted-foreground'} aria-hidden="true">
                      {check.status === 'passed' ? '✓' : check.status === 'failed' ? '×' : '·'}
                    </span>
                    <span>{check.name} <span className="sr-only">({check.status})</span></span>
                  </li>)}
                </ul>
              </details>}
              {entry.run.actual_pages !== null && <dl className="invoice-numbers">
                <div><dt>Expected pages</dt><dd>{entry.run.expected_pages ?? 'Variable'}</dd></div>
                <div><dt>Delivered pages</dt><dd>{entry.run.actual_pages}</dd></div>
                <div><dt>Missing lines</dt><dd className={entry.run.missing.length ? 'invoice-difference' : ''}>{lineRange(entry.run.missing)}</dd></div>
              </dl>}
              {entry.run.duplicate.length > 0 && <p>Duplicate lines {lineRange(entry.run.duplicate)}</p>}
              {entry.run.diagnostic && <p>{entry.run.diagnostic.split('\n')[0]}</p>}
              {currentBuild && (entry.run.scope.build !== currentBuild || staleRuns.includes(entry.run.scope.run_id)) && <p>Stale · Target build, rule, or workspace profile changed.</p>}
              <button type="button" onClick={event => openEvidence(entry.run, event.currentTarget)} data-testid="invoice-inspect">
                {entry.run.pdf ? 'View delivered PDF' : 'View run details'}
              </button>
            </article> : <article key={index} className={`invoice-message ${entry.kind}`}>
              <span>{entry.kind === 'request' ? 'You' : 'QA Forge'}</span><p>{entry.text}</p>
            </article>)}
            {approval && <section className="invoice-confirm" data-testid="invoice-confirm">
              <h3>Confirm Print check</h3>
              <p>{approval.subject} · {approval.rule} · {approval.case_id} · build {approval.build.slice(0, 12)}</p>
              <p>Target: Invoice browser fixture</p>
              <div className="invoice-actions">
                <button type="button" className="invoice-primary" data-testid="invoice-confirm-button" onClick={confirm}>Confirm and run</button>
                <button type="button" onClick={cancel}>Cancel</button>
              </div>
            </section>}
          </div>
          {error && <p className="invoice-error" role="alert">{error}</p>}
          {busy && <div className="invoice-running" role="status">{busy}
            {busy.startsWith('Running') && <button type="button" onClick={cancel}>Cancel run</button>}
          </div>}
          <form className="invoice-composer" onSubmit={send}>
            <label className="sr-only" htmlFor="invoice-composer">Ask QA Forge</label>
            <div className="invoice-compose-row">
              <input id="invoice-composer" data-testid={activeTarget === target ? 'chat-input' : undefined} ref={composer} value={input}
                placeholder="Ask about this invoice…" maxLength={4096} onChange={event => setInput(event.target.value)} />
              <button className="invoice-primary" type="submit" data-testid={activeTarget === target ? 'chat-send-btn' : undefined} disabled={!!busy || !input.trim()}>Send</button>
            </div>
          </form>
        </section>
        {selected && <Inspector key={selected.scope.run_id} run={selected} onClose={closeEvidence} />}
        {reviewOpen && <WorkspaceReview workspace={workspace} close={closeEvidence}
          onChanged={() => void restore(workspace).catch(reason => setError(String(reason)))} />}
      </div>
    </div>
    {activeTarget !== target && <LegacyStudio initialTarget={activeTarget} draft={webDraft} onDraftLoaded={() => setWebDraft(undefined)} onInvoice={() => void select(target, profile)} />}
  </>;
}
