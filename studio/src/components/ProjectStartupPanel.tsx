import * as React from 'react';
import { Play, RefreshCw, Square, Terminal } from 'lucide-react';
import { Badge, Button, Card, CardContent, CardHeader, CardTitle } from '@/components/ui/primitives';
import { invokeIpc } from '@/lib/ipc';

export type ServiceRole = 'backend' | 'frontend' | 'worker' | 'desktop';
export type ServiceRunStatus = 'starting' | 'ready' | 'exited' | 'failed' | 'stopped';

export interface ProcessCommandSpec {
  command: string;
  args: string[];
  cwd: string;
  timeout_secs: number;
}

export interface StartupService {
  id: string;
  name: string;
  role: ServiceRole;
  framework: string;
  cwd: string;
  command: ProcessCommandSpec | null;
  url: string | null;
  ready_url: string | null;
  port: number | null;
  env_hints: string[];
  missing_deps: string | null;
  evidence: string[];
  can_auto_start: boolean;
  notes: string[];
}

export interface ProjectStartupPlan {
  schema_version: number;
  workspace_id: string;
  app_kind: string;
  services: StartupService[];
  primary_frontend_url: string | null;
  primary_backend_url: string | null;
  prerequisites: string[];
  readme_hints: string[];
  summary: string;
}

export interface RunningServiceSnapshot {
  id: string;
  name: string;
  role: ServiceRole;
  status: ServiceRunStatus;
  pid: number | null;
  url: string | null;
  command_display: string;
  recent_logs: string[];
  error: string | null;
}

export interface ProjectSessionSnapshot {
  workspace_id: string | null;
  running: boolean;
  services: RunningServiceSnapshot[];
  primary_frontend_url: string | null;
  primary_backend_url: string | null;
}

export interface ServiceHealthCheck {
  id: string;
  name: string;
  role: ServiceRole;
  process_alive: boolean;
  pid: number | null;
  url: string | null;
  http_status: number | null;
  latency_ms: number | null;
  reachable: boolean;
  detail: string;
}

export interface ProjectHealthReport {
  workspace_id: string;
  any_running: boolean;
  all_reachable: boolean;
  checks: ServiceHealthCheck[];
  summary: string;
}

export function useProjectStartup(workspaceId?: string) {
  const [plan, setPlan] = React.useState<ProjectStartupPlan | null>(null);
  const [session, setSession] = React.useState<ProjectSessionSnapshot | null>(null);
  const [analyzing, setAnalyzing] = React.useState(false);
  const [starting, setStarting] = React.useState(false);
  const [error, setError] = React.useState<string | null>(null);

  const analyze = React.useCallback(async () => {
    if (!workspaceId) return;
    setAnalyzing(true);
    setError(null);
    try {
      const next = await invokeIpc<ProjectStartupPlan>('ipc_analyze_project_startup', { id: workspaceId });
      setPlan(next);
    } catch (err) {
      setError(String(err));
    } finally {
      setAnalyzing(false);
    }
  }, [workspaceId]);

  const refreshStatus = React.useCallback(async () => {
    try {
      const next = await invokeIpc<ProjectSessionSnapshot>('ipc_project_startup_status', {});
      setSession(next);
    } catch {
      // ignore background poll errors
    }
  }, []);

  const start = React.useCallback(
    async (serviceIds?: string[]) => {
      if (!workspaceId) return;
      setStarting(true);
      setError(null);
      try {
        const next = await invokeIpc<ProjectSessionSnapshot>('ipc_start_project_services', {
          id: workspaceId,
          serviceIds: serviceIds ?? null,
        });
        setSession(next);
      } catch (err) {
        setError(String(err));
      } finally {
        setStarting(false);
      }
    },
    [workspaceId]
  );

  const stop = React.useCallback(async () => {
    setError(null);
    try {
      const next = await invokeIpc<ProjectSessionSnapshot>('ipc_stop_project_services', {});
      setSession(next);
    } catch (err) {
      setError(String(err));
    }
  }, []);

  React.useEffect(() => {
    setPlan(null);
    setError(null);
    if (workspaceId) {
      void analyze();
      void refreshStatus();
    }
  }, [workspaceId, analyze, refreshStatus]);

  React.useEffect(() => {
    if (!session?.running) return;
    const timer = window.setInterval(() => {
      void refreshStatus();
    }, 2000);
    return () => window.clearInterval(timer);
  }, [session?.running, refreshStatus]);

  return { plan, session, analyzing, starting, error, analyze, start, stop, refreshStatus };
}

interface ProjectStartupPanelProps {
  plan: ProjectStartupPlan | null;
  session: ProjectSessionSnapshot | null;
  analyzing: boolean;
  starting: boolean;
  error: string | null;
  onAnalyze: () => void;
  onStart: (serviceIds?: string[]) => void;
  onStop: () => void;
}

export function ProjectStartupPanel({
  plan,
  session,
  analyzing,
  starting,
  error,
  onAnalyze,
  onStart,
  onStop,
}: ProjectStartupPanelProps) {
  const [selectedIds, setSelectedIds] = React.useState<string[]>([]);

  React.useEffect(() => {
    if (!plan) return;
    setSelectedIds(plan.services.filter(s => s.can_auto_start).map(s => s.id));
  }, [plan]);

  const toggleId = (id: string) => {
    setSelectedIds(prev => (prev.includes(id) ? prev.filter(x => x !== id) : [...prev, id]));
  };

  return (
    <div className="space-y-4 text-sm" data-testid="project-startup-panel">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div>
          <p className="font-medium text-foreground">{plan?.summary ?? 'Analyze the project to discover startup commands.'}</p>
          {plan && <p className="text-xs text-muted-foreground">Detected stack: {plan.app_kind}</p>}
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <Button type="button" variant="outline" size="sm" disabled={analyzing || starting} onClick={onAnalyze}>
            <RefreshCw className={`size-3.5 ${analyzing ? 'animate-spin' : ''}`} />
            {analyzing ? 'Analyzing...' : 'Re-analyze'}
          </Button>
          {session?.running ? (
            <Button type="button" variant="destructive" size="sm" onClick={onStop} data-testid="startup-stop-btn">
              <Square className="size-3.5" /> Stop Project
            </Button>
          ) : (
            <Button
              type="button"
              size="sm"
              disabled={starting || analyzing || selectedIds.length === 0}
              onClick={() => onStart(selectedIds)}
              data-testid="startup-start-btn"
            >
              <Play className="size-3.5" /> {starting ? 'Starting...' : 'Start Project'}
            </Button>
          )}
        </div>
      </div>

      {error && (
        <div role="alert" className="rounded-lg border border-destructive/40 bg-destructive/10 px-3 py-2 text-xs text-destructive">
          {error}
        </div>
      )}

      {plan && plan.prerequisites.length > 0 && (
        <Card>
          <CardHeader className="py-3"><CardTitle className="text-xs uppercase tracking-wide text-muted-foreground">Prerequisites</CardTitle></CardHeader>
          <CardContent className="space-y-1 pt-0 text-xs text-muted-foreground">
            {plan.prerequisites.map((item, idx) => <p key={idx}>• {item}</p>)}
          </CardContent>
        </Card>
      )}

      {plan && plan.services.length > 0 && (
        <div className="space-y-2">
          {plan.services.map(svc => {
            const live = session?.services.find(s => s.id === svc.id);
            const checked = selectedIds.includes(svc.id);
            const cmdText = svc.command ? [svc.command.command, ...svc.command.args].join(' ') : 'Manual setup required';
            return (
              <Card key={svc.id}>
                <CardContent className="space-y-2 p-3">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <label className="flex items-center gap-2 font-medium">
                      <input
                        type="checkbox"
                        checked={checked}
                        disabled={!svc.can_auto_start || Boolean(session?.running)}
                        onChange={() => toggleId(svc.id)}
                      />
                      <span>{svc.name}</span>
                      <Badge variant="outline">{svc.role}</Badge>
                      <Badge variant="secondary">{svc.framework}</Badge>
                    </label>
                    {live && (
                      <Badge variant={live.status === 'ready' ? 'default' : live.status === 'failed' ? 'destructive' : 'outline'}>
                        {live.status}{live.pid ? ` · PID ${live.pid}` : ''}
                      </Badge>
                    )}
                  </div>
                  <div className="text-xs text-muted-foreground space-y-1">
                    <p><code>{cmdText}</code>{svc.cwd ? ` (in ${svc.cwd})` : ''}</p>
                    {svc.url && <p>URL: <code className="text-foreground">{svc.url}</code></p>}
                    {svc.missing_deps && <p className="text-amber-600 dark:text-amber-400">{svc.missing_deps}</p>}
                    {svc.notes.map((n, i) => <p key={i}>{n}</p>)}
                    {live?.error && <p className="text-destructive">{live.error}</p>}
                  </div>
                  {live && live.recent_logs.length > 0 && (
                    <details className="text-xs">
                      <summary className="cursor-pointer text-muted-foreground inline-flex items-center gap-1">
                        <Terminal className="size-3" /> Recent logs ({live.recent_logs.length})
                      </summary>
                      <pre className="mt-1 max-h-40 overflow-auto rounded bg-muted p-2 text-[11px] leading-relaxed">
                        {live.recent_logs.join('\n')}
                      </pre>
                    </details>
                  )}
                </CardContent>
              </Card>
            );
          })}
        </div>
      )}

      {plan && plan.readme_hints.length > 0 && (
        <details className="text-xs text-muted-foreground">
          <summary className="cursor-pointer">README startup notes (read-only reference)</summary>
          <pre className="mt-1 overflow-auto rounded bg-muted p-2 text-[11px]">{plan.readme_hints.join('\n')}</pre>
        </details>
      )}
    </div>
  );
}
