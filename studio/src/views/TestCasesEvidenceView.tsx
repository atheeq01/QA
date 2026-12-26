import { useEffect, useState } from 'react';
import { FolderOpen, RefreshCw, Search } from 'lucide-react';
import { Badge, Button, Card, CardContent, CardHeader, CardTitle, Input, Page, PageHeader, Textarea } from '@/components/ui/primitives';
import { invokeIpc } from '@/lib/ipc';
import type { CodeWorkspace } from '@/lib/workspace';

type ExistingRepoTest = { id: string; name: string; framework: string; path: string; line: number };
type GeneratedCaseEntry = {
  id: string; title: string; expected: string; steps: string[];
  evidence: string; source: string; status: string;
};
type ExecutedCheck = { title: string; status: string; detail: string; cleanup?: boolean };
type NetworkReq = { url: string; status: number; resource_type?: string; request_id?: string | null; error?: string; failed?: boolean };
type ConsoleItem = { level: string; source: string; message: string };
type IncidentGroup = { fingerprint: string; framework: string; severity: string; count: number; exception_type?: string | null; sample_message: string };
type ExecutedRunEvidence = {
  run_id: string; directory: string; planner: string; request: string;
  passed: number; failed: number; blocked: number;
  checks: ExecutedCheck[];
  screenshots: [string, string][];
  backend_logs?: { scanned_files: string[]; total_events: number; warnings: number; http_5xx: number; panics: number; unexpected_errors: number; incident_groups?: IncidentGroup[] } | null;
  network_lab?: { total_requests: number; failed_requests: number; http_4xx: number; http_5xx: number; requests?: NetworkReq[] } | null;
  console_issues?: { errors: number; warnings: number; exceptions: number; items?: ConsoleItem[] } | null;
};
type WorkspaceTestCatalog = {
  workspace_id: string;
  existing_tests: ExistingRepoTest[];
  generated_cases: GeneratedCaseEntry[];
  executed_runs: ExecutedRunEvidence[];
};
type LogScanSummary = {
  path: string; total_events: number; http_4xx_count: number; http_5xx_count: number;
  panic_count: number; traceback_count: number; incident_groups: IncidentGroup[];
};
type LogScanResult = { scanned_files: string[]; summaries: LogScanSummary[] };

type TabFilter = 'all' | 'existing' | 'generated' | 'executed' | 'logs';

export function TestCasesEvidenceView({
  workspace,
  onOpenFolder,
}: {
  workspace?: CodeWorkspace;
  onOpenFolder: () => void;
}) {
  const [catalog, setCatalog] = useState<WorkspaceTestCatalog>();
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState('');
  const [tab, setTab] = useState<TabFilter>('all');
  const [query, setQuery] = useState('');
  const [frameworkHint, setFrameworkHint] = useState('auto');
  const [pastedLog, setPastedLog] = useState('');
  const [logScan, setLogScan] = useState<LogScanResult>();
  const [scanBusy, setScanBusy] = useState(false);

  async function refresh() {
    if (!workspace?.id) return;
    setLoading(true);
    setError('');
    try {
      const res = await invokeIpc<WorkspaceTestCatalog>('ipc_workspace_test_catalog', { id: workspace.id });
      setCatalog(res);
    } catch (reason) {
      setError(String(reason));
    } finally {
      setLoading(false);
    }
  }

  useEffect(() => {
    setCatalog(undefined);
    setLogScan(undefined);
    if (workspace?.id) void refresh();
  }, [workspace?.id]);

  async function runLogScan(usePaste: boolean) {
    if (!workspace?.id || scanBusy) return;
    setScanBusy(true);
    setError('');
    try {
      const res = await invokeIpc<LogScanResult>('ipc_scan_workspace_logs', {
        id: workspace.id,
        frameworkHint: frameworkHint === 'auto' ? null : frameworkHint,
        pastedLog: usePaste ? pastedLog : null,
      });
      setLogScan(res);
    } catch (reason) {
      setError(String(reason));
    } finally {
      setScanBusy(false);
    }
  }

  if (!workspace) {
    return (
      <Page className="max-w-5xl">
        <PageHeader title="Test Cases & Evidence" description="Open a project folder to view existing repository tests, generated QA cases, executed checks, network captures, console issues, and logs." />
        <Card>
          <CardContent className="py-8 text-center space-y-4">
            <p className="text-sm text-muted-foreground">No project folder is selected.</p>
            <Button onClick={onOpenFolder}><FolderOpen className="size-4" /> Open Folder</Button>
          </CardContent>
        </Card>
      </Page>
    );
  }

  const q = query.trim().toLowerCase();
  const existing = (catalog?.existing_tests ?? []).filter(t => !q || `${t.name} ${t.framework} ${t.path}`.toLowerCase().includes(q));
  const generated = (catalog?.generated_cases ?? []).filter(c => !q || `${c.id} ${c.title} ${c.expected} ${c.evidence}`.toLowerCase().includes(q));
  const runs = (catalog?.executed_runs ?? []).filter(r => !q || `${r.request} ${r.planner} ${JSON.stringify(r.checks)}`.toLowerCase().includes(q));

  const totalPassed = (catalog?.executed_runs ?? []).reduce((sum, r) => sum + r.passed, 0);
  const totalFailed = (catalog?.executed_runs ?? []).reduce((sum, r) => sum + r.failed, 0);
  const totalNetFail = (catalog?.executed_runs ?? []).reduce((sum, r) => sum + (r.network_lab?.failed_requests ?? 0), 0);
  const totalConsoleErr = (catalog?.executed_runs ?? []).reduce((sum, r) => sum + (r.console_issues?.errors ?? 0), 0);

  return (
    <Page className="max-w-6xl" data-testid="test-cases-evidence-view">
      <PageHeader
        title="Test Cases & Evidence"
        description={`Existing repository tests, AI/source-generated cases, and executed UI, network, console, and backend-log evidence for ${workspace.path}`}
        actions={
          <Button variant="outline" size="sm" disabled={loading} onClick={() => void refresh()}>
            <RefreshCw className="size-4" /> {loading ? 'Refreshing…' : 'Refresh'}
          </Button>
        }
      />

      {error && <p role="alert" className="text-sm text-destructive">{error}</p>}

      <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-5">
        <Card><CardContent className="pt-4"><p className="text-xs text-muted-foreground">Existing repo tests</p><p className="text-2xl font-semibold">{catalog?.existing_tests.length ?? 0}</p></CardContent></Card>
        <Card><CardContent className="pt-4"><p className="text-xs text-muted-foreground">Generated test cases</p><p className="text-2xl font-semibold">{catalog?.generated_cases.length ?? 0}</p></CardContent></Card>
        <Card><CardContent className="pt-4"><p className="text-xs text-muted-foreground">Executed runs</p><p className="text-2xl font-semibold">{catalog?.executed_runs.length ?? 0}</p></CardContent></Card>
        <Card><CardContent className="pt-4"><p className="text-xs text-muted-foreground">Executed checks</p><p className="text-2xl font-semibold">{totalPassed} pass · {totalFailed} fail</p></CardContent></Card>
        <Card><CardContent className="pt-4"><p className="text-xs text-muted-foreground">Network &amp; Console</p><p className="text-2xl font-semibold">{totalNetFail} net · {totalConsoleErr} console</p></CardContent></Card>
      </div>

      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="flex flex-wrap gap-1.5" role="group" aria-label="Test case views">
          {([
            ['all', 'All'],
            ['existing', `Existing tests (${existing.length})`],
            ['generated', `Generated cases (${generated.length})`],
            ['executed', `Executed & evidence (${runs.length})`],
            ['logs', 'Network & log analyzer'],
          ] as [TabFilter, string][]).map(([id, label]) => (
            <Button key={id} size="sm" variant={tab === id ? 'default' : 'outline'} onClick={() => setTab(id)}>{label}</Button>
          ))}
        </div>
        <div className="relative w-full sm:w-72">
          <Search className="pointer-events-none absolute left-2.5 top-2.5 size-4 text-muted-foreground" />
          <Input className="pl-8" value={query} onChange={e => setQuery(e.target.value)} placeholder="Filter tests, paths, or errors…" />
        </div>
      </div>

      {(tab === 'all' || tab === 'executed') && (
        <section className="space-y-3">
          <h2 className="text-lg font-semibold">Executed runs &amp; evidence ({runs.length})</h2>
          {runs.length === 0 ? (
            <Card><CardContent className="py-6 text-sm text-muted-foreground">No QA workflow runs recorded for this project yet. Run a check in QA Chat to populate live verdicts, screenshots, network traffic, console issues, and backend logs.</CardContent></Card>
          ) : runs.map(run => (
            <Card key={run.run_id}>
              <CardHeader>
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <CardTitle className="text-base">{run.request || run.run_id}</CardTitle>
                  <div className="flex flex-wrap items-center gap-1.5">
                    {run.passed > 0 && <Badge variant="success">{run.passed} passed</Badge>}
                    {run.failed > 0 && <Badge variant="destructive">{run.failed} failed</Badge>}
                    {run.blocked > 0 && <Badge variant="outline">{run.blocked} follow-up</Badge>}
                  </div>
                </div>
                <p className="text-xs text-muted-foreground">Planner: {run.planner} · Folder: <code>{run.directory}</code></p>
              </CardHeader>
              <CardContent className="space-y-3 text-sm">
                <ul className="divide-y divide-border">
                  {run.checks.filter(c => !c.cleanup || c.status !== 'passed').map((c, idx) => (
                    <li key={idx} className="py-2 first:pt-0 last:pb-0">
                      <div className="flex items-start justify-between gap-2">
                        <strong>{c.title}</strong>
                        <Badge variant={c.status === 'passed' || c.status === 'completed' ? 'success' : c.status === 'failed' ? 'destructive' : 'outline'}>{c.status}</Badge>
                      </div>
                      {c.detail && <p className="mt-1 text-xs text-muted-foreground">{c.detail}</p>}
                    </li>
                  ))}
                </ul>

                {run.network_lab && (
                  <details className="border-t border-border pt-2">
                    <summary className="cursor-pointer font-medium">Network lab monitor ({run.network_lab.total_requests} requests · {run.network_lab.failed_requests} failed)</summary>
                    <p className="mt-1 text-xs text-muted-foreground">HTTP 4xx: {run.network_lab.http_4xx} · HTTP 5xx: {run.network_lab.http_5xx}</p>
                    {!!run.network_lab.requests?.length && (
                      <ul className="mt-2 space-y-1 text-xs">
                        {run.network_lab.requests.map((req, i) => (
                          <li key={i} className="break-all">
                            <Badge variant={req.failed ? 'destructive' : 'outline'}>{req.status || 'ERR'}</Badge>{' '}
                            <code>{req.url}</code>{req.request_id ? ` · request_id=${req.request_id}` : ''}{req.error ? ` · ${req.error}` : ''}
                          </li>
                        ))}
                      </ul>
                    )}
                  </details>
                )}

                {run.console_issues && (
                  <details className="border-t border-border pt-2">
                    <summary className="cursor-pointer font-medium">Browser console issues ({run.console_issues.errors} errors · {run.console_issues.warnings} warnings · {run.console_issues.exceptions} exceptions)</summary>
                    {!!run.console_issues.items?.length && (
                      <ul className="mt-2 list-disc space-y-1 pl-5 text-xs">
                        {run.console_issues.items.map((item, i) => (
                          <li key={i}><strong>[{item.level}]</strong> ({item.source}) {item.message}</li>
                        ))}
                      </ul>
                    )}
                  </details>
                )}

                {run.backend_logs && (
                  <details className="border-t border-border pt-2">
                    <summary className="cursor-pointer font-medium">Backend &amp; runtime logs ({run.backend_logs.total_events} events · {run.backend_logs.unexpected_errors} unexpected errors)</summary>
                    <p className="mt-1 text-xs text-muted-foreground">Files: {run.backend_logs.scanned_files.join(', ') || 'none'} · HTTP 5xx: {run.backend_logs.http_5xx} · Panics: {run.backend_logs.panics}</p>
                    {!!run.backend_logs.incident_groups?.length && (
                      <ul className="mt-2 list-disc space-y-1 pl-5 text-xs">
                        {run.backend_logs.incident_groups.map(g => (
                          <li key={g.fingerprint}><strong>{g.framework} {g.severity}</strong> ({g.count}x) {g.exception_type ? `${g.exception_type}: ` : ''}{g.sample_message}</li>
                        ))}
                      </ul>
                    )}
                  </details>
                )}

                {run.screenshots.length > 0 && (
                  <details className="border-t border-border pt-2">
                    <summary className="cursor-pointer font-medium">Screenshots ({run.screenshots.length})</summary>
                    <div className="mt-2 grid gap-3 sm:grid-cols-2">
                      {run.screenshots.map(([label, src]) => (
                        <figure key={label} className="space-y-1">
                          <figcaption className="text-xs capitalize text-muted-foreground">{label}</figcaption>
                          <img loading="lazy" className="w-full rounded border border-border" alt={label} src={src} />
                        </figure>
                      ))}
                    </div>
                  </details>
                )}
              </CardContent>
            </Card>
          ))}
        </section>
      )}

      {(tab === 'all' || tab === 'generated') && (
        <section className="space-y-3">
          <h2 className="text-lg font-semibold">Generated test cases ({generated.length})</h2>
          {generated.length === 0 ? (
            <Card><CardContent className="py-6 text-sm text-muted-foreground">No generated test cases cached yet. Open a project or run a QA Chat analysis.</CardContent></Card>
          ) : (
            <div className="grid gap-3 md:grid-cols-2">
              {generated.slice(0, 60).map((c, idx) => (
                <Card key={`${c.id}-${idx}`}>
                  <CardHeader className="pb-2">
                    <div className="flex items-start justify-between gap-2">
                      <CardTitle className="text-sm">{c.id} · {c.title}</CardTitle>
                      <Badge variant={c.source === 'ai' ? 'default' : 'outline'}>{c.source === 'ai' ? 'AI draft' : 'Source graph'}</Badge>
                    </div>
                  </CardHeader>
                  <CardContent className="space-y-2 text-xs">
                    <p>{c.expected}</p>
                    <ol className="list-decimal space-y-0.5 pl-4 text-muted-foreground">
                      {c.steps.map((s, i) => <li key={i}>{s}</li>)}
                    </ol>
                    <p className="break-all text-muted-foreground">Evidence: <code>{c.evidence}</code></p>
                  </CardContent>
                </Card>
              ))}
            </div>
          )}
        </section>
      )}

      {(tab === 'all' || tab === 'existing') && (
        <section className="space-y-3">
          <h2 className="text-lg font-semibold">Existing repository tests ({existing.length})</h2>
          {existing.length === 0 ? (
            <Card><CardContent className="py-6 text-sm text-muted-foreground">No existing unit/integration test functions detected in the repository (Rust `#[test]`, pytest `def test_*`, JS/TS `it`/`test`, or .NET `[Fact]`/`[Test]`).</CardContent></Card>
          ) : (
            <Card>
              <CardContent className="pt-4">
                <ul className="divide-y divide-border text-sm">
                  {existing.slice(0, 100).map(t => (
                    <li key={t.id} className="flex flex-wrap items-center justify-between gap-2 py-2 first:pt-0 last:pb-0">
                      <div className="min-w-0">
                        <strong className="font-medium">{t.name}</strong>
                        <p className="break-all text-xs text-muted-foreground"><code>{t.path}:{t.line}</code></p>
                      </div>
                      <Badge variant="outline">{t.framework}</Badge>
                    </li>
                  ))}
                </ul>
              </CardContent>
            </Card>
          )}
        </section>
      )}

      {(tab === 'all' || tab === 'logs') && (
        <section className="space-y-3">
          <h2 className="text-lg font-semibold">Log &amp; test output scanner (.NET, Tauri, Python, React, Pytest, Cargo)</h2>
          <Card>
            <CardContent className="space-y-3 pt-4">
              <div className="flex flex-wrap items-center gap-2">
                <select
                  aria-label="Log framework hint"
                  className="rounded-md border border-border bg-background px-2.5 py-1.5 text-sm"
                  value={frameworkHint}
                  onChange={e => setFrameworkHint(e.target.value)}
                >
                  <option value="auto">Auto-detect (.NET / Tauri / Python / React / Pytest / Cargo)</option>
                  <option value="dotnet">.NET / ASP.NET / SpilMcpServer</option>
                  <option value="tauri">Tauri / WebView2</option>
                  <option value="fastapi">Python FastAPI / Uvicorn</option>
                  <option value="django">Python Django</option>
                  <option value="flask">Python Flask</option>
                  <option value="react-vite">React / Vite Console</option>
                  <option value="pytest">Pytest output</option>
                  <option value="cargo-test">Rust cargo test output</option>
                </select>
                <Button size="sm" variant="outline" disabled={scanBusy} onClick={() => void runLogScan(false)}>Scan workspace &amp; runtime logs</Button>
                <Button size="sm" disabled={scanBusy || !pastedLog.trim()} onClick={() => void runLogScan(true)}>Analyze pasted log/test output</Button>
              </div>
              <Textarea
                rows={4}
                value={pastedLog}
                onChange={e => setPastedLog(e.target.value)}
                placeholder="Paste pytest, cargo test, .NET fail:, Tauri panic, FastAPI traceback, or React console logs here…"
              />
              {logScan && (
                <div className="space-y-2 border-t border-border pt-3 text-xs">
                  <p className="text-muted-foreground">Scanned: {logScan.scanned_files.join(', ') || 'no non-empty .log/.jsonl files found'}</p>
                  {logScan.summaries.map((s, idx) => (
                    <div key={idx} className="rounded border border-border p-3 space-y-1">
                      <p><strong>{s.path}</strong> · {s.total_events} events · HTTP 5xx: {s.http_5xx_count} · Panics: {s.panic_count} · Tracebacks: {s.traceback_count}</p>
                      {s.incident_groups.length === 0 ? (
                        <p className="text-muted-foreground">No error incidents detected.</p>
                      ) : (
                        <ul className="list-disc space-y-1 pl-5">
                          {s.incident_groups.map(g => (
                            <li key={g.fingerprint}><strong>{g.framework} · {g.severity}</strong> ({g.count}x) {g.exception_type ? `${g.exception_type}: ` : ''}{g.sample_message}</li>
                          ))}
                        </ul>
                      )}
                    </div>
                  ))}
                </div>
              )}
            </CardContent>
          </Card>
        </section>
      )}
    </Page>
  );
}
