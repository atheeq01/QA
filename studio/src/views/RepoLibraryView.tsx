import * as React from 'react';
import { BookOpen, Copy, Download, GitBranch, Search } from 'lucide-react';
import { toast } from 'sonner';
import {
  Badge,
  Button,
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
  EmptyState,
  Input,
  Label,
  Page,
  PageHeader,
  SelectNative,
} from '@/components/ui/primitives';
import {
  invokeIpc,
  type BranchDeltaResponse,
  type RepoLibraryQueryResponse,
  type RepoSnapshotMeta,
} from '@/lib/ipc';
import { shortSha, downloadTextFile } from '@/lib/utils';
import type { CodeWorkspace } from '@/lib/workspace';

export function RepoLibraryView({ workspace }: { workspace?: CodeWorkspace }) {
  const [repoTarget, setRepoTarget] = React.useState(workspace?.git ? workspace.id : 'workspace');
  const [branches, setBranches] = React.useState<string[]>([]);
  const [selectedBranch, setSelectedBranch] = React.useState('HEAD');
  const [compareBranch, setCompareBranch] = React.useState('');
  const [snapshots, setSnapshots] = React.useState<RepoSnapshotMeta[]>([]);
  const [activeSnapshotId, setActiveSnapshotId] = React.useState('');
  const [question, setQuestion] = React.useState('');
  const [qaResult, setQaResult] = React.useState<RepoLibraryQueryResponse | null>(null);
  const [delta, setDelta] = React.useState<BranchDeltaResponse | null>(null);
  const [bundlePreview, setBundlePreview] = React.useState<string | null>(null);
  const [busy, setBusy] = React.useState(false);

  const refreshSnapshots = React.useCallback(async (isCurrent: () => boolean = () => true) => {
    try {
      const snaps = await invokeIpc<RepoSnapshotMeta[]>('ipc_repo_lib_list');
      if (!isCurrent()) return;
      const matching = snaps.filter(snapshot => snapshot.repo_id === repoTarget);
      setSnapshots(matching);
      setActiveSnapshotId(current => matching.some(snapshot => snapshot.snapshot_id === current)
        ? current : matching[0]?.snapshot_id || '');
    } catch (err) {
      if (isCurrent()) toast.error(String(err));
    }
  }, [repoTarget]);

  React.useEffect(() => {
    let active = true;
    void refreshSnapshots(() => active);
    return () => { active = false; };
  }, [refreshSnapshots]);

  React.useEffect(() => {
    let active = true;
    setBranches([]);
    setSnapshots([]);
    setActiveSnapshotId('');
    setQaResult(null);
    setBundlePreview(null);
    setSelectedBranch('HEAD');
    setCompareBranch('');
    setDelta(null);
    void invokeIpc<string[]>('ipc_repo_lib_branches', { repoTarget }).then(
      (refs) => {
        if (active) setBranches(refs);
      },
      (err) => {
        if (active) toast.error(String(err));
      },
    );
    return () => {
      active = false;
    };
  }, [repoTarget]);

  async function handleScanBranch() {
    setBusy(true);
    try {
      const meta = await invokeIpc<RepoSnapshotMeta>('ipc_repo_lib_scan', {
        repoTarget,
        branch: selectedBranch,
      });
      toast.success(`Indexed ${meta.files_count} files & ${meta.symbols_count} symbols into FTS5`);
      setActiveSnapshotId(meta.snapshot_id);
      await refreshSnapshots();
    } catch (err) {
      toast.error(String(err));
    } finally {
      setBusy(false);
    }
  }

  async function handleAskNotebook(e: React.FormEvent) {
    e.preventDefault();
    if (!activeSnapshotId || !question.trim()) return;
    setBusy(true);
    try {
      const ans = await invokeIpc<RepoLibraryQueryResponse>('ipc_repo_lib_query', {
        snapshotId: activeSnapshotId,
        question: question.trim(),
      });
      setQaResult(ans);
    } catch (err) {
      toast.error(String(err));
    } finally {
      setBusy(false);
    }
  }

  async function handleCompareBranches() {
    if (!compareBranch.trim()) return;
    setBusy(true);
    setDelta(null);
    try {
      const res = await invokeIpc<BranchDeltaResponse>('ipc_repo_lib_delta', {
        repoTarget,
        fromBranch: compareBranch.trim(),
        toBranch: selectedBranch.trim() || 'HEAD',
      });
      setDelta(res);
    } catch (err) {
      toast.error(String(err));
    } finally {
      setBusy(false);
    }
  }

  async function handleExportBundle() {
    if (!activeSnapshotId) return;
    try {
      const md = await invokeIpc<string>('ipc_repo_lib_export_bundle', {
        snapshotId: activeSnapshotId,
      });
      setBundlePreview(md);
      const safeName = `${activeSnapshotId.replace(/[^a-zA-Z0-9._-]+/g, '_')}.md`;
      downloadTextFile(safeName, md);
      toast.success(`Downloaded ${safeName}`);
    } catch (err) {
      toast.error(String(err));
    }
  }

  return (
    <Page>
      <PageHeader
        title="Repo Library"
        description="Index a branch to search its files and commits. Compare revisions while keeping your current checkout."
        actions={
          <Button onClick={handleScanBranch} disabled={busy}>
            <BookOpen className="size-3.5" />
            {busy ? 'Scanning Git Objects...' : 'Index branch'}
          </Button>
        }
      />

      <div className="grid gap-4 lg:grid-cols-12">
        {/* Left Source Rail */}
        <Card className="lg:col-span-4">
          <CardHeader>
            <CardTitle>Repository and branch</CardTitle>
          </CardHeader>
          <CardContent className="space-y-3 text-xs">
            <div className="space-y-1">
              <Label htmlFor="library-repo">Repository</Label>
              <SelectNative
                id="library-repo"
                className="w-full"
                value={repoTarget}
                disabled={busy}
                onChange={(e) => setRepoTarget(e.target.value)}
              >
                {workspace?.git && <option value={workspace.id}>{workspace.path}</option>}
                <option value="workspace">QA Forge (ui_automation)</option>
                <option value="spil-reo">Reference Clone (SPIL-REO)</option>
              </SelectNative>
            </div>
            <div className="space-y-1">
              <Label>Branch or ref</Label>
              <SelectNative
                className="w-full"
                value={selectedBranch}
                disabled={busy}
                onChange={(e) => setSelectedBranch(e.target.value)}
              >
                <option value="HEAD">HEAD (Current)</option>
                {branches.map((b) => (
                  <option key={b} value={b}>
                    {b}
                  </option>
                ))}
              </SelectNative>
            </div>

            <div className="space-y-1.5 pt-2">
              <Label>Indexed branches ({snapshots.length})</Label>
              {snapshots.length === 0 ? (
                <p className="text-muted-foreground">Index a branch to get started.</p>
              ) : (
                snapshots.map((s) => (
                  <button
                    key={s.snapshot_id}
                    type="button"
                    onClick={() => setActiveSnapshotId(s.snapshot_id)}
                    className={`w-full rounded-lg border p-2.5 text-left transition-colors cursor-pointer ${
                      activeSnapshotId === s.snapshot_id
                        ? 'border-primary bg-muted'
                        : 'border-border hover:bg-muted/50'
                    }`}
                  >
                    <div className="flex items-center justify-between font-semibold">
                      <span>{s.repo_id}:{s.branch}</span>
                      <span className="font-mono text-[11px] text-muted-foreground">
                        {shortSha(s.commit_oid)}
                      </span>
                    </div>
                    <div className="mt-1 text-[11px] text-muted-foreground">
                      {s.files_count} files · {s.docs_count} docs · {s.symbols_count} symbols · {s.commits_count} commits
                    </div>
                  </button>
                ))
              )}
            </div>

            {activeSnapshotId && (
              <Button variant="outline" className="w-full" onClick={() => void handleExportBundle()}>
                <Download className="size-3.5" /> Export NotebookLM Markdown
              </Button>
            )}
          </CardContent>
        </Card>

        {/* Center Grounded Q&A + Right Branch Delta */}
        <div className="lg:col-span-8 space-y-4">
          <Card>
            <CardHeader>
              <CardTitle>Search an indexed branch</CardTitle>
              <CardDescription>
                {activeSnapshotId ? <>Searching <code className="[overflow-wrap:anywhere]">{activeSnapshotId}</code></> : 'Choose an indexed branch to search.'}
              </CardDescription>
            </CardHeader>
            <CardContent className="space-y-3 text-xs">
              <form onSubmit={handleAskNotebook} className="flex gap-2">
                <Input
                  value={question}
                  onChange={(e) => setQuestion(e.target.value)}
                  placeholder="How does CDP masking work?"
                />
                <Button type="submit" disabled={!activeSnapshotId || busy}>
                  <Search className="size-3.5" /> Search
                </Button>
              </form>

              {qaResult ? (
                <div className="space-y-2.5">
                  <div className="rounded-lg border border-border bg-muted/30 p-3 whitespace-pre-wrap leading-relaxed">
                    {qaResult.summary}
                  </div>
                  <div className="grid gap-2 sm:grid-cols-2">
                    {qaResult.citations.map((cit, i) => (
                      <div key={i} className="rounded-lg border border-border p-2.5 space-y-1">
                        <div className="flex items-center justify-between gap-2">
                          <Badge variant="secondary">{cit.kind}</Badge>
                          <span className="font-mono text-[11px] text-muted-foreground truncate">
                            {cit.path}
                          </span>
                        </div>
                        <div className="font-semibold truncate">{cit.title}</div>
                        <div className="text-[11px] text-muted-foreground line-clamp-3">
                          {cit.snippet}
                        </div>
                      </div>
                    ))}
                  </div>
                </div>
              ) : (
                <EmptyState
                  icon={BookOpen}
                  title="No results yet"
                  description="Index a branch, then search its files, symbols, or commits."
                />
              )}
            </CardContent>
          </Card>

          {/* Branch Delta Compare */}
          <Card>
            <CardHeader>
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div>
                  <CardTitle className="flex items-center gap-1.5">
                    <GitBranch className="size-4 text-primary" />
                    Compare revisions
                  </CardTitle>
                  <CardDescription>
                    See which files, documents, and symbols changed.
                  </CardDescription>
                </div>
                <div className="flex items-center gap-2">
                  <Input
                    className="w-32"
                    value={compareBranch}
                    onChange={(e) => setCompareBranch(e.target.value)}
                    placeholder="Branch, tag or SHA"
                    aria-label="Compare from branch, tag or commit SHA"
                    list="repo-library-refs"
                  />
                  <datalist id="repo-library-refs">
                    <option value="HEAD" />
                    {branches.map((branch) => <option key={branch} value={branch} />)}
                  </datalist>
                  <span className="text-xs text-muted-foreground">→ {selectedBranch}</span>
                  <Button
                    size="sm"
                    variant="secondary"
                    disabled={busy || !compareBranch.trim()}
                    onClick={() => void handleCompareBranches()}
                  >
                    Compare
                  </Button>
                </div>
              </div>
            </CardHeader>
            {delta && (
              <CardContent className="grid gap-3 sm:grid-cols-3 text-xs">
                <div className="rounded-lg border border-border p-2.5">
                  <div className="font-semibold text-success">
                    Added Files ({delta.added_files.length})
                  </div>
                  <div className="mt-1 space-y-0.5 font-mono text-[11px] max-h-36 overflow-y-auto">
                    {delta.added_files.slice(0, 20).map((f) => (
                      <div key={f} className="truncate">+{f}</div>
                    ))}
                  </div>
                </div>
                <div className="rounded-lg border border-border p-2.5">
                  <div className="font-semibold text-warning">
                    Modified Files ({delta.modified_files.length})
                  </div>
                  <div className="mt-1 space-y-0.5 font-mono text-[11px] max-h-36 overflow-y-auto">
                    {delta.modified_files.slice(0, 20).map((f) => (
                      <div key={f} className="truncate">~{f}</div>
                    ))}
                  </div>
                </div>
                <div className="rounded-lg border border-border p-2.5">
                  <div className="font-semibold text-primary">
                    Symbol &amp; Doc Deltas ({delta.symbol_deltas.length + delta.markdown_docs_changed.length})
                  </div>
                  <div className="mt-1 space-y-0.5 font-mono text-[11px] max-h-36 overflow-y-auto">
                    {delta.symbol_deltas.slice(0, 20).map((s, idx) => (
                      <div key={idx} className="truncate">{s}</div>
                    ))}
                  </div>
                </div>
              </CardContent>
            )}
          </Card>

          {bundlePreview && (
            <Card>
              <CardHeader>
                <div className="flex items-center justify-between">
                  <CardTitle>NotebookLM export</CardTitle>
                  <Button
                    size="sm"
                    variant="outline"
                    onClick={() => {
                      void navigator.clipboard.writeText(bundlePreview);
                      toast.success('Export copied');
                    }}
                  >
                    <Copy className="size-3" /> Copy Bundle
                  </Button>
                </div>
              </CardHeader>
              <CardContent>
                <pre className="max-h-56 overflow-auto rounded-lg border border-border bg-background p-3 font-mono text-[11px]">
                  {bundlePreview}
                </pre>
              </CardContent>
            </Card>
          )}
        </div>
      </div>
    </Page>
  );
}
