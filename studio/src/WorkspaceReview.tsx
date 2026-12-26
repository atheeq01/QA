import { useEffect, useRef, useState } from 'react';
import { invokeIpc } from '@/lib/ipc';

interface Rule {
  id: string;
  revision: number;
  target: string;
  statement: string;
  owner: string | null;
  origin: string;
  locator: string;
  state: string;
  cases: string[];
  open_question: string | null;
}

interface Report {
  directory: string;
  verified: number;
  approved: number;
  ba: string;
  qa: string;
  matrix: string;
}

export default function WorkspaceReview({ workspace, close, onChanged }: {
  workspace: string; close: () => void; onChanged: () => void;
}) {
  const [rules, setRules] = useState<Rule[]>([]);
  const [selected, setSelected] = useState('');
  const [text, setText] = useState('');
  const [owner, setOwner] = useState('');
  const [status, setStatus] = useState('');
  const [report, setReport] = useState<Report | null>(null);
  const [zoom, setZoom] = useState(() => Number(sessionStorage.getItem('studio-zoom') ?? 100));
  const heading = useRef<HTMLHeadingElement>(null);
  const rule = rules.find(entry => `${entry.id}@${entry.revision}` === selected);

  async function refresh() {
    setRules(await invokeIpc<Rule[]>('ipc_workspace_rules', { workspace }));
  }
  useEffect(() => {
    heading.current?.focus();
    refresh().catch(reason => setStatus(String(reason)));
  }, [workspace]);

  function select(id: string) {
    const entry = rules.find(candidate => `${candidate.id}@${candidate.revision}` === id);
    setText(entry?.statement ?? '');
    setOwner(entry?.owner ?? '');
    setSelected(id);
    setStatus('');
  }

  async function save(approve: boolean) {
    if (!rule) return;
    try {
      const args = { workspace, rule: rule.id, revision: rule.revision };
      const changed = approve
        ? await invokeIpc<Rule>('ipc_workspace_approve', args)
        : await invokeIpc<Rule>('ipc_workspace_save_draft', { ...args, statement: text, owner });
      setSelected(`${changed.id}@${changed.revision}`);
      setStatus(approve ? 'Rule approved.' : 'Draft revision saved.');
      await refresh();
      onChanged();
    } catch (reason) { setStatus(String(reason)); }
  }

  async function exportReport(pdf: boolean) {
    setStatus('Exporting reports...');
    try {
      const result = await invokeIpc<Report>('ipc_workspace_export', { workspace, pdf });
      setReport(result);
      setStatus(`Reports saved. ${result.verified} of ${result.approved} approved rules verified.`);
    } catch (reason) { setStatus(String(reason)); }
  }

  return <aside className="invoice-inspector" aria-labelledby="review-heading" data-testid="workspace-review"
    onKeyDown={event => { if (event.key === 'Escape') close(); }}>
    <div className="inspector-header">
      <h2 id="review-heading" ref={heading} tabIndex={-1}>Rules &amp; reports</h2>
      <button type="button" onClick={close}>Back to chat</button>
    </div>
    <label className="inspect-page">Interface zoom
      <select data-testid="studio-zoom" value={zoom} onChange={event => {
        const percent = Number(event.target.value);
        invokeIpc('ipc_workspace_zoom', { percent }).then(() => {
          setZoom(percent);
          sessionStorage.setItem('studio-zoom', String(percent));
        }).catch(reason => setStatus(String(reason)));
      }}>
        {[100,125,150,175,200].map(percent => <option key={percent} value={percent}>{percent}%</option>)}
      </select>
    </label>
    <label className="inspect-page">Rule revision
      <select value={selected} onChange={event => select(event.target.value)}>
        <option value="">Choose a rule</option>
        {rules.map(r => <option key={`${r.id}-${r.revision}`} value={`${r.id}@${r.revision}`}>
          {r.id}@{r.revision} · {r.state}
        </option>)}
      </select>
    </label>
    {rule && <>
      <p className="run-id">{rule.target} · {rule.origin} · {rule.locator}</p>
      {rule.open_question && <p>{rule.open_question}</p>}
      <p>{rule.cases.length ? `Cases ${rule.cases.join(', ')}` : 'This revision has no linked test.'}</p>
      <form className="review-form" onSubmit={event => { event.preventDefault(); void save(false); }}>
        <label>Owner <input value={owner} onChange={event => setOwner(event.target.value)} required maxLength={80} /></label>
        <label>Rule statement <textarea value={text} onChange={event => setText(event.target.value)} required maxLength={2048} rows={5} /></label>
        <div className="invoice-actions">
          <button type="submit" className="invoice-primary">Save draft</button>
          {rule.state === 'draft' && rule.owner && rule.statement === text && rule.owner === owner &&
            <button type="button" onClick={() => void save(true)}>Approve revision</button>}
        </div>
      </form>
    </>}
    <div className="invoice-actions">
      <button type="button" onClick={() => void exportReport(false)}>Export BA and QA reports</button>
      <button type="button" onClick={() => void exportReport(true)}>Include QA PDF</button>
    </div>
    <p role="status">{status}</p>
    {report && <>
      <p className="run-id">{report.directory}</p>
      <details open><summary>Coverage matrix</summary><pre className="review-report">{report.matrix}</pre></details>
      <details><summary>BA report</summary><pre className="review-report">{report.ba}</pre></details>
      <details><summary>QA report</summary><pre className="review-report">{report.qa}</pre></details>
    </>}
  </aside>;
}
