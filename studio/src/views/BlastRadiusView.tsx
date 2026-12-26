import { Badge, Card, CardContent, CardHeader, CardTitle } from '@/components/ui/primitives';
import type { BlastRadiusReport } from '@/lib/ipc';
import { shortSha } from '@/lib/utils';

const decisions = {
  no_changes: 'No changes',
  focused: 'Focused regression scope',
  broaden_regression: 'Broaden regression scope',
  unable_to_verify: 'Unable to verify',
};

export function BlastRadiusView({ report }: { report: BlastRadiusReport }) {
  const levels = [
    ['L1 Code', report.l1_code],
    ['L2 Dependencies', report.l2_dependencies],
    ['L3 System', report.l3_system],
    ['L4 Business', report.l4_business],
  ] as const;

  return (
    <Card>
      <CardHeader className="gap-2">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <CardTitle>Blast radius</CardTitle>
          <Badge variant={report.unable_to_verify ? 'warning' : 'secondary'}>{decisions[report.decision]}</Badge>
        </div>
        <p className="text-xs text-muted-foreground">
          <span title={report.base_commit}>{shortSha(report.base_commit)}</span>
          {' → '}
          <span title={report.head_commit}>{shortSha(report.head_commit)}</span>
          {' · Graph '}
          <span title={report.head_graph_revision}>{shortSha(report.head_graph_revision)}</span>
        </p>
      </CardHeader>
      <CardContent className="space-y-3 text-sm">
        {report.unable_to_verify && <p>Current evidence is insufficient to verify the regression scope.</p>}
        {levels.map(([label, findings], index) => (
          <details key={label} className="rounded-md border border-border p-3" open={index === 0 ? true : undefined}>
            <summary className="cursor-pointer font-medium">{label} · {findings.length}</summary>
            {findings.length === 0 ? <p className="mt-2 text-muted-foreground">No supported links found.</p> : (
              <ul className="mt-2 max-h-96 divide-y divide-border overflow-y-auto">
                {findings.map((finding) => (
                  <li key={JSON.stringify(finding)} className="space-y-1 py-2">
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="break-all font-medium">{finding.label}</span>
                      <Badge variant={finding.provenance === 'unknown' ? 'warning' : 'outline'}>{finding.provenance}</Badge>
                      <span className="font-mono text-xs text-muted-foreground" title={finding.commit}>{shortSha(finding.commit)}</span>
                    </div>
                    <p className="break-all text-xs text-muted-foreground">{finding.via && `${finding.via} · `}{finding.source}</p>
                  </li>
                ))}
              </ul>
            )}
          </details>
        ))}
        <details className="rounded-md border border-border p-3">
          <summary className="cursor-pointer font-medium">L5 Tests · {report.l5_tests.length}</summary>
          {report.l5_tests.length === 0 ? <p className="mt-2 text-muted-foreground">No supported test mappings found.</p> : (
            <ul className="mt-2 max-h-96 divide-y divide-border overflow-y-auto">
              {report.l5_tests.map((test) => (
                <li key={JSON.stringify(test)} className="space-y-1 py-2">
                  <div className="flex flex-wrap items-center gap-2">
                    <span className="break-all font-medium">{test.case_id}</span>
                    <Badge variant={test.disposition === 'selected' || test.disposition === 'excluded' ? 'outline' : 'warning'}>{test.disposition}</Badge>
                    <span title={test.commit} className="font-mono text-xs text-muted-foreground">{shortSha(test.commit)}</span>
                  </div>
                  <p className="text-xs text-muted-foreground">{test.reason}</p>
                </li>
              ))}
            </ul>
          )}
        </details>
        {report.unknowns.length > 0 && (
          <details open className="rounded-md border border-border p-3">
            <summary className="cursor-pointer font-medium">Coverage gaps · {report.unknowns.length}</summary>
            <ul className="mt-2 max-h-72 space-y-2 overflow-y-auto">
              {report.unknowns.map(({ path, reason, critical }) => (
                <li key={JSON.stringify([path, reason, critical])} className="break-words">
                  {critical && <Badge variant="warning" className="mr-2">Critical</Badge>}
                  {path && <span className="font-mono text-xs">{path} · </span>}{reason}
                </li>
              ))}
            </ul>
          </details>
        )}
      </CardContent>
    </Card>
  );
}
