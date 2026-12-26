import * as React from 'react';
import {
  AlertTriangle,
  ArrowRight,
  CheckCircle2,
  FileCode2,
  Flame,
  GitBranch,
  GitCommitHorizontal,
  GitCompareArrows,
  Play,
  RefreshCw,
  ShieldAlert,
  WrapText,
} from 'lucide-react';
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
  StatCard,
} from '@/components/ui/primitives';
import {
  invokeIpc,
  type CommitGraphNode,
  type CommitPatchResult,
  type FunctionDiffEntry,
  type GitOpsDiffBundle,
  type TrajectoryReport,
} from '@/lib/ipc';
import { shortSha } from '@/lib/utils';
import type { CodeWorkspace } from '@/lib/workspace';
import { BlastRadiusView } from './BlastRadiusView';

interface ParsedFileDiff {
  path: string;
  added: number;
  removed: number;
  lines: { kind: 'hunk' | 'add' | 'del' | 'ctx'; text: string }[];
}

function parseUnifiedDiff(patch: string): ParsedFileDiff[] {
  if (!patch.trim()) return [];
  const files: ParsedFileDiff[] = [];
  let current: ParsedFileDiff | null = null;

  for (const rawLine of patch.split(/\r?\n/)) {
    if (rawLine.startsWith('diff --git ')) {
      const match = /^diff --git a\/(.+?) b\/(.+)$/.exec(rawLine);
      const path = match ? match[2] : rawLine.slice('diff --git '.length);
      current = { path, added: 0, removed: 0, lines: [] };
      files.push(current);
      continue;
    }
    if (!current) continue;
    if (
      rawLine.startsWith('index ') ||
      rawLine.startsWith('--- ') ||
      rawLine.startsWith('+++ ') ||
      rawLine.startsWith('new file mode ') ||
      rawLine.startsWith('deleted file mode ')
    ) {
      continue;
    }
    if (rawLine.startsWith('@@')) {
      current.lines.push({ kind: 'hunk', text: rawLine });
    } else if (rawLine.startsWith('+')) {
      current.added += 1;
      current.lines.push({ kind: 'add', text: rawLine });
    } else if (rawLine.startsWith('-')) {
      current.removed += 1;
      current.lines.push({ kind: 'del', text: rawLine });
    } else {
      current.lines.push({ kind: 'ctx', text: rawLine });
    }
  }
  return files;
}

const LANE_COLORS = [
  '#3b82f6',
  '#10b981',
  '#f59e0b',
  '#a855f7',
  '#ec4899',
  '#06b6d4',
];

interface GraphRowLayout {
  node: CommitGraphNode;
  lane: number;
  color: string;
  activeLanesBefore: number[];
  parentLanes: { parentOid: string; lane: number; color: string }[];
}

function layoutCommitGraph(nodes: CommitGraphNode[]): { rows: GraphRowLayout[]; maxLane: number } {
  const active: (string | null)[] = [];
  let maxLane = 0;
  const rows: GraphRowLayout[] = [];

  for (const node of nodes) {
    let lane = active.indexOf(node.oid);
    if (lane === -1) {
      const free = active.indexOf(null);
      if (free !== -1) {
        lane = free;
        active[lane] = node.oid;
      } else {
        lane = active.length;
        active.push(node.oid);
      }
    }
    if (lane > maxLane) maxLane = lane;

    const activeLanesBefore = active
      .map((oid, idx) => (oid !== null ? idx : -1))
      .filter((idx) => idx !== -1);

    for (let i = 0; i < active.length; i++) {
      if (i !== lane && active[i] === node.oid) {
        active[i] = null;
      }
    }

    const parentLanes: { parentOid: string; lane: number; color: string }[] = [];
    if (node.parents.length === 0) {
      active[lane] = null;
    } else {
      active[lane] = node.parents[0];
      parentLanes.push({
        parentOid: node.parents[0],
        lane,
        color: LANE_COLORS[lane % LANE_COLORS.length],
      });
      for (let p = 1; p < node.parents.length; p++) {
        const pOid = node.parents[p];
        let pLane = active.indexOf(pOid);
        if (pLane === -1) {
          const free = active.indexOf(null);
          if (free !== -1) {
            pLane = free;
            active[pLane] = pOid;
          } else {
            pLane = active.length;
            active.push(pOid);
          }
        }
        if (pLane > maxLane) maxLane = pLane;
        parentLanes.push({
          parentOid: pOid,
          lane: pLane,
          color: LANE_COLORS[pLane % LANE_COLORS.length],
        });
      }
    }

    rows.push({
      node,
      lane,
      color: LANE_COLORS[lane % LANE_COLORS.length],
      activeLanesBefore,
      parentLanes,
    });
  }

  return { rows, maxLane };
}

function formatVerdictLabel(verdict: string): string {
  switch (verdict) {
    case 'PASS':
      return 'Pass';
    case 'review_required':
      return 'Review needed';
    case 'BLOCKED':
      return 'Blocked';
    case 'FAIL':
      return 'Fail';
    default:
      return verdict.replaceAll('_', ' ');
  }
}

export function GitOpsDiffView({
  onLaunchMission,
  workspace,
}: {
  onLaunchMission: (prompt: string, notice?: string) => void;
  workspace?: CodeWorkspace;
}) {
  const [repoTarget, setRepoTarget] = React.useState(workspace?.id ?? 'workspace');
  const [baseRev, setBaseRev] = React.useState('HEAD~1');
  const [headRev, setHeadRev] = React.useState('HEAD');
  const [changeFilter, setChangeFilter] = React.useState('all');
  const [query, setQuery] = React.useState('');
  const [bundle, setBundle] = React.useState<GitOpsDiffBundle | null>(null);
  const [trajectory, setTrajectory] = React.useState<TrajectoryReport | null>(null);
  const [graphNodes, setGraphNodes] = React.useState<CommitGraphNode[]>([]);
  const [graphLoading, setGraphLoading] = React.useState(false);
  const [selectedCommit, setSelectedCommit] = React.useState<CommitGraphNode | null>(null);
  const [selectedCommitPatch, setSelectedCommitPatch] = React.useState<CommitPatchResult | null>(null);
  const [commitPatchLoading, setCommitPatchLoading] = React.useState(false);
  const [diffMode, setDiffMode] = React.useState<'comparison' | 'commit'>('comparison');
  const [activeFilePath, setActiveFilePath] = React.useState<string | null>(null);
  const [wrapLines, setWrapLines] = React.useState(true);
  const [busy, setBusy] = React.useState(false);
  const [error, setError] = React.useState('');
  const [refs, setRefs] = React.useState<string[]>([]);
  const diffSectionRef = React.useRef<HTMLDivElement | null>(null);
  const gitUnavailable = workspace?.id === repoTarget && !workspace.git;

  React.useEffect(() => {
    let active = true;
    setRefs([]);
    setGraphNodes([]);
    setSelectedCommit(null);
    setSelectedCommitPatch(null);
    setActiveFilePath(null);
    if (gitUnavailable) return;

    setGraphLoading(true);
    void Promise.allSettled([
      invokeIpc<string[]>('ipc_repo_lib_branches', { repoTarget }),
      invokeIpc<{ nodes: CommitGraphNode[] }>('ipc_gitops_commit_graph', { repoTarget, maxCommits: 60 }),
    ]).then(([branchRes, graphRes]) => {
      if (!active) return;
      if (branchRes.status === 'fulfilled') setRefs(branchRes.value);
      if (graphRes.status === 'fulfilled') setGraphNodes(graphRes.value.nodes ?? []);
      else if (branchRes.status === 'rejected') setError(String(branchRes.reason));
      setGraphLoading(false);
    });

    return () => {
      active = false;
    };
  }, [repoTarget, gitUnavailable]);

  async function inspectOldCommit(node: CommitGraphNode) {
    setSelectedCommit(node);
    setDiffMode('commit');
    setCommitPatchLoading(true);
    setActiveFilePath(null);
    try {
      const res = await invokeIpc<CommitPatchResult>('ipc_gitops_commit_patch', {
        repoTarget,
        oid: node.oid,
      });
      setSelectedCommitPatch(res);
      diffSectionRef.current?.scrollIntoView({ behavior: 'smooth', block: 'nearest' });
    } catch (err) {
      setError(`Could not load diff for commit ${shortSha(node.oid)}: ${String(err)}`);
    } finally {
      setCommitPatchLoading(false);
    }
  }

  async function runCompare(overrideBase?: string, overrideHead?: string) {
    const bRev = (overrideBase ?? baseRev).trim() || 'HEAD~1';
    const hRev = (overrideHead ?? headRev).trim() || 'HEAD';
    setBusy(true);
    setError('');
    setBundle(null);
    setTrajectory(null);
    setDiffMode('comparison');
    setActiveFilePath(null);
    try {
      const [diffRes, trajRes, graphRes] = await Promise.allSettled([
        invokeIpc<GitOpsDiffBundle>('ipc_gitops_func_diff', {
          repoTarget,
          baseRev: bRev,
          headRev: hRev,
        }),
        invokeIpc<TrajectoryReport>('ipc_gitops_trajectory', {
          repoTarget,
          maxCommits: 40,
        }),
        invokeIpc<{ nodes: CommitGraphNode[] }>('ipc_gitops_commit_graph', {
          repoTarget,
          maxCommits: 60,
        }),
      ]);
      if (diffRes.status === 'rejected') throw diffRes.reason;
      setBundle(diffRes.value);
      if (repoTarget.startsWith('folder-')) {
        localStorage.setItem(`qa-forge.git-review.${repoTarget}`, diffRes.value.diff.head_oid);
      }
      if (trajRes.status === 'fulfilled') setTrajectory(trajRes.value);
      else setError(`Commit history summary unavailable. ${String(trajRes.reason)}`);
      if (graphRes.status === 'fulfilled') setGraphNodes(graphRes.value.nodes ?? []);
      toast.success(`Found ${diffRes.value.diff.functions.length} changed functions`);
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  }

  const filteredFunctions: FunctionDiffEntry[] = (bundle?.diff.functions ?? []).filter((fn) => {
    if (changeFilter !== 'all' && fn.change_kind !== changeFilter) return false;
    const q = query.trim().toLowerCase();
    if (
      q &&
      !`${fn.rel_path} ${fn.name} ${fn.signature_after ?? ''} ${fn.signature_before ?? ''}`
        .toLowerCase()
        .includes(q)
    ) {
      return false;
    }
    return true;
  });

  function changeBadgeVariant(kind: string) {
    switch (kind) {
      case 'added':
        return 'success' as const;
      case 'removed':
        return 'destructive' as const;
      case 'signature_changed':
        return 'warning' as const;
      case 'renamed_or_moved':
        return 'default' as const;
      default:
        return 'secondary' as const;
    }
  }

  const activePatchText =
    diffMode === 'commit' ? selectedCommitPatch?.patch ?? '' : bundle?.patch ?? '';
  const activePatchTruncated =
    diffMode === 'commit'
      ? Boolean(selectedCommitPatch?.truncated)
      : Boolean(bundle?.patch_truncated);
  const parsedFiles = React.useMemo(() => parseUnifiedDiff(activePatchText), [activePatchText]);

  const currentFile = React.useMemo(() => {
    if (parsedFiles.length === 0) return null;
    return parsedFiles.find((f) => f.path === activeFilePath) ?? parsedFiles[0];
  }, [parsedFiles, activeFilePath]);

  const { rows: graphRows, maxLane } = React.useMemo(
    () => layoutCommitGraph(graphNodes),
    [graphNodes]
  );

  const laneStep = 16;
  const svgWidth = Math.max(28, (maxLane + 1) * laneStep + 12);
  const rowHeight = 42;

  return (
    <Page className="max-w-none">
      <PageHeader
        title="GitOps Diff & Branch Graph"
        description="Browse branches and commits, click any historical commit to inspect its diff, or compare two revisions."
        actions={
          <Button onClick={() => void runCompare()} disabled={busy || gitUnavailable}>
            <RefreshCw className={`size-3.5 ${busy ? 'animate-spin' : ''}`} />
            {busy ? 'Analyzing...' : 'Compare Revisions'}
          </Button>
        }
      />
      {error && <p role="alert" className="break-words text-sm text-destructive">{error}</p>}

      {/* 1. Revision & Branch Selector */}
      <Card>
        <datalist id="gitops-known-refs">
          {refs.map((ref) => (
            <option key={ref} value={ref} />
          ))}
        </datalist>
        <CardContent className="pt-4 space-y-3">
          <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-5 items-end">
            <div className="space-y-1">
              <Label htmlFor="gitops-repo">Repository</Label>
              <SelectNative
                id="gitops-repo"
                className="w-full"
                value={repoTarget}
                disabled={busy}
                onChange={(e) => {
                  setRepoTarget(e.target.value);
                  setBundle(null);
                  setTrajectory(null);
                }}
              >
                <option value="workspace">QA Forge Workspace</option>
                <option value="spil-reo">Reference Clone (SPIL-REO)</option>
                {workspace && <option value={workspace.id}>{workspace.path}</option>}
              </SelectNative>
              {gitUnavailable && (
                <p className="text-xs text-muted-foreground">This folder has no local Git checkout.</p>
              )}
            </div>
            <div className="space-y-1">
              <Label htmlFor="gitops-base">Base revision</Label>
              <Input
                id="gitops-base"
                list="gitops-known-refs"
                value={baseRev}
                onChange={(e) => setBaseRev(e.target.value)}
                placeholder="HEAD~1 or main"
              />
            </div>
            <div className="space-y-1">
              <Label htmlFor="gitops-head">Head revision</Label>
              <Input
                id="gitops-head"
                list="gitops-known-refs"
                value={headRev}
                onChange={(e) => setHeadRev(e.target.value)}
                placeholder="HEAD"
              />
            </div>
            <div className="space-y-1">
              <Label htmlFor="gitops-filter">Function change type</Label>
              <SelectNative
                id="gitops-filter"
                className="w-full"
                value={changeFilter}
                onChange={(e) => setChangeFilter(e.target.value)}
              >
                <option value="all">All Function Changes</option>
                <option value="signature_changed">Signature Changed</option>
                <option value="body_modified">Body Modified</option>
                <option value="added">Added Function</option>
                <option value="removed">Removed Function</option>
                <option value="visibility_changed">Visibility Changed</option>
                <option value="renamed_or_moved">Renamed / Moved</option>
              </SelectNative>
            </div>
            <div className="space-y-1">
              <Label htmlFor="gitops-search">Filter by function or file</Label>
              <Input
                id="gitops-search"
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                placeholder="Search function or file..."
              />
            </div>
          </div>

          {refs.length > 0 && (
            <div className="flex flex-wrap items-center gap-1.5 pt-1 text-xs">
              <span className="inline-flex items-center gap-1 text-muted-foreground mr-1">
                <GitBranch className="size-3.5" /> Branches & Refs:
              </span>
              {refs.map((r) => (
                <Badge
                  key={r}
                  variant="outline"
                  className="cursor-pointer font-mono hover:bg-accent"
                  title={`Click to set Head to ${r}`}
                  onClick={() => setHeadRev(r)}
                >
                  {r}
                </Badge>
              ))}
            </div>
          )}
        </CardContent>
      </Card>

      {/* 2. Summary Stat Cards */}
      {bundle && (
        <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-5">
          <StatCard
            label="Release check"
            value={formatVerdictLabel(bundle.pr_verdict)}
            hint={`${shortSha(bundle.diff.base_oid)} → ${shortSha(bundle.diff.head_oid)}`}
            icon={
              bundle.pr_verdict === 'PASS' ? (
                <CheckCircle2 className="size-4 text-success" />
              ) : (
                <ShieldAlert className="size-4 text-warning" />
              )
            }
          />
          <StatCard
            label="Signature Changes"
            value={bundle.diff.signature_changed_count}
            hint={`${bundle.diff.body_modified_count} body modifications`}
            icon={<GitCompareArrows className="size-4 text-warning" />}
          />
          <StatCard
            label="Added / Removed"
            value={`+${bundle.diff.added_count} / -${bundle.diff.removed_count}`}
            hint={`${bundle.diff.renamed_count} renamed or moved`}
            icon={<FileCode2 className="size-4 text-primary" />}
          />
          <StatCard
            label="Affected controls"
            value={bundle.impact.impacted_controls.length}
            hint={`${bundle.impact.impacted_symbols.length} downstream symbols`}
            icon={<AlertTriangle className="size-4 text-primary" />}
          />
          <StatCard
            label="Code churn"
            value={trajectory ? `${(trajectory.churn_ratio_bps / 100).toFixed(1)}%` : '—'}
            hint={
              trajectory
                ? `${trajectory.fixup_or_revert_commits}/${trajectory.total_commits} fixup commits (${trajectory.risk_level})`
                : 'Commit history'
            }
            icon={<Flame className="size-4 text-primary" />}
          />
        </div>
      )}

      {/* 3. Full-Width Branch & Commit Graph */}
      <Card>
        <CardHeader>
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div>
              <CardTitle>Branch & Commit Graph</CardTitle>
              <CardDescription>
                Click any commit to view its diff below, or use Base / Head to compare two revisions.
              </CardDescription>
            </div>
            <Badge variant="outline">{graphRows.length} commits</Badge>
          </div>
        </CardHeader>
        <CardContent>
          {graphLoading ? (
            <p className="text-xs text-muted-foreground py-4">Loading branch graph...</p>
          ) : graphRows.length === 0 ? (
            <EmptyState
              icon={GitBranch}
              title="No commit graph available"
              description="Select a repository with Git history to inspect branches and old commits."
            />
          ) : (
            <div className="max-h-72 overflow-y-auto rounded-lg border border-border divide-y divide-border/60">
              {graphRows.map((row) => {
                const isSelected = selectedCommit?.oid === row.node.oid && diffMode === 'commit';
                const cx = row.lane * laneStep + 12;
                const cy = rowHeight / 2;
                return (
                  <div
                    key={row.node.oid}
                    className={`flex items-center gap-3 px-3 transition-colors ${
                      isSelected ? 'bg-accent/80' : 'hover:bg-muted/40'
                    }`}
                    style={{ minHeight: `${rowHeight}px` }}
                  >
                    {/* SVG Lane Graph */}
                    <svg
                      width={svgWidth}
                      height={rowHeight}
                      className="shrink-0 overflow-visible"
                      aria-hidden="true"
                    >
                      {row.activeLanesBefore.map((l) => (
                        <line
                          key={`top-${l}`}
                          x1={l * laneStep + 12}
                          y1={0}
                          x2={l * laneStep + 12}
                          y2={cy}
                          stroke={LANE_COLORS[l % LANE_COLORS.length]}
                          strokeWidth={2}
                          strokeOpacity={0.65}
                        />
                      ))}
                      {row.parentLanes.map((pl, idx) => {
                        const px = pl.lane * laneStep + 12;
                        if (pl.lane === row.lane) {
                          return (
                            <line
                              key={`bot-${idx}`}
                              x1={cx}
                              y1={cy}
                              x2={px}
                              y2={rowHeight}
                              stroke={pl.color}
                              strokeWidth={2}
                              strokeOpacity={0.75}
                            />
                          );
                        }
                        return (
                          <path
                            key={`bot-${idx}`}
                            d={`M ${cx} ${cy} C ${cx} ${cy + 12}, ${px} ${cy + 10}, ${px} ${rowHeight}`}
                            fill="none"
                            stroke={pl.color}
                            strokeWidth={2}
                            strokeOpacity={0.75}
                          />
                        );
                      })}
                      <circle
                        cx={cx}
                        cy={cy}
                        r={4.5}
                        fill={row.color}
                        stroke="var(--card)"
                        strokeWidth={1.5}
                      />
                    </svg>

                    {/* Commit Subject & Branch Badges */}
                    <div className="min-w-0 flex-1 flex items-center gap-2">
                      <button
                        type="button"
                        onClick={() => void inspectOldCommit(row.node)}
                        className="text-left text-xs font-medium text-foreground hover:underline truncate cursor-pointer"
                        title={row.node.subject}
                      >
                        {row.node.subject || 'Untitled commit'}
                      </button>
                      {row.node.refs.map((r) => (
                        <Badge key={r} variant="default" className="text-[10px] px-1.5 py-0 font-mono shrink-0">
                          {r}
                        </Badge>
                      ))}
                    </div>

                    {/* Metadata & Actions */}
                    <div className="hidden md:flex items-center gap-3 shrink-0 text-[11px] text-muted-foreground">
                      <span className="font-mono">{shortSha(row.node.oid)}</span>
                      <span className="max-w-36 truncate">{row.node.author}</span>
                      <span className="tabular-nums">{row.node.authored_at.slice(0, 10)}</span>
                    </div>

                    <div className="flex items-center gap-1 shrink-0">
                      <button
                        type="button"
                        className="rounded px-2 py-0.5 text-[11px] border border-border hover:bg-accent text-foreground cursor-pointer"
                        onClick={() => setBaseRev(shortSha(row.node.oid))}
                      >
                        Base
                      </button>
                      <button
                        type="button"
                        className="rounded px-2 py-0.5 text-[11px] border border-border hover:bg-accent text-foreground cursor-pointer"
                        onClick={() => setHeadRev(shortSha(row.node.oid))}
                      >
                        Head
                      </button>
                      <button
                        type="button"
                        className="rounded px-2 py-0.5 text-[11px] bg-primary/15 text-primary hover:bg-primary/25 font-medium cursor-pointer"
                        onClick={() => void inspectOldCommit(row.node)}
                      >
                        View Diff
                      </button>
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </CardContent>
      </Card>

      {/* 4. Full-Width File Sidebar + Colorized Diff Viewer */}
      <div ref={diffSectionRef}>
        <Card>
          <CardHeader>
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div>
                <CardTitle>
                  {diffMode === 'commit' && selectedCommit
                    ? `Commit Diff · ${shortSha(selectedCommit.oid)}`
                    : bundle
                    ? `Comparison Diff · ${bundle.diff.base_rev} → ${bundle.diff.head_rev}`
                    : 'Diff Viewer'}
                </CardTitle>
                <CardDescription>
                  {diffMode === 'commit' && selectedCommit
                    ? `${selectedCommit.subject} (${selectedCommit.author}, ${selectedCommit.authored_at.slice(0, 10)})`
                    : bundle
                    ? `${parsedFiles.length} changed file(s). Select a file on the left to inspect its colorized diff.`
                    : 'Click any commit in the Branch & Commit Graph above, or click Compare Revisions.'}
                </CardDescription>
              </div>
              <div className="flex items-center gap-2">
                <Button
                  size="sm"
                  variant={wrapLines ? 'default' : 'outline'}
                  onClick={() => setWrapLines((v) => !v)}
                  title="Toggle line wrapping"
                >
                  <WrapText className="size-3.5" />
                  {wrapLines ? 'Wrap: On' : 'Wrap: Off'}
                </Button>
                {bundle && selectedCommit && (
                  <>
                    <Button
                      size="sm"
                      variant={diffMode === 'comparison' ? 'default' : 'outline'}
                      onClick={() => {
                        setDiffMode('comparison');
                        setActiveFilePath(null);
                      }}
                    >
                      Comparison
                    </Button>
                    <Button
                      size="sm"
                      variant={diffMode === 'commit' ? 'default' : 'outline'}
                      onClick={() => {
                        setDiffMode('commit');
                        setActiveFilePath(null);
                      }}
                    >
                      Selected Commit
                    </Button>
                  </>
                )}
              </div>
            </div>
          </CardHeader>
          <CardContent className="space-y-3">
            {diffMode === 'comparison' && bundle?.patch_error && (
              <p role="alert" className="text-sm text-destructive">{bundle.patch_error}</p>
            )}
            {activePatchTruncated && (
              <p className="text-xs text-warning">Showing the first 256 KiB of this diff.</p>
            )}
            {commitPatchLoading ? (
              <p className="text-xs text-muted-foreground py-8 text-center">Loading commit diff...</p>
            ) : parsedFiles.length === 0 ? (
              <EmptyState
                icon={FileCode2}
                title="No diff loaded"
                description="Click View Diff on any commit in the Branch & Commit Graph or run Compare Revisions."
              />
            ) : (
              <div className="grid gap-3 lg:grid-cols-12 items-start">
                {/* Changed Files List */}
                <div className="lg:col-span-3 rounded-lg border border-border max-h-[34rem] overflow-y-auto divide-y divide-border/60">
                  {parsedFiles.map((f, idx) => {
                    const selected = currentFile?.path === f.path;
                    return (
                      <button
                        key={`${f.path}-${idx}`}
                        type="button"
                        onClick={() => setActiveFilePath(f.path)}
                        className={`w-full px-3 py-2 text-left text-xs transition-colors cursor-pointer ${
                          selected ? 'bg-accent font-medium text-foreground' : 'hover:bg-muted/40 text-muted-foreground'
                        }`}
                      >
                        <div className="font-mono break-all text-[11px]">{f.path}</div>
                        <div className="mt-0.5 flex items-center gap-2 font-mono text-[10px]">
                          <span className="text-success">+{f.added}</span>
                          <span className="text-destructive">-{f.removed}</span>
                        </div>
                      </button>
                    );
                  })}
                </div>

                {/* Active File Colorized Diff */}
                {currentFile && (
                  <div className="lg:col-span-9 rounded-lg border border-border overflow-hidden">
                    <div className="flex items-center justify-between gap-2 bg-muted/50 px-3 py-2 border-b border-border text-xs">
                      <span className="font-mono font-medium truncate">{currentFile.path}</span>
                      <span className="font-mono text-[11px] shrink-0 flex items-center gap-2">
                        <span className="text-success">+{currentFile.added}</span>
                        <span className="text-destructive">-{currentFile.removed}</span>
                      </span>
                    </div>
                    <div className="max-h-[32rem] overflow-auto bg-card font-mono text-xs leading-relaxed">
                      {currentFile.lines.map((line, lIdx) => {
                        const cls =
                          line.kind === 'add'
                            ? 'bg-success-surface text-success'
                            : line.kind === 'del'
                            ? 'bg-fail-surface text-destructive'
                            : line.kind === 'hunk'
                            ? 'bg-muted/60 text-primary font-semibold'
                            : 'text-muted-foreground';
                        return (
                          <div
                            key={lIdx}
                            className={`px-3 py-0.5 ${wrapLines ? 'whitespace-pre-wrap break-words' : 'whitespace-pre'} ${cls}`}
                          >
                            {line.text || ' '}
                          </div>
                        );
                      })}
                    </div>
                  </div>
                )}
              </div>
            )}
          </CardContent>
        </Card>
      </div>

      {/* 5. Blast Radius & Suggested Tests / Co-Change Hotspots */}
      {bundle?.blast_radius && <BlastRadiusView report={bundle.blast_radius} />}
      {bundle?.blast_error && (
        <p role="alert" className="break-words text-sm text-destructive">
          Blast radius unavailable. {bundle.blast_error}
        </p>
      )}

      {bundle && (
        <>
          <div className="grid gap-4 lg:grid-cols-2">
            <Card>
              <CardHeader>
                <div className="flex items-center justify-between gap-2">
                  <CardTitle>Suggested tests</CardTitle>
                  <Badge variant="default">{bundle.impact.recommended_checks.length} checks</Badge>
                </div>
                <CardDescription>Tests linked to changed functions and controls.</CardDescription>
              </CardHeader>
              <CardContent className="space-y-3 text-xs">
                {bundle.impact.recommended_checks.length === 0 ? (
                  <p className="text-muted-foreground">No linked tests for these changes.</p>
                ) : (
                  <div className="flex flex-wrap gap-1.5">
                    {bundle.impact.recommended_checks.map((chk) => (
                      <Button
                        key={chk}
                        size="sm"
                        variant="secondary"
                        onClick={() =>
                          onLaunchMission(
                            chk === 'WEB-FORM-001'
                              ? 'Replay WEB-FORM-001'
                              : `@qa @qe execute and verify impacted check ${chk} for ${baseRev}..${headRev}`,
                            `Opened from GitOps Diff (${chk})`
                          )
                        }
                      >
                        <Play className="size-3 text-primary" />
                        {chk}
                      </Button>
                    ))}
                  </div>
                )}

                {bundle.impact.impacted_controls.length > 0 && (
                  <div>
                    <div className="font-medium text-muted-foreground mb-1">
                      Affected controls (data-testid)
                    </div>
                    <div className="flex flex-wrap gap-1">
                      {bundle.impact.impacted_controls.slice(0, 14).map((ctrl) => (
                        <Badge key={ctrl} variant="outline" className="font-mono">
                          {ctrl}
                        </Badge>
                      ))}
                    </div>
                  </div>
                )}

                {bundle.impact.rationale.length > 0 && (
                  <ul className="list-disc pl-4 space-y-0.5 text-muted-foreground">
                    {bundle.impact.rationale.map((r, i) => (
                      <li key={i}>{r}</li>
                    ))}
                  </ul>
                )}
              </CardContent>
            </Card>

            <Card>
              <CardHeader>
                <CardTitle>Files that change together</CardTitle>
                <CardDescription>Review related files outside this diff.</CardDescription>
              </CardHeader>
              <CardContent className="space-y-3 text-xs">
                {bundle.missing_companions.length > 0 ? (
                  <div className="space-y-1.5">
                    <div className="font-medium text-warning">Related files outside this diff</div>
                    {bundle.missing_companions.map((mc) => (
                      <div
                        key={mc.path}
                        className="flex items-center justify-between rounded-lg border border-border bg-warning-surface px-2.5 py-1.5"
                      >
                        <span className="font-mono truncate">{mc.path}</span>
                        <Badge variant="warning">
                          {mc.coupling_pct}% coupled ({mc.together_count}x)
                        </Badge>
                      </div>
                    ))}
                  </div>
                ) : (
                  <div className="rounded-lg border border-border bg-muted/30 px-3 py-2 text-muted-foreground">
                    No related files missing from this diff.
                  </div>
                )}

                {trajectory && trajectory.hotspot_files.length > 0 && (
                  <div className="space-y-1">
                    <div className="font-medium text-muted-foreground">Most frequently changed files</div>
                    {trajectory.hotspot_files.slice(0, 4).map((h) => (
                      <div
                        key={h.path}
                        className="flex items-center justify-between rounded border border-border px-2.5 py-1"
                      >
                        <span className="font-mono truncate">{h.path}</span>
                        <span className="text-muted-foreground shrink-0">
                          {h.commits} commits · {h.lines_churned} lines
                        </span>
                      </div>
                    ))}
                  </div>
                )}
              </CardContent>
            </Card>
          </div>

          {/* 6. Function-Level AST Diff Table */}
          <Card>
            <CardHeader>
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div>
                  <CardTitle>Changed functions ({filteredFunctions.length})</CardTitle>
                  <CardDescription>
                    Review signatures, visibility, changes to function bodies, and complexity.
                  </CardDescription>
                </div>
                {!repoTarget.startsWith('folder-') && (
                  <Button
                    variant="outline"
                    size="sm"
                    onClick={() =>
                      onLaunchMission(
                        `@review @qe #qe-function-diff review the ${filteredFunctions.length} function-level changes between ${baseRev} and ${headRev}`
                      )
                    }
                  >
                    Open in @review chat <ArrowRight className="size-3" />
                  </Button>
                )}
              </div>
            </CardHeader>
            <CardContent>
              {filteredFunctions.length === 0 ? (
                <EmptyState
                  icon={GitCommitHorizontal}
                  title="No matching changes"
                  description="Clear the filter or try comparing a wider range using Base/Head from the Branch Graph."
                />
              ) : (
                <div className="overflow-x-auto">
                  <table className="w-full text-left text-xs border-collapse">
                    <thead>
                      <tr className="border-b border-border text-[11px] uppercase text-muted-foreground">
                        <th className="py-2 pr-3">Change</th>
                        <th className="py-2 pr-3">Function / Symbol</th>
                        <th className="py-2 pr-3">File</th>
                        <th className="py-2 pr-3">Signature Transition</th>
                        <th className="py-2 pr-3 text-right">Lines Δ</th>
                        <th className="py-2 text-right">Complexity Δ</th>
                      </tr>
                    </thead>
                    <tbody className="divide-y divide-border">
                      {filteredFunctions.map((fn, idx) => (
                        <tr key={`${fn.rel_path}-${fn.name}-${idx}`} className="hover:bg-muted/40">
                          <td className="py-2.5 pr-3 align-top">
                            <Badge variant={changeBadgeVariant(fn.change_kind)}>
                              {fn.change_kind.replaceAll('_', ' ')}
                            </Badge>
                          </td>
                          <td className="py-2.5 pr-3 align-top font-mono font-semibold text-foreground">
                            {fn.name}
                            {fn.renamed_from && (
                              <div className="text-[11px] font-normal text-muted-foreground">
                                from {fn.renamed_from}
                              </div>
                            )}
                          </td>
                          <td className="py-2.5 pr-3 align-top font-mono text-muted-foreground">
                            {fn.rel_path}
                          </td>
                          <td className="py-2.5 pr-3 align-top max-w-md">
                            {fn.signature_before && fn.signature_before !== fn.signature_after && (
                              <div className="font-mono text-[11px] text-destructive line-through break-all">
                                {fn.signature_before}
                              </div>
                            )}
                            {fn.signature_after && (
                              <div className="font-mono text-[11px] text-foreground break-all">
                                {fn.signature_after}
                              </div>
                            )}
                          </td>
                          <td className="py-2.5 pr-3 align-top text-right font-mono tabular-nums">
                            <span
                              className={
                                fn.lines_delta > 0
                                  ? 'text-success'
                                  : fn.lines_delta < 0
                                  ? 'text-rose-500'
                                  : 'text-muted-foreground'
                              }
                            >
                              {fn.lines_delta > 0 ? `+${fn.lines_delta}` : fn.lines_delta}
                            </span>
                          </td>
                          <td className="py-2.5 align-top text-right font-mono tabular-nums">
                            <span
                              className={
                                fn.complexity_delta >= 4
                                  ? 'font-semibold text-warning'
                                  : 'text-muted-foreground'
                              }
                            >
                              {fn.complexity_before ?? '—'} → {fn.complexity_after ?? '—'} (
                              {fn.complexity_delta >= 0
                                ? `+${fn.complexity_delta}`
                                : fn.complexity_delta}
                              )
                            </span>
                          </td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              )}
            </CardContent>
          </Card>
        </>
      )}
    </Page>
  );
}
