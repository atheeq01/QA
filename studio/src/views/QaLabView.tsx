import * as React from 'react';
import {
  Activity,
  Camera,
  Code2,
  Database,
  Monitor,
  Play,
  ShieldAlert,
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
  Label,
  Page,
  PageHeader,
  SelectNative,
  Textarea,
} from '@/components/ui/primitives';
import { invokeIpc } from '@/lib/ipc';

type LabTab = 'cdp' | 'uia' | 'visual' | 'qe' | 'security' | 'api-oracle';

const FIXTURE_URL = 'http://127.0.0.1:4173/';
const FIXTURE_HURL_CONTRACT = 'GET /\nHTTP 200\n[Asserts]\nstatus == 200\nduration_ms < 2000';

export function QaLabView({ onReturn }: { onReturn: () => void }) {
  const [tab, setTab] = React.useState<LabTab>('cdp');
  const [busy, setBusy] = React.useState(false);
  const [resultTitle, setResultTitle] = React.useState('Results');
  const [resultJson, setResultJson] = React.useState<unknown>(null);

  // Inputs
  const [uiaTarget, setUiaTarget] = React.useState<'winforms' | 'wpf'>('winforms');
  const [baselinePath, setBaselinePath] = React.useState('');
  const [currentPath, setCurrentPath] = React.useState('');
  const [loadVus, setLoadVus] = React.useState('4');
  const [loadSecs, setLoadSecs] = React.useState('3');
  const [p95Budget, setP95Budget] = React.useState('400');

  async function runAction(title: string, cmd: string, args: Record<string, unknown> = {}) {
    setBusy(true);
    setResultTitle(`Running ${title}...`);
    try {
      const res = await invokeIpc<unknown>(cmd, args);
      setResultTitle(title);
      setResultJson(res);
      toast.success(`${title} finished`);
    } catch (err) {
      setResultTitle(`${title} (error)`);
      setResultJson({ error: String(err) });
      toast.error(String(err));
    } finally {
      setBusy(false);
    }
  }

  const tabs: { id: LabTab; label: string; desc: string; icon: React.ComponentType<{ className?: string }> }[] = [
    { id: 'cdp', label: 'Browser', desc: 'CDP inspection and accessibility', icon: Activity },
    { id: 'uia', label: 'Windows', desc: 'WinForms and WPF', icon: Monitor },
    { id: 'visual', label: 'Screenshots', desc: 'Compare two PNG files', icon: Camera },
    { id: 'qe', label: 'Source code', desc: 'Duplicates and dependencies', icon: Code2 },
    { id: 'security', label: 'Security', desc: 'Headers, secrets and lockfiles', icon: ShieldAlert },
    { id: 'api-oracle', label: 'API and data', desc: 'HTTP, load and SQLite checks', icon: Database },
  ];

  return (
    <Page>
      <PageHeader
        title="Demo tools"
        description="Try built-in checks against QA Forge’s demo targets."
        actions={<Button variant="outline" onClick={onReturn}>Back to project checks</Button>}
      />

      {/* Category Switcher */}
      <div className="grid grid-cols-2 gap-2 md:grid-cols-3 xl:grid-cols-6">
        {tabs.map((t) => {
          const Icon = t.icon;
          const active = tab === t.id;
          return (
            <button
              key={t.id}
              type="button"
              onClick={() => setTab(t.id)}
              aria-pressed={active}
              className={`flex flex-col items-start gap-1 rounded-xl border p-3 text-left transition-colors cursor-pointer ${
                active
                  ? 'border-primary bg-card text-foreground'
                  : 'border-border bg-card text-muted-foreground hover:border-[var(--border-hover)]'
              }`}
            >
              <Icon className={`size-4 ${active ? 'text-primary' : 'text-muted-foreground'}`} />
              <div className="text-xs font-semibold text-foreground">{t.label}</div>
              <div className="text-[11px] leading-tight text-muted-foreground">{t.desc}</div>
            </button>
          );
        })}
      </div>

      <div className="grid gap-4 lg:grid-cols-5">
        {/* Left Controls */}
        <Card className="lg:col-span-2">
          <CardHeader>
            <CardTitle>{tabs.find((t) => t.id === tab)?.label}</CardTitle>
            <CardDescription>{tabs.find((t) => t.id === tab)?.desc}</CardDescription>
          </CardHeader>
          <CardContent className="space-y-3 text-xs">
            {tab === 'cdp' && (
              <div className="space-y-2">
                <p className="text-muted-foreground">
                  Inspect the approved web fixture or check its contrast and styles.
                </p>
                <Button
                  className="w-full"
                  disabled={busy}
                  onClick={() => void runAction('CDP page snapshot', 'ipc_lab_cdp_inspect')}
                >
                  <Play className="size-3.5" /> Capture page and accessibility tree
                </Button>
                <Button
                  className="w-full"
                  variant="secondary"
                  disabled={busy}
                  onClick={() => void runAction('Contrast and styles', 'ipc_lab_design_audit')}
                >
                  <Play className="size-3.5" /> Check contrast and styles
                </Button>
              </div>
            )}

            {tab === 'uia' && (
              <div className="space-y-2.5">
                <div className="space-y-1">
                  <Label>Windows target</Label>
                  <SelectNative
                    className="w-full"
                    value={uiaTarget}
                    onChange={(e) => setUiaTarget(e.target.value as 'winforms' | 'wpf')}
                  >
                    <option value="winforms">WinForms fixture (.NET UIA)</option>
                    <option value="wpf">WPF fixture (.NET UIA)</option>
                  </SelectNative>
                </div>
                <Button
                  className="w-full"
                  disabled={busy}
                  onClick={() =>
                    void runAction('Windows UIA Contract Check', 'ipc_lab_windows_contracts')
                  }
                >
                  <Play className="size-3.5" /> Check UIA contracts
                </Button>
                <Button
                  className="w-full"
                  variant="secondary"
                  disabled={busy}
                  onClick={() =>
                    void runAction(`Windows UIA Smoke (${uiaTarget})`, 'ipc_lab_windows_smoke', {
                      target: uiaTarget,
                    })
                  }
                >
                  <Play className="size-3.5" /> Inspect {uiaTarget.toUpperCase()}
                </Button>
              </div>
            )}

            {tab === 'visual' && (
              <div className="space-y-2.5">
                <div className="space-y-1">
                  <Label>Baseline PNG</Label>
                  <Input
                    value={baselinePath}
                    onChange={(e) => setBaselinePath(e.target.value)}
                    placeholder=".qa-data/screenshots/baseline.png"
                  />
                </div>
                <div className="space-y-1">
                  <Label>Current PNG</Label>
                  <Input
                    value={currentPath}
                    onChange={(e) => setCurrentPath(e.target.value)}
                    placeholder=".qa-data/screenshots/current.png"
                  />
                </div>
                <Button
                  className="w-full"
                  disabled={busy || !baselinePath.trim() || !currentPath.trim()}
                  onClick={() =>
                    void runAction('Screenshot comparison', 'ipc_lab_visual_diff', {
                      baselinePath: baselinePath.trim(),
                      currentPath: currentPath.trim(),
                    })
                  }
                >
                  <Camera className="size-3.5" /> Compare screenshots
                </Button>
              </div>
            )}

            {tab === 'qe' && (
              <div className="space-y-2">
                <Button
                  className="w-full"
                  disabled={busy}
                  onClick={() =>
                    void runAction('Module boundaries and cycles', 'ipc_lab_arch_boundaries')
                  }
                >
                  <Play className="size-3.5" /> Check boundaries and cycles
                </Button>
                <Button
                  className="w-full"
                  variant="secondary"
                  disabled={busy}
                  onClick={() =>
                    void runAction('Complexity and duplicates', 'ipc_lab_repo_quality')
                  }
                >
                  <Play className="size-3.5" /> Find complex and duplicate functions
                </Button>
              </div>
            )}

            {tab === 'security' && (
              <div className="space-y-2.5">
                <p className="text-muted-foreground">
                  The response header audit uses the approved web fixture at <code>{FIXTURE_URL}</code>.
                </p>
                <Button
                  className="w-full"
                  disabled={busy}
                  onClick={() =>
                    void runAction('Fixture Response Header Audit', 'ipc_lab_security_probes', {
                      baseUrl: FIXTURE_URL,
                    })
                  }
                >
                  <ShieldAlert className="size-3.5" /> Check response headers
                </Button>
                <Button
                  className="w-full"
                  variant="secondary"
                  disabled={busy}
                  onClick={() =>
                    void runAction('Git Secret & Lockfile Audit', 'ipc_lab_repo_security_audit')
                  }
                >
                  <Play className="size-3.5" /> Check Git history and lockfiles
                </Button>
              </div>
            )}

            {tab === 'api-oracle' && (
              <div className="space-y-2.5">
                <p className="text-muted-foreground">
                  The Hurl contract and smoke load use the approved web fixture at <code>{FIXTURE_URL}</code>.
                </p>
                <div className="space-y-1">
                  <Label htmlFor="lab-hurl-contract">Hurl contract</Label>
                  <Textarea
                    id="lab-hurl-contract"
                    rows={4}
                    className="font-mono"
                    value={FIXTURE_HURL_CONTRACT}
                    readOnly
                  />
                </div>
                <Button
                  className="w-full"
                  disabled={busy}
                  onClick={() =>
                    void runAction('Hurl contract', 'ipc_lab_run_hurl', {
                      baseUrl: FIXTURE_URL,
                      hurlText: FIXTURE_HURL_CONTRACT,
                    })
                  }
                >
                  <Play className="size-3.5" /> Run Hurl check
                </Button>

                <div className="grid grid-cols-3 gap-1.5 pt-1">
                  <div>
                    <Label>Users (up to 8)</Label>
                    <Input value={loadVus} onChange={(e) => setLoadVus(e.target.value)} />
                  </div>
                  <div>
                    <Label>Seconds (up to 10)</Label>
                    <Input value={loadSecs} onChange={(e) => setLoadSecs(e.target.value)} />
                  </div>
                  <div>
                    <Label>p95 limit (ms)</Label>
                    <Input value={p95Budget} onChange={(e) => setP95Budget(e.target.value)} />
                  </div>
                </div>
                <Button
                  className="w-full"
                  variant="secondary"
                  disabled={busy}
                  onClick={() =>
                    void runAction('Load test', 'ipc_lab_smoke_load', {
                      url: FIXTURE_URL,
                      vus: Number(loadVus) || 2,
                      durationSecs: Number(loadSecs) || 2,
                      p95BudgetMs: Number(p95Budget) || 500,
                    })
                  }
                >
                  <Play className="size-3.5" /> Run load test
                </Button>
                <Button
                  className="w-full"
                  variant="outline"
                  disabled={busy}
                  onClick={() =>
                    void runAction('SQLite data check', 'ipc_lab_business_oracle')
                  }
                >
                  <Database className="size-3.5" /> Check SQLite data
                </Button>
              </div>
            )}
          </CardContent>
        </Card>

        {/* Right Structured Output Viewer */}
        <Card className="lg:col-span-3">
          <CardHeader>
            <div className="flex items-center justify-between gap-2">
              <CardTitle>{resultTitle}</CardTitle>
              {busy && <Badge variant="outline">Running</Badge>}
            </div>
            <CardDescription>
              Results and evidence from the selected check.
            </CardDescription>
          </CardHeader>
          <CardContent>
            <pre className="max-h-[480px] overflow-auto rounded-lg border border-border bg-background p-3 font-mono text-[11px] leading-relaxed">
              {resultJson
                ? JSON.stringify(resultJson, null, 2)
                : 'Run a check to see its results.'}
            </pre>
          </CardContent>
        </Card>
      </div>
    </Page>
  );
}
