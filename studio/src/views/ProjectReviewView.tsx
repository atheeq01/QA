import { useEffect, useState, type FormEvent } from 'react';
import { ChevronRight, FileText, FolderOpen, GitBranch } from 'lucide-react';
import { Badge, Button, Card, CardContent, CardHeader, CardTitle, Input, Label, Page, PageHeader, Textarea } from '@/components/ui/primitives';
import { invokeIpc } from '@/lib/ipc';
import type { CodeWorkspace } from '@/lib/workspace';
import type { ProjectSessionSnapshot, ProjectStartupPlan } from '@/components/ProjectStartupPanel';

type ApiCheckSpec = {
  name: string;
  method: string;
  path: string;
  expected_status: number;
  expected_contains: string | null;
};

type SqlCheckSpec = {
  name: string;
  query: string;
  expected_non_empty: boolean;
  expected_exact: string | null;
  expected_absent?: boolean;
};

type RuntimeProfile = {
  schema_version: number;
  workspace_id: string;
  app_type: 'web' | 'api' | 'tauri' | 'python_desktop' | 'fullstack';
  base_url: string | null;
  ready_url: string | null;
  ready_text: string | null;
  build: { command: string; args: string[]; cwd: string; timeout_secs: number } | null;
  start: { command: string; args: string[]; cwd: string; timeout_secs: number } | null;
  auth?: { login_path: string | null; username_env: string | null; password_env: string | null } | null;
  database: { kind: string; target: string; read_only_checks: SqlCheckSpec[] } | null;
  logs: { capture_stdio: boolean; framework: string | null; files: string[] };
  api_checks: ApiCheckSpec[];
  discovered_from: string[];
};

type AssertionPlanPreview = {
  valid: boolean;
  api_count: number;
  sql_count: number;
  max_checks: number;
  has_base_url: boolean;
  has_database: boolean;
  errors: string[];
  warnings: string[];
};

type PrerequisiteStatus = { ready: boolean; summary: string; correction: string };
type EnvironmentReadiness = {
  model: PrerequisiteStatus;
  browser: PrerequisiteStatus;
  profile: PrerequisiteStatus;
  workflows: {
    source_and_report_review: boolean;
    offline_draft_template: boolean;
    ai_synthesized_chat: boolean;
    browser_ui_replay: boolean;
    api_and_db_checks: boolean;
  };
};

type ProjectReview = {
  workspace: string;
  directory: string;
  ba: string;
  cases: { id: string; title: string; expected: string; observed: string; status: string }[];
  test_file: string | null;
  buttons_file: string | null;
  graph_directory: string;
};

function ReportText({ text }: { text: string }) {
  return <div className="mt-3 space-y-2 break-words text-sm leading-relaxed">
    {text.split('\n').map((raw, index) => {
      const line = raw.trim();
      if (!line) return null;
      const content = (value: string) => value.replaceAll('**', '').split('`').map((part, i) =>
        i % 2 ? <code key={i} className="break-words text-xs text-muted-foreground">{part}</code> : part);
      if (/^#{1,6} /.test(line)) return <h3 key={index} className="pt-3 font-semibold">{content(line.replace(/^#+ /, ''))}</h3>;
      if (line.startsWith('> |')) {
        const cells = line.slice(2).split('|').map(cell => cell.trim()).filter(Boolean);
        return <p key={index} className="border-l border-border pl-3"><strong>{content(cells[0] ?? '')}</strong> {content(cells.slice(1).join(' · '))}</p>;
      }
      if (line.startsWith('> ')) return <blockquote key={index} className="border-l border-border pl-3">{content(line.slice(2))}</blockquote>;
      if (line.startsWith('- ')) return <p key={index} className={raw.startsWith('  ') ? 'pl-7' : 'pl-3'}>• {content(line.slice(2))}</p>;
      return <p key={index}>{content(line)}</p>;
    })}
  </div>;
}

export function ProjectReviewView({
  workspace,
  folderBusy,
  onOpenFolder,
  onImport,
  onBrowseRepo,
  onShowDemo,
  startupPlan,
  startupSession,
  onOpenStartupPanel,
}: {
  workspace?: CodeWorkspace;
  folderBusy: boolean;
  onOpenFolder: () => void;
  onImport: (url: string) => Promise<CodeWorkspace>;
  onBrowseRepo: () => void;
  onShowDemo?: () => void;
  startupPlan?: ProjectStartupPlan | null;
  startupSession?: ProjectSessionSnapshot | null;
  onOpenStartupPanel?: () => void;
}) {
  const [repositoryUrl, setRepositoryUrl] = useState('');
  const [importError, setImportError] = useState('');
  const [goal, setGoal] = useState('');
  const [testApp, setTestApp] = useState(false);
  const [appUrl, setAppUrl] = useState('');
  const [status, setStatus] = useState('200');
  const [expectedText, setExpectedText] = useState('');
  const [inspectButtons, setInspectButtons] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [review, setReview] = useState<ProjectReview>();
  const [copied, setCopied] = useState(false);
  const [profile, setProfile] = useState<RuntimeProfile>();
  const [profileStatus, setProfileStatus] = useState('');
  const [profileSaving, setProfileSaving] = useState(false);
  const [planPreview, setPlanPreview] = useState<AssertionPlanPreview>();
  const [readiness, setReadiness] = useState<EnvironmentReadiness>();
  const [bundlePath, setBundlePath] = useState('');

  useEffect(() => {
    setProfile(undefined);
    setProfileStatus('');
    setPlanPreview(undefined);
    setBundlePath('');
    let active = true;
    void invokeIpc<EnvironmentReadiness>('ipc_get_readiness_diagnostics', { id: workspace?.id ?? null })
      .then((diag) => { if (active) setReadiness(diag); })
      .catch(() => {});
    if (!workspace?.id || !workspace?.analysis) return () => { active = false; };
    void invokeIpc<RuntimeProfile>('ipc_get_runtime_profile', { id: workspace.id })
      .then((loaded) => { if (active) setProfile(loaded); })
      .catch(() => {});
    return () => { active = false; };
  }, [workspace?.id, workspace?.analysis]);

  async function previewPlan() {
    if (!workspace || !profile) return;
    try {
      const preview = await invokeIpc<AssertionPlanPreview>('ipc_preview_runtime_profile', { id: workspace.id, profile });
      setPlanPreview(preview);
    } catch (reason) {
      setProfileStatus(String(reason));
    }
  }

  async function saveProfile(event: FormEvent) {
    event.preventDefault();
    if (!workspace || !profile || profileSaving) return;
    setProfileSaving(true);
    setProfileStatus('');
    try {
      const saved = await invokeIpc<RuntimeProfile>('ipc_save_runtime_profile', { id: workspace.id, profile });
      setProfile(saved);
      setProfileStatus('Saved runtime profile.');
      const [preview, diag] = await Promise.all([
        invokeIpc<AssertionPlanPreview>('ipc_preview_runtime_profile', { id: workspace.id, profile: saved }),
        invokeIpc<EnvironmentReadiness>('ipc_get_readiness_diagnostics', { id: workspace.id }),
      ]);
      setPlanPreview(preview);
      setReadiness(diag);
    } catch (reason) {
      setProfileStatus(String(reason));
    } finally {
      setProfileSaving(false);
    }
  }

  async function run(event: FormEvent) {
    event.preventDefault();
    if (!workspace || busy) return;
    setBusy(true);
    setError('');
    setCopied(false);
    try {
      const web = testApp ? {
        url: appUrl.trim(), status: Number(status), text: expectedText.trim(), inspect_buttons: inspectButtons,
      } : null;
      const result = await invokeIpc<ProjectReview>('ipc_review_project', { id: workspace.id, goal, web });
      setReview(result);
    } catch (reason) {
      setError(String(reason));
    } finally {
      setBusy(false);
    }
  }

  async function importRepo(event: FormEvent) {
    event.preventDefault();
    setImportError('');
    try {
      await onImport(repositoryUrl.trim());
      setRepositoryUrl('');
    } catch (reason) {
      setImportError(String(reason));
    }
  }

  return (
    <Page className="max-w-5xl">
      <div data-testid="project-overview">
        <PageHeader title={onShowDemo ? 'QA Lab' : 'Project QA'}
          description="Turn a user story into a test plan, run project checks, and save a BA report."
          actions={<>
            {workspace?.git && <Button variant="outline" onClick={onBrowseRepo}>Repo Library <ChevronRight className="size-4" /></Button>}
            {onShowDemo && <Button variant="ghost" onClick={onShowDemo}>Demo tools</Button>}
          </>}
        />
      </div>
      {!workspace ? (
        <Card>
          <CardHeader><CardTitle>Choose a project</CardTitle></CardHeader>
          <CardContent className="space-y-4">
            <p className="text-sm text-muted-foreground">Open a project folder or import a repository. For a private repo, open its local clone.</p>
            <Button disabled={folderBusy} onClick={onOpenFolder}><FolderOpen className="size-4" /> Open Folder</Button>
          </CardContent>
        </Card>
      ) : (
        <Card>
          <CardHeader>
            <CardTitle>Selected project</CardTitle>
            <code data-testid="project-selected-folder" className="break-all text-xs text-muted-foreground">{workspace.path}</code>
          </CardHeader>
          <CardContent className="space-y-3 text-sm">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <p>{workspace.inventory.files} files · {workspace.inventory.packages.length} package manifests{workspace.inventory.limited ? ' · Inventory limit reached' : ''}</p>
              <div className="flex flex-wrap items-center gap-2">
                <Button variant="outline" disabled={folderBusy || busy} onClick={onOpenFolder}>Change folder</Button>
              </div>
            </div>
          </CardContent>
        </Card>
      )}
      {folderBusy && <p role="status" className="text-sm text-muted-foreground">Preparing the project structure, graphs, and business analysis.</p>}
      {workspace && onOpenStartupPanel && (
        <Card data-testid="how-to-start-card">
          <CardHeader><CardTitle>How to start this project</CardTitle></CardHeader>
          <CardContent className="flex flex-wrap items-center justify-between gap-2 text-sm">
            <div className="space-y-0.5">
              <p>{startupPlan?.summary ?? 'Analyze manifests and entry points to discover startup commands.'}</p>
              {startupSession?.running && startupSession.primary_frontend_url && (
                <p className="text-xs text-muted-foreground">Running at <code>{startupSession.primary_frontend_url}</code></p>
              )}
            </div>
            <Button type="button" size="sm" variant={startupSession?.running ? 'default' : 'outline'} onClick={onOpenStartupPanel}>
              {startupSession?.running ? 'Manage running services' : 'View & Start Project'}
            </Button>
          </CardContent>
        </Card>
      )}
      {workspace?.analysis && <Card>
        <CardHeader><CardTitle>Project analysis</CardTitle></CardHeader>
        <CardContent className="space-y-3 text-sm" data-testid="project-analysis">
          <p>{workspace.analysis.areas} top-level areas · {workspace.analysis.surfaces} workflow declarations</p>
          <p><code>BA.md</code>, <code>USER-STORIES.md</code>, <code>test-cases.json</code>, <code>coverage-matrix.json</code>, <code>PROJECT-STRUCTURE.md</code>, <code>knowledge-graph.json</code>, <code>function-graph.json</code>, <code>file-structure.json</code></p>
          <code className="break-all text-xs text-muted-foreground">{workspace.analysis.directory}</code>
          <details><summary>View project structure</summary><ReportText text={workspace.analysis.structure} /></details>
          <details><summary>View business analysis</summary><ReportText text={workspace.analysis.ba} /></details>
          {profile && <details data-testid="project-runtime-profile">
            <summary>Runtime profile ({profile.app_type}{profile.base_url ? ` · ${profile.base_url}` : ''})</summary>
            {profile.app_type === 'python_desktop' ? <p className="mt-3 text-sm text-muted-foreground">
              Python Tk desktop detected. Native verification is available for the approved quote fixture with a pinned Python executable.
            </p> : <form onSubmit={saveProfile} className="mt-3 space-y-3 border-l border-border pl-4">
              {profile.discovered_from.some(item => !item.startsWith('candidate_exe:')) && (
                <p className="text-xs text-muted-foreground">Auto-discovered from {profile.discovered_from.filter(item => !item.startsWith('candidate_exe:')).join(', ')}</p>
              )}
              <div className="grid gap-3 sm:grid-cols-2">
                {profile.app_type === 'tauri' ? <label className="space-y-1 text-xs">Desktop test build (.exe)
                  <Input value={profile.start?.command === 'npm.cmd' || profile.start?.command === 'npm' ? '' : profile.start?.command ?? ''} placeholder="frontend/src-tauri/target/release/test-app.exe" onChange={e => setProfile({ ...profile, base_url: null, ready_url: null, build: null, api_checks: [], database: null, start: { command: e.target.value, args: [], cwd: '', timeout_secs: 60 } })} />
                  {profile.discovered_from.some(item => item.startsWith('candidate_exe:')) && (
                    <div className="flex flex-wrap gap-1.5 pt-1">
                      {profile.discovered_from
                        .filter(item => item.startsWith('candidate_exe:'))
                        .map(item => item.slice('candidate_exe:'.length))
                        .map(exePath => (
                          <button
                            key={exePath}
                            type="button"
                            className="rounded border border-border bg-muted/50 px-2 py-0.5 text-[11px] hover:bg-muted"
                            onClick={() => setProfile({ ...profile, base_url: null, ready_url: null, build: null, api_checks: [], database: null, start: { command: exePath, args: [], cwd: '', timeout_secs: 60 } })}
                          >
                            Use {exePath}
                          </button>
                        ))}
                    </div>
                  )}
                  <span className="block text-muted-foreground">Save a standalone workspace build with bundled assets and test data only. Saving approves this binary&apos;s SHA-256 fingerprint for isolated local desktop runs.</span>
                </label> : <label className="space-y-1 text-xs">Local base URL<Input value={profile.base_url ?? ''} onChange={e => setProfile({ ...profile, base_url: e.target.value.trim() || null, ready_url: e.target.value.trim() || null })} placeholder="http://127.0.0.1:5173/" /></label>}
                {profile.app_type === 'tauri' ? <div className="space-y-1 text-xs">
                  <strong>Fresh SQL Server LocalDB per run</strong>
                  <p>QA Forge copies the build and supplies ConnectionStrings__DefaultConnection. Use a trusted build that honors this setting and initializes its own test data.</p>
                  <p>Runs under your Windows account with host file and network access. The copy and test database are removed after the run.</p>
                </div> : <label className="space-y-1 text-xs">SQLite file (optional, relative)<Input value={profile.database?.target ?? ''} onChange={e => {
                  const target = e.target.value.trim();
                  setProfile({ ...profile, database: target ? { kind: 'sqlite', target, read_only_checks: profile.database?.read_only_checks ?? [] } : null });
                }} placeholder="data/app.sqlite" /></label>}
              </div>
              <div className="grid gap-3 sm:grid-cols-2">
                {profile.app_type !== 'tauri' && <label className="space-y-1 text-xs">Start command (optional)<Input value={profile.start ? [profile.start.command, ...profile.start.args].join(' ') : ''} onChange={e => {
                  const parts = e.target.value.trim().split(/\s+/).filter(Boolean);
                  setProfile({ ...profile, start: parts.length ? { command: parts[0], args: parts.slice(1), cwd: profile.start?.cwd ?? '', timeout_secs: profile.start?.timeout_secs ?? 30 } : null });
                }} placeholder="npm.cmd run dev" /></label>}
                <label className="space-y-1 text-xs">Log framework hint<Input value={profile.logs.framework ?? ''} onChange={e => setProfile({ ...profile, logs: { ...profile.logs, framework: e.target.value.trim() || null } })} placeholder="auto | fastapi | dotnet | rust-tracing" /></label>
              </div>
              <div className="grid gap-3 sm:grid-cols-2">
                <label className="space-y-1 text-xs">Auth username env ref<Input value={profile.auth?.username_env ?? ''} onChange={e => setProfile({ ...profile, auth: { login_path: profile.auth?.login_path ?? null, username_env: e.target.value.trim() || null, password_env: profile.auth?.password_env ?? null } })} placeholder="QA_TEST_USER" /></label>
                <label className="space-y-1 text-xs">Auth password env ref<Input value={profile.auth?.password_env ?? ''} onChange={e => setProfile({ ...profile, auth: { login_path: profile.auth?.login_path ?? null, username_env: profile.auth?.username_env ?? null, password_env: e.target.value.trim() || null } })} placeholder="QA_TEST_PASSWORD" /></label>
              </div>
              {profile.app_type !== 'tauri' && <>
              <div className="space-y-2 rounded-lg border border-border p-3" data-testid="profile-api-checks">
                <div className="flex items-center justify-between gap-2">
                  <span className="text-xs font-medium">API assertions ({profile.api_checks.length}/32)</span>
                  <Button type="button" size="sm" variant="outline" data-testid="add-api-check" onClick={() => setProfile({
                    ...profile,
                    api_checks: [...profile.api_checks, { name: `api_${profile.api_checks.length + 1}`, method: 'GET', path: '/health', expected_status: 200, expected_contains: null }],
                  })}>Add API check</Button>
                </div>
                {profile.api_checks.map((probe, idx) => (
                  <div key={idx} className="grid gap-2 border-t border-border pt-2 sm:grid-cols-5">
                    <Input aria-label={`API name ${idx + 1}`} value={probe.name} onChange={e => {
                      const next = [...profile.api_checks];
                      next[idx] = { ...probe, name: e.target.value };
                      setProfile({ ...profile, api_checks: next });
                    }} placeholder="name" />
                    <Input aria-label={`API method ${idx + 1}`} value={probe.method} onChange={e => {
                      const next = [...profile.api_checks];
                      next[idx] = { ...probe, method: e.target.value.toUpperCase() };
                      setProfile({ ...profile, api_checks: next });
                    }} placeholder="GET" />
                    <Input aria-label={`API path ${idx + 1}`} value={probe.path} onChange={e => {
                      const next = [...profile.api_checks];
                      next[idx] = { ...probe, path: e.target.value };
                      setProfile({ ...profile, api_checks: next });
                    }} placeholder="/api/orders" />
                    <Input aria-label={`API status ${idx + 1}`} type="number" min={100} max={599} value={probe.expected_status} onChange={e => {
                      const next = [...profile.api_checks];
                      next[idx] = { ...probe, expected_status: Number(e.target.value) || 200 };
                      setProfile({ ...profile, api_checks: next });
                    }} />
                    <div className="flex gap-1">
                      <Input aria-label={`API contains ${idx + 1}`} value={probe.expected_contains ?? ''} onChange={e => {
                        const next = [...profile.api_checks];
                        next[idx] = { ...probe, expected_contains: e.target.value || null };
                        setProfile({ ...profile, api_checks: next });
                      }} placeholder="expected body" />
                      <Button type="button" size="sm" variant="ghost" onClick={() => setProfile({
                        ...profile,
                        api_checks: profile.api_checks.filter((_, i) => i !== idx),
                      })}>Remove</Button>
                    </div>
                  </div>
                ))}
              </div>
              <div className="space-y-2 rounded-lg border border-border p-3" data-testid="profile-sql-checks">
                <div className="flex items-center justify-between gap-2">
                  <span className="text-xs font-medium">Read-only SQLite assertions ({profile.database?.read_only_checks.length ?? 0}/32)</span>
                  <Button type="button" size="sm" variant="outline" data-testid="add-sql-check" onClick={() => {
                    const db = profile.database ?? { kind: 'sqlite', target: 'data/app.sqlite', read_only_checks: [] };
                    setProfile({
                      ...profile,
                      database: {
                        ...db,
                        kind: db.kind === 'none' ? 'sqlite' : db.kind,
                        read_only_checks: [...db.read_only_checks, { name: `sql_${db.read_only_checks.length + 1}`, query: 'SELECT COUNT(*) FROM sqlite_master', expected_non_empty: true, expected_exact: null, expected_absent: false }],
                      },
                    });
                  }}>Add SQLite check</Button>
                </div>
                {(profile.database?.read_only_checks ?? []).map((check, idx) => (
                  <div key={idx} className="space-y-2 border-t border-border pt-2">
                    <div className="grid gap-2 sm:grid-cols-3">
                      <Input aria-label={`SQL name ${idx + 1}`} value={check.name} onChange={e => {
                        if (!profile.database) return;
                        const next = [...profile.database.read_only_checks];
                        next[idx] = { ...check, name: e.target.value };
                        setProfile({ ...profile, database: { ...profile.database, read_only_checks: next } });
                      }} placeholder="check name" />
                      <Input aria-label={`SQL query ${idx + 1}`} className="sm:col-span-2" value={check.query} onChange={e => {
                        if (!profile.database) return;
                        const next = [...profile.database.read_only_checks];
                        next[idx] = { ...check, query: e.target.value };
                        setProfile({ ...profile, database: { ...profile.database, read_only_checks: next } });
                      }} placeholder="SELECT status FROM orders WHERE id = 1" />
                    </div>
                    <div className="flex flex-wrap items-center gap-3 text-xs">
                      <label className="flex items-center gap-1"><input type="checkbox" checked={check.expected_non_empty} onChange={e => {
                        if (!profile.database) return;
                        const next = [...profile.database.read_only_checks];
                        next[idx] = { ...check, expected_non_empty: e.target.checked };
                        setProfile({ ...profile, database: { ...profile.database, read_only_checks: next } });
                      }} /> Non-empty</label>
                      <label className="flex items-center gap-1"><input type="checkbox" checked={!!check.expected_absent} onChange={e => {
                        if (!profile.database) return;
                        const next = [...profile.database.read_only_checks];
                        next[idx] = { ...check, expected_absent: e.target.checked };
                        setProfile({ ...profile, database: { ...profile.database, read_only_checks: next } });
                      }} /> Expected absent</label>
                      <Input aria-label={`SQL exact ${idx + 1}`} className="max-w-48" value={check.expected_exact ?? ''} onChange={e => {
                        if (!profile.database) return;
                        const next = [...profile.database.read_only_checks];
                        next[idx] = { ...check, expected_exact: e.target.value || null };
                        setProfile({ ...profile, database: { ...profile.database, read_only_checks: next } });
                      }} placeholder="exact expected value" />
                      <Button type="button" size="sm" variant="ghost" onClick={() => {
                        if (!profile.database) return;
                        setProfile({
                          ...profile,
                          database: { ...profile.database, read_only_checks: profile.database.read_only_checks.filter((_, i) => i !== idx) },
                        });
                      }}>Remove</Button>
                    </div>
                  </div>
                ))}
              </div>
              </>}
              {planPreview && <div className="space-y-1 rounded-lg border border-border p-2 text-xs" data-testid="profile-plan-preview">
                <p>Plan preview: {planPreview.api_count}/{planPreview.max_checks} API checks · {planPreview.sql_count}/{planPreview.max_checks} SQLite checks · {planPreview.valid ? 'Valid' : 'Blocked'}</p>
                {planPreview.errors.map((err, i) => <p key={i} className="text-destructive">{err}</p>)}
                {planPreview.warnings.map((warn, i) => <p key={i} className="text-muted-foreground">{warn}</p>)}
              </div>}
              <div className="flex flex-wrap items-center gap-2">
                <Button type="button" size="sm" variant="ghost" onClick={() => void previewPlan()}>Preview plan</Button>
                <Button type="submit" size="sm" variant="outline" disabled={profileSaving}>{profileSaving ? 'Saving…' : 'Save runtime profile'}</Button>
                {profileStatus && <span role="status" className="text-xs text-muted-foreground">{profileStatus}</span>}
              </div>
            </form>}
          </details>}
        </CardContent>
      </Card>}
      <details className="rounded-xl border border-border bg-card px-4 py-3">
        <summary className="font-medium">Import from GitHub or Azure DevOps</summary>
        <form onSubmit={importRepo} className="mt-3 space-y-2">
          <Label htmlFor="project-repo-url">Public repository URL</Label>
          <div className="flex flex-wrap gap-2">
            <Input id="project-repo-url" data-testid="project-repo-url" className="flex-1" type="url" required maxLength={512} value={repositoryUrl}
              onChange={event => setRepositoryUrl(event.target.value)} placeholder="https://github.com/owner/repo" />
            <Button type="submit" data-testid="project-import" variant="outline" disabled={folderBusy || busy}><GitBranch className="size-4" /> Import repository</Button>
          </div>
          <p className="text-xs text-muted-foreground">Uses the default branch. Import creates a local copy.</p>
          {importError && <p role="alert" className="text-sm text-destructive">{importError}</p>}
        </form>
      </details>
      {readiness && <Card data-testid="environment-readiness">
        <CardHeader><CardTitle>Environment & workflow readiness</CardTitle></CardHeader>
        <CardContent className="space-y-2 text-xs">
          <div className="flex flex-wrap gap-2">
            <Badge variant={readiness.model.ready ? 'success' : 'warning'}>Model: {readiness.model.ready ? 'Ready' : 'Missing'}</Badge>
            <Badge variant={readiness.browser.ready ? 'success' : 'warning'}>Browser: {readiness.browser.ready ? 'Ready' : 'Unavailable'}</Badge>
            <Badge variant={readiness.profile.ready ? 'success' : 'warning'}>Profile: {readiness.profile.ready ? 'Ready' : 'Incomplete'}</Badge>
          </div>
          {!readiness.model.ready && <p className="text-muted-foreground">{readiness.model.summary} {readiness.model.correction}</p>}
          {!readiness.browser.ready && <p className="text-muted-foreground">{readiness.browser.summary} {readiness.browser.correction}</p>}
          {!readiness.profile.ready && <p className="text-muted-foreground">{readiness.profile.summary} {readiness.profile.correction}</p>}
          <p className="text-muted-foreground">
            Available workflows: Source & Report Review ({readiness.workflows.source_and_report_review ? 'ready' : 'blocked'}) · Offline Drafts ({readiness.workflows.offline_draft_template ? 'ready' : 'blocked'}) · AI Chat ({readiness.workflows.ai_synthesized_chat ? 'ready' : 'needs model'}) · Browser Replay ({readiness.workflows.browser_ui_replay ? 'ready' : 'needs browser & URL'}) · API/DB Checks ({readiness.workflows.api_and_db_checks ? 'ready' : 'needs profile'})
          </p>
        </CardContent>
      </Card>}
      {workspace && <Card>
        <CardHeader><CardTitle>What should work?</CardTitle></CardHeader>
        <CardContent>
          <form className="space-y-4" onSubmit={run}>
            <div className="space-y-1">
              <Label htmlFor="project-goal">User story or expected behavior (optional)</Label>
              <Textarea id="project-goal" data-testid="project-goal" value={goal} onChange={event => setGoal(event.target.value)} maxLength={300}
                placeholder="The system should show that it is healthy when the service is ready." />
            </div>
            <label className="flex w-fit items-center gap-2">
              <input data-testid="project-test-app" type="checkbox" checked={testApp} onChange={event => setTestApp(event.target.checked)} />
              Test my running app
            </label>
            {testApp && <div className="space-y-3 border-l border-border pl-4">
              <p className="text-sm text-muted-foreground">Start your test environment first. This sends one GET request to the local address you enter.</p>
              <div className="grid gap-3 sm:grid-cols-[1fr_9rem]">
                <div className="space-y-1">
                  <Label htmlFor="project-url">Local test URL</Label>
                  <Input id="project-url" data-testid="project-url" type="url" required maxLength={512} value={appUrl}
                    placeholder="http://127.0.0.1:3000/health" onChange={event => setAppUrl(event.target.value)} />
                </div>
                <div className="space-y-1">
                  <Label htmlFor="project-status">Expected HTTP status</Label>
                  <Input id="project-status" type="number" required min={200} max={599} value={status}
                    onChange={event => setStatus(event.target.value)} />
                </div>
              </div>
              <div className="space-y-1">
                <Label htmlFor="project-text">Text the response should contain (optional)</Label>
                <Input id="project-text" maxLength={160} value={expectedText} onChange={event => setExpectedText(event.target.value)} />
              </div>
              <div>
                <label className="flex w-fit items-center gap-2">
                  <input data-testid="project-inspect-buttons" type="checkbox" checked={inspectButtons} onChange={event => setInspectButtons(event.target.checked)} />
                  Inspect buttons on this page
                </label>
                <p className="mt-1 text-xs text-muted-foreground">Checks accessible names in the page’s HTML and drafts a case for each button. Page scripts are disabled.</p>
              </div>
            </div>}
            <Button type="submit" data-testid="project-run" disabled={busy || folderBusy}>{busy ? 'Running checks...' : 'Run checks and create BA report'}</Button>
            {busy && <p role="status" className="text-sm text-muted-foreground">Reading the selected project and preparing results.</p>}
            {error && <p role="alert" className="break-words text-sm text-destructive">{error}</p>}
          </form>
        </CardContent>
      </Card>}
      {review && <Card>
        <CardHeader><CardTitle>Last completed report</CardTitle></CardHeader>
        <CardContent className="space-y-4" data-testid="project-report">
          <ul className="divide-y divide-border">
            {review.cases.map(check => <li key={check.id} className="flex flex-wrap items-start justify-between gap-2 py-3">
              <div className="min-w-0">
                <strong>{check.title}</strong>
                <p className="break-words text-sm text-muted-foreground">{check.expected}</p>
                <p className="text-sm">{check.observed}</p>
              </div>
              <Badge variant={check.status === 'passed' ? 'success' : check.status === 'failed' ? 'destructive' : 'warning'}>{check.status}</Badge>
            </li>)}
          </ul>
          <div className="flex flex-wrap items-start justify-between gap-2 border-t border-border pt-3">
            <div className="min-w-0">
              <p className="font-medium">Saved files</p>
              <p className="text-sm"><code>QA.md</code>, <code>BA.md</code>, <code>test-cases.json</code>, <code>source-results.json</code>{review.test_file && <>, <code>{review.test_file}</code></>}{review.buttons_file && <>, <code>{review.buttons_file}</code></>}</p>
              <code className="break-all text-xs text-muted-foreground">{review.directory}</code>
              <p className="mt-2 text-xs">Source graphs and structure report</p>
              <code className="break-all text-xs text-muted-foreground">{review.graph_directory}</code>
            </div>
            <div className="flex flex-wrap gap-2">
              <Button variant="outline" data-testid="export-offline-bundle" onClick={() => {
                if (!workspace) return;
                void invokeIpc<string>('ipc_export_offline_bundle', {
                  directory: review.directory,
                  workspaceId: workspace.id,
                  runId: review.directory.split(/[\\/]/).pop() ?? 'run-1',
                  goal: goal || 'Project QA review',
                  requirementVersion: 'R1',
                  cases: review.cases.map(c => ({
                    id: c.id,
                    title: c.title,
                    requirement_id: 'REQ-1',
                    requirement_version: 'R1',
                    expected: c.expected,
                    steps: [],
                    approved: true,
                    reviewed_by: 'qa-reviewer',
                    last_run_id: review.directory.split(/[\\/]/).pop() ?? 'run-1',
                    assertion_ids: [c.id],
                    status: c.status,
                  })),
                  steps: review.cases.map(c => ({
                    title: c.title,
                    tool: 'project_review',
                    status: c.status,
                    summary: c.observed,
                    artifacts: [],
                    checks: [],
                  })),
                }).then(setBundlePath, reason => setError(String(reason)));
              }}>Export redacted bundle</Button>
              <Button variant="outline" onClick={() => {
                void navigator.clipboard.writeText(review.directory).then(() => setCopied(true), reason => setError(String(reason)));
              }}>{copied ? 'Copied' : 'Copy folder path'}</Button>
            </div>
            {bundlePath && <p className="text-xs text-muted-foreground" data-testid="offline-bundle-path">Redacted offline bundle: <code>{bundlePath}</code></p>}
          </div>
          <details className="rounded-lg border border-border p-3">
            <summary className="font-medium"><FileText className="mr-1 inline size-4" /> View BA report</summary>
            <ReportText text={review.ba} />
          </details>
        </CardContent>
      </Card>}
    </Page>
  );
}
