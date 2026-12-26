import * as React from 'react';
import { Bar, BarChart, CartesianGrid, Cell, ResponsiveContainer, Tooltip, XAxis, YAxis } from 'recharts';
import {
  ArrowRight,
  BookOpen,
  Users,
  Bug,
  CheckCircle2,
  GitCompareArrows,
  Plug,
  ShieldCheck,
  Terminal,
  Wrench,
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
  Input,
  Page,
  PageHeader,
  StatCard,
} from '@/components/ui/primitives';
import { invokeIpc, type NavViewId, type OverviewTelemetry } from '@/lib/ipc';

export function OverviewView({
  onNavigate,
  onLaunchMission,
}: {
  onNavigate: (view: NavViewId) => void;
  onLaunchMission: (prompt: string, notice?: string) => void;
}) {
  const [telemetry, setTelemetry] = React.useState<OverviewTelemetry | null>(null);
  const [quickPrompt, setQuickPrompt] = React.useState('');
  const [quickAnswer, setQuickAnswer] = React.useState<string | null>(null);
  const [quickCitations, setQuickCitations] = React.useState<
    { kind: string; path: string; title: string }[]
  >([]);
  const [busy, setBusy] = React.useState(false);

  React.useEffect(() => {
    invokeIpc<OverviewTelemetry>('ipc_overview_telemetry')
      .then(setTelemetry)
      .catch(() => {
        // Keep clean initial empty state when offline/outside shell
      });
  }, []);

  async function handleQuickAsk(e: React.FormEvent) {
    e.preventDefault();
    const q = quickPrompt.trim();
    if (!q || busy) return;
    setBusy(true);
    try {
      const res = await invokeIpc<{
        destination: 'knowledge' | 'workspace';
        agents: string[];
        reason: string;
        quick_answer?: string | null;
        citations?: { kind: string; path: string; title: string }[];
      }>('ipc_smart_route_prompt', { prompt: q });

      if (res.destination === 'workspace') {
        setQuickPrompt('');
        onLaunchMission(
          q,
          `Opened Workspace for @${res.agents.join(', @')}. ${res.reason}`
        );
        return;
      }
      setQuickAnswer(res.quick_answer ?? 'No matching source found.');
      setQuickCitations(res.citations ?? []);
    } catch (err) {
      toast.error(String(err));
    } finally {
      setBusy(false);
    }
  }

  const guardrails = [
    ['Approved CDP, UIA and MCP dependencies', telemetry?.guardrails.zero_forbidden_deps],
    ['HTTP checks limited to fixtures', telemetry?.guardrails.loopback_only_probes],
    ['Connector credentials encrypted with DPAPI', telemetry?.guardrails.dpapi_secret_vault],
    ['Confirmation for replays and webhooks', telemetry?.guardrails.human_approval_required],
    [
      !telemetry ? 'Cloud model access' : telemetry.guardrails.cloud_egress_enabled
        ? 'Cloud model access enabled'
        : 'Cloud model access disabled',
      telemetry ? true : undefined,
    ],
  ] as const;

  const sevData = telemetry?.defects_by_severity?.length
    ? telemetry.defects_by_severity
    : [
        { severity: 'critical', count: 0 },
        { severity: 'high', count: 0 },
        { severity: 'medium', count: 0 },
        { severity: 'low', count: 0 },
      ];

  const srcData = telemetry?.defects_by_source?.length
    ? telemetry.defects_by_source
    : [
        { source: 'qa', count: 0 },
        { source: 'qe', count: 0 },
        { source: 'review', count: 0 },
        { source: 'security', count: 0 },
      ];

  return (
    <Page>
      <PageHeader
        title="Overview"
        description="Track defects, rule coverage, and project safeguards."
        actions={
          <>
            <Button variant="outline" onClick={() => onNavigate('gitops-diff')}>
              <GitCompareArrows className="size-3.5" />
              Function Diff
            </Button>
            <Button variant="outline" onClick={() => onNavigate('agents-skills')}>
              <Users className="size-3.5" />
              Agents &amp; MCP
            </Button>
          </>
        }
      />

      {/* Smart Knowledge & Orchestrator Bar */}
      <Card>
        <CardHeader>
          <div className="flex items-center justify-between gap-2">
            <CardTitle className="flex items-center gap-2">
              Ask QA Forge
            </CardTitle>
          </div>
          <CardDescription>
            Ask about rules or source files. Requests to run checks open in Workspace.
          </CardDescription>
        </CardHeader>
        <CardContent className="space-y-3">
          <form onSubmit={handleQuickAsk} className="flex flex-wrap gap-2">
            <Input
              value={quickPrompt}
              onChange={(e) => setQuickPrompt(e.target.value)}
              aria-label="Ask QA Forge" placeholder="How do QA rules work?"
              className="flex-1 min-w-[220px] h-9"
            />
            <Button type="submit" size="lg" disabled={busy || !quickPrompt.trim()}>
              {busy ? 'Working...' : 'Run'}
            </Button>
          </form>

          <div className="flex flex-wrap gap-2">
            {[
              {
                label: 'Compare functions',
                prompt: '@qe @review #qe-function-diff inspect function-level AST diff and blast radius',
                icon: GitCompareArrows,
              },
              {
                label: 'Replay WEB-FORM-001',
                prompt: 'Replay WEB-FORM-001',
                icon: Terminal,
              },
              {
                label: 'Check response headers',
                prompt: '@security #sec-localhost-probes check repository secret hygiene and headers',
                icon: ShieldCheck,
              },
            ].map((p) => {
              const Icon = p.icon;
              return (
                <Button
                  key={p.label}
                  variant="secondary"
                  size="sm"
                  onClick={() => onLaunchMission(p.prompt)}
                >
                  <Icon className="size-3.5 text-primary" />
                  {p.label}
                </Button>
              );
            })}
          </div>

          {quickAnswer && (
            <div className="rounded-lg border border-border bg-background p-3 text-xs space-y-2">
              <div className="whitespace-pre-wrap leading-relaxed">{quickAnswer}</div>
              {quickCitations.length > 0 && (
                <div className="flex flex-wrap gap-1.5 pt-1">
                  {quickCitations.map((c, idx) => (
                    <Badge key={idx} variant="secondary">
                      [{c.kind}] {c.path}
                    </Badge>
                  ))}
                </div>
              )}
              <div className="pt-1">
                <Button
                  variant="outline"
                  size="sm"
                  onClick={() => onLaunchMission(quickPrompt || 'Continue investigation')}
                >
                  Continue in Workspace <ArrowRight className="size-3" />
                </Button>
              </div>
            </div>
          )}
        </CardContent>
      </Card>

      {/* KPI Stat Grid */}
      <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-4">
        <StatCard
          label="Open defects"
          value={telemetry?.defects_open ?? '—'}
          hint={telemetry ? `${telemetry.defects_critical_high} critical or high · ${telemetry.defects_total} total` : undefined}
          icon={<Bug className="size-4 text-destructive" />}
        />
        <StatCard
          label="Verified QA rules"
          value={telemetry ? `${telemetry.verified_rules}/${telemetry.total_rules}` : '—'}
          hint="Of approved rules"
          icon={<CheckCircle2 className="size-4 text-primary" />}
        />
        <StatCard
          label="MCP tools"
          value={telemetry?.mcp_tools_count ?? '—'}
          hint="Protocol 2025-11-25"
          icon={<Plug className="size-4 text-primary" />}
        />
        <StatCard
          label="Specialists and skills"
          value={telemetry ? `${telemetry.specialists_count} · ${telemetry.skills_count}` : '—'}
          hint={telemetry ? `${telemetry.snapshots_count} indexed snapshots` : undefined}
          icon={<BookOpen className="size-4 text-primary" />}
        />
      </div>

      {/* Charts + Guardrails */}
      <div className="grid gap-4 lg:grid-cols-3">
        <Card>
          <CardHeader>
            <CardTitle>Defects by severity</CardTitle>
          </CardHeader>
          <CardContent className="h-48">
            <ResponsiveContainer width="100%" height="100%">
              <BarChart data={sevData}>
                <CartesianGrid vertical={false} stroke="var(--border)" />
                <XAxis dataKey="severity" stroke="var(--muted-foreground)" tick={{ fontSize: 11 }} />
                <YAxis allowDecimals={false} stroke="var(--muted-foreground)" tick={{ fontSize: 11 }} width={28} />
                <Tooltip cursor={{ fill: "var(--muted)" }} contentStyle={{ fontSize: 12, borderRadius: 8, background: "var(--card)", borderColor: "var(--border)", color: "var(--foreground)" }} itemStyle={{ color: "var(--foreground)" }} />
                <Bar dataKey="count" fill="var(--chart-2)" radius={[3, 3, 0, 0]}>
                  {sevData.map(({ severity, count }) => (
                    <Cell key={severity} fill={count > 0 && severity === 'critical' ? 'var(--destructive)' :
                      count > 0 && severity === 'high' ? 'var(--warning)' : 'var(--chart-2)'} />
                  ))}
                </Bar>
              </BarChart>
            </ResponsiveContainer>
          </CardContent>
        </Card>

        <Card>
          <CardHeader>
            <CardTitle>Findings by source</CardTitle>
          </CardHeader>
          <CardContent className="h-48">
            <ResponsiveContainer width="100%" height="100%">
              <BarChart data={srcData}>
                <CartesianGrid vertical={false} stroke="var(--border)" />
                <XAxis dataKey="source" stroke="var(--muted-foreground)" tick={{ fontSize: 11 }} />
                <YAxis allowDecimals={false} stroke="var(--muted-foreground)" tick={{ fontSize: 11 }} width={28} />
                <Tooltip cursor={{ fill: "var(--muted)" }} contentStyle={{ fontSize: 12, borderRadius: 8, background: "var(--card)", borderColor: "var(--border)", color: "var(--foreground)" }} itemStyle={{ color: "var(--foreground)" }} />
                <Bar dataKey="count" fill="var(--chart-2)" radius={[3, 3, 0, 0]} />
              </BarChart>
            </ResponsiveContainer>
          </CardContent>
        </Card>

        <Card>
          <CardHeader>
            <CardTitle className="flex items-center gap-1.5">
              <Wrench className="size-4 text-primary" />
              Guardrails
            </CardTitle>
          </CardHeader>
          <CardContent className="divide-y divide-border">
            {guardrails.map(([label, ok]) => (
              <div
                key={label}
                className="flex items-center justify-between gap-2 py-2 text-xs"
              >
                <span className="leading-snug">{label}</span>
                <span className={ok ? 'text-success' : 'text-warning'}>{ok ? 'Active' : ok === undefined ? 'Unavailable' : 'Check'}</span>
              </div>
            ))}
          </CardContent>
        </Card>
      </div>
    </Page>
  );
}
