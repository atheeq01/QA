import * as React from 'react';
import { CheckCircle2, ClipboardCheck, RefreshCw, ShieldAlert } from 'lucide-react';
import {
  Badge,
  Button,
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
  Page,
  PageHeader,
  SelectNative,
  StatCard,
} from '@/components/ui/primitives';
import { invokeIpc } from '@/lib/ipc';
import type { CodeWorkspace } from '@/lib/workspace';

interface ReviewFinding {
  id: string;
  rule: string;
  severity: string;
  symbolId: string;
  snapshot: string;
  path: string;
  lines: [number, number];
  evidenceIds: string[];
  edgeIds: string[];
  trigger: string;
  expected: string;
  impact: string;
  counterevidence: string;
  suggestedFix: string;
  regressionTest: string;
  status: string;
  occurrence_count?: number;
}

interface QualityOverviewPayload {
  gate_passed: boolean;
  files_scanned: number;
  total_functions: number;
  parse_error_files: number;
  skipped_files: number;
  truncated: boolean;
  high_complexity: { path: string; name: string; cyclomatic_complexity: number; line_count: number }[];
  duplicate_groups: { fingerprint: string; occurrences: { path: string; name: string; start_line: number }[] }[];
  boundary_violations: { rule: string; from_path: string; target: string; detail: string }[];
  cycles: string[][];
  forbidden_deps_found: string[];
  lockfiles_verified: number;
  lockfile_audit_passed: boolean;
  review?: {
    snapshot: string;
    findings: ReviewFinding[];
    design_risks: ReviewFinding[];
    unverified_hypotheses: ReviewFinding[];
    gaps: { kind: string; detail: string }[];
    llm_status: string;
  } | null;
}

export function CodeQualityView({ workspace }: { workspace?: CodeWorkspace }) {
  const [target, setTarget] = React.useState(workspace?.id ?? 'workspace');
  const [data, setData] = React.useState<QualityOverviewPayload | null>(null);
  const [busy, setBusy] = React.useState(false);
  const [error, setError] = React.useState('');

  const scan = React.useCallback(async (useLlm = false) => {
    setBusy(true);
    setData(null);
    setError('');
    try {
      const res = await invokeIpc<QualityOverviewPayload>('ipc_code_quality_overview', {
        target,
        useLlm,
      });
      setData(res);
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  }, [target]);

  React.useEffect(() => {
    void scan();
  }, [scan]);

  const gatePassed = data?.gate_passed;

  return (
    <Page>
      <PageHeader
        title="Code Quality"
        badge={<Badge variant={gatePassed ? 'success' : 'warning'}>{target.startsWith('folder-') ? 'Folder scan' : gatePassed ? 'Passed' : 'Review needed'}</Badge>}
        description="Scan Rust, TypeScript/TSX, Python, and C# for complex or duplicate functions, circular imports, and dependency rules."
        actions={
          <>
            <SelectNative value={target} onChange={(e) => setTarget(e.target.value)} disabled={busy}>
              <option value="workspace">QA Forge Workspace</option>
              <option value="web-fixture">Approved Web Fixture</option>
              <option value="tauri-fixture">Approved Tauri Fixture</option>
              <option value="spil-reo">Reference Clone (SPIL-REO)</option>
              {workspace && <option value={workspace.id}>Selected Folder</option>}
            </SelectNative>
            <Button onClick={() => void scan(false)} disabled={busy}>
              <RefreshCw className={`size-3.5 ${busy ? 'animate-spin' : ''}`} />
              {busy ? 'Scanning...' : 'Rescan'}
            </Button>
            <Button variant="outline" data-testid="code-quality-ai-review" onClick={() => void scan(true)} disabled={busy}>
              AI Deep Review
            </Button>
          </>
        }
      />
      {error && <p role="alert" className="break-words text-sm text-destructive">{error}</p>}

      {workspace && target === workspace.id && (
        <Card>
          <CardHeader>
            <CardTitle className="break-all font-mono">{workspace.path}</CardTitle>
            <CardDescription>
              {workspace.inventory.files} files · {workspace.inventory.packages.length} manifests
              {' · '}{workspace.inventory.skipped} skipped
              {workspace.inventory.limited && ' · Inventory limit reached'}
              {' · '}{workspace.git ? 'Git history available' : 'Folder inspection'}
            </CardDescription>
          </CardHeader>
          {workspace.inventory.packages.length > 0 && (
            <CardContent>
              <ul className="max-h-48 overflow-y-auto text-sm">
                {workspace.inventory.packages.map(({ manifest, ecosystem }) => (
                  <li key={manifest} className="break-all">{ecosystem} · <code>{manifest}</code></li>
                ))}
              </ul>
            </CardContent>
          )}
        </Card>
      )}

      <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-4">
        <StatCard
          label="Files and functions"
          value={data ? `${data.files_scanned} / ${data.total_functions}` : '—'}
          hint={data ? `${data.parse_error_files} parse errors · ${data.skipped_files} skipped${data.truncated ? ' · scan limit reached' : ''}` : undefined}
          icon={<ClipboardCheck className="size-4 text-primary" />}
        />
        <StatCard
          label="Behavioral findings"
          value={data?.review?.findings.length ?? 0}
          hint={data?.review ? `${data.review.design_risks.length} SOLID risks · snapshot ${data.review.snapshot.slice(0, 8)}` : 'Evidence-based review'}
        />
        <StatCard
          label="Boundary and cycle issues"
          value={data ? data.boundary_violations.length + data.cycles.length : 0}
          hint={`${data?.cycles.length ?? 0} module cycles`}
          icon={<ShieldAlert className="size-4 text-warning" />}
        />
        <StatCard
          label="Disallowed dependencies"
          value={data?.forbidden_deps_found.length ?? 0}
          hint={data ? `${data.lockfiles_verified} lockfiles audited${data.lockfile_audit_passed ? '' : ' · review required'}` : undefined}
          icon={<CheckCircle2 className="size-4 text-success" />}
        />
      </div>

      {data && data.forbidden_deps_found.length > 0 && (
        <Card className="border-destructive/40 bg-destructive/10">
          <CardHeader>
            <CardTitle className="text-destructive">Disallowed automation dependencies</CardTitle>
            <CardDescription>
              These dependencies match QA Forge's automation dependency policy.
            </CardDescription>
          </CardHeader>
          <CardContent className="flex flex-wrap gap-1.5">
            {data.forbidden_deps_found.map((dep, i) => (
              <Badge key={i} variant="destructive" className="font-mono">
                {dep}
              </Badge>
            ))}
          </CardContent>
        </Card>
      )}

      {data?.review && (
        <div className="grid gap-4 lg:grid-cols-2">
          <Card data-testid="code-quality-findings">
            <CardHeader>
              <CardTitle>Behavioral defects & evidence ({data.review.findings.length})</CardTitle>
              <CardDescription>Ranked by consequence and evidence quality (snapshot {data.review.snapshot})</CardDescription>
            </CardHeader>
            <CardContent className="space-y-2 max-h-96 overflow-y-auto text-xs">
              {data.review.findings.length === 0 ? (
                <p className="text-muted-foreground">No behavioral defects detected in scanned scope.</p>
              ) : (
                data.review.findings.map((f) => (
                  <div key={f.id} className="space-y-1 rounded-lg border border-border p-2.5">
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <span className="font-mono font-semibold">{f.rule}</span>
                      <div className="flex gap-1">
                        <Badge variant={f.severity === 'critical' ? 'destructive' : 'warning'}>{f.severity}</Badge>
                        <Badge variant="secondary">{f.status}</Badge>
                        {(f.occurrence_count ?? 1) > 1 && <Badge variant="secondary">{f.occurrence_count}x</Badge>}
                      </div>
                    </div>
                    <div className="font-mono text-[11px] text-muted-foreground">{f.path}:{f.lines[0]}–{f.lines[1]} · {f.symbolId}</div>
                    <p><strong>Impact:</strong> {f.impact}</p>
                    <p><strong>Trigger:</strong> {f.trigger}</p>
                    <p><strong>Fix:</strong> {f.suggestedFix}</p>
                    <p className="text-muted-foreground"><strong>Test:</strong> {f.regressionTest} · <strong>Counterevidence:</strong> {f.counterevidence}</p>
                  </div>
                ))
              )}
            </CardContent>
          </Card>

          <Card data-testid="code-quality-design-risks">
            <CardHeader>
              <CardTitle>SOLID & architecture risks ({data.review.design_risks.length})</CardTitle>
              <CardDescription>Design risks and coverage gaps ({data.review.gaps.length} gaps · {data.review.llm_status})</CardDescription>
            </CardHeader>
            <CardContent className="space-y-2 max-h-96 overflow-y-auto text-xs">
              {data.review.design_risks.length === 0 ? (
                <p className="text-muted-foreground">No SOLID design risks flagged.</p>
              ) : (
                data.review.design_risks.map((f) => (
                  <div key={f.id} className="space-y-1 rounded-lg border border-border p-2.5">
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <span className="font-mono font-semibold">{f.rule}</span>
                      <Badge variant="secondary">{f.status}</Badge>
                    </div>
                    <div className="font-mono text-[11px] text-muted-foreground">{f.path}:{f.lines[0]}–{f.lines[1]}</div>
                    <p>{f.impact}</p>
                    <p><strong>Remedy:</strong> {f.suggestedFix}</p>
                  </div>
                ))
              )}
              {data.review.gaps.map((g, idx) => (
                <p key={idx} className="text-muted-foreground">[{g.kind}] {g.detail}</p>
              ))}
            </CardContent>
          </Card>
        </div>
      )}

      <div className="grid gap-4 lg:grid-cols-2">
        <Card>
          <CardHeader>
            <CardTitle>Optional complexity diagnostics ({data?.high_complexity.length ?? 0})</CardTitle>
            <CardDescription>Advisory cyclomatic complexity ≥ 10 (not treated as defects alone)</CardDescription>
          </CardHeader>
          <CardContent className="space-y-1.5 max-h-80 overflow-y-auto text-xs">
            <details data-testid="optional-complexity-diagnostics">
              <summary className="cursor-pointer font-medium">Show complexity & size metrics</summary>
              <div className="mt-2 space-y-1.5">
                {(data?.high_complexity ?? []).length === 0 ? (
                  <p className="text-muted-foreground">No functions above this threshold.</p>
                ) : (
                  data?.high_complexity.slice(0, 25).map((fn, idx) => (
                    <div
                      key={idx}
                      className="flex items-center justify-between gap-2 rounded-lg border border-border px-2.5 py-1.5"
                    >
                      <div className="min-w-0">
                        <div className="font-mono font-semibold truncate">{fn.name}</div>
                        <div className="font-mono text-[11px] text-muted-foreground truncate">{fn.path}</div>
                      </div>
                      <Badge variant={fn.cyclomatic_complexity >= 18 ? 'warning' : 'secondary'}>
                        CC {fn.cyclomatic_complexity} · {fn.line_count}L
                      </Badge>
                    </div>
                  ))
                )}
              </div>
            </details>
          </CardContent>
        </Card>

        <Card>
          <CardHeader>
            <CardTitle>Duplicates and boundary rules</CardTitle>
            <CardDescription>Matching function bodies and imports that break layer rules.</CardDescription>
          </CardHeader>
          <CardContent className="space-y-2 max-h-80 overflow-auto text-xs [overflow-wrap:anywhere]">
            {(data?.boundary_violations ?? []).map((v, i) => (
              <div key={`b-${i}`} className="rounded-lg border border-border bg-warning-surface p-2">
                <div className="font-semibold text-warning">{v.rule}</div>
                <div className="font-mono text-[11px]">{v.from_path} → {v.target}</div>
                <div className="text-muted-foreground">{v.detail}</div>
              </div>
            ))}
            {(data?.duplicate_groups ?? []).slice(0, 12).map((g) => (
              <div key={g.fingerprint} className="rounded-lg border border-border p-2 space-y-1">
                <div className="font-mono text-[11px] text-muted-foreground">
                  Body SHA-256 {g.fingerprint.slice(0, 14)} ({g.occurrences.length} copies)
                </div>
                {g.occurrences.map((occ, j) => (
                  <div key={j} className="font-mono text-xs">
                    {occ.path}:{occ.start_line} · <span className="font-semibold">{occ.name}</span>
                  </div>
                ))}
              </div>
            ))}
            {data &&
              data.boundary_violations.length === 0 &&
              data.duplicate_groups.length === 0 && (
                <p className="text-muted-foreground">No duplicate functions or boundary issues.</p>
              )}
          </CardContent>
        </Card>
      </div>
    </Page>
  );
}
