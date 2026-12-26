import * as React from 'react';
import {
  BookOpen,
  Users,
  Bug,
  ChevronDown,
  ChevronRight,
  ClipboardCheck,
  FlaskConical,
  FolderOpen,
  GitCompareArrows,
  LayoutDashboard,
  Menu,
  MessageSquare,
  Moon,
  PanelLeftClose,
  PanelLeftOpen,
  Play,
  Search,
  Send,
  Settings,
  Square,
  Sun,
  Workflow,
  X,
} from 'lucide-react';
import { Toaster, toast } from 'sonner';
import InvoiceStudio from './InvoiceStudio';
import { Badge, Button, Input } from '@/components/ui/primitives';
import { AgentReply, AgentTrace, type AgentResponse } from '@/components/AgentReply';
import { CommandPalette } from '@/components/shell/CommandPalette';
import { ProjectStartupPanel, useProjectStartup } from '@/components/ProjectStartupPanel';
import {
  applyColorScheme,
  applyColorTheme,
  applyRadiusPreset,
  readColorScheme,
  readColorTheme,
  readRadiusPreset,
  type ColorScheme,
  type ColorTheme,
  type RadiusPreset,
} from '@/lib/themes';
import { invokeIpc, type NavViewId } from '@/lib/ipc';
import { useCodeWorkspace } from '@/lib/workspace';
import { OverviewView } from '@/views/OverviewView';
import { ProjectReviewView } from '@/views/ProjectReviewView';
import { ProjectChat } from '@/views/ProjectChat';
import { TestCasesEvidenceView } from '@/views/TestCasesEvidenceView';
import { GitOpsDiffView } from '@/views/GitOpsDiffView';
import { QaLabView } from '@/views/QaLabView';
import { DefectsView, type BugDraft } from '@/views/DefectsView';
import { CodeQualityView } from '@/views/CodeQualityView';
import { RepoLibraryView } from '@/views/RepoLibraryView';
import { AgentsSkillsView } from '@/views/AgentsSkillsView';
import { HarnessSchedulesView } from '@/views/HarnessSchedulesView';
import { SettingsView } from '@/views/SettingsView';

interface OrchestratorEntry {
  role: 'user' | 'assistant';
  text: string;
  agents?: string[];
  skills?: string[];
  response?: AgentResponse;
}

type NavGroup = 'Workspace' | 'Analysis' | 'Advanced' | 'Footer';

const NAV_ITEMS: {
  id: NavViewId;
  label: string;
  group: NavGroup;
  icon: React.ComponentType<{ className?: string }>;
}[] = [
  { id: 'workspace', label: 'Chat', group: 'Workspace', icon: MessageSquare },
  { id: 'overview', label: 'Overview', group: 'Workspace', icon: LayoutDashboard },
  { id: 'qa-lab', label: 'Test Runs', group: 'Workspace', icon: FlaskConical },
  { id: 'defects', label: 'Bugs', group: 'Workspace', icon: Bug },
  { id: 'gitops-diff', label: 'Git Changes', group: 'Analysis', icon: GitCompareArrows },
  { id: 'code-quality', label: 'Code Quality', group: 'Analysis', icon: ClipboardCheck },
  { id: 'repo-library', label: 'Repositories', group: 'Advanced', icon: BookOpen },
  { id: 'agents-skills', label: 'Agents & Tools', group: 'Advanced', icon: Users },
  { id: 'harness', label: 'Rules & Automation', group: 'Advanced', icon: Workflow },
  { id: 'settings', label: 'Settings', group: 'Footer', icon: Settings },
];

const ADVANCED_IDS = new Set<NavViewId>(['repo-library', 'agents-skills', 'harness']);

function readSidebarPreference(): boolean | null {
  try {
    const v = localStorage.getItem('qaforge-sidebar-collapsed');
    if (v === 'true') return true;
    if (v === 'false') return false;
  } catch {
    // ignore
  }
  return null;
}

export default function StudioShell() {
  const [view, setView] = React.useState<NavViewId>('workspace');
  const {
    workspace,
    busy: folderBusy,
    cacheBusy,
    cacheEpoch,
    openFolder,
    importRepository,
    clearCache,
  } = useCodeWorkspace();
  const [workspaceTab, setWorkspaceTab] = React.useState<'chat' | 'test-cases' | 'project' | 'target-qa' | 'multi-agent'>('chat');
  const [demoLab, setDemoLab] = React.useState(false);
  const [startupOpen, setStartupOpen] = React.useState(false);
  const [chatEpoch, setChatEpoch] = React.useState(0);
  const projectStartup = useProjectStartup(workspace?.id);
  const [mobileMenuOpen, setMobileMenuOpen] = React.useState(false);
  const [paletteOpen, setPaletteOpen] = React.useState(false);
  const [advancedOpen, setAdvancedOpen] = React.useState(false);
  const [sidebarPref, setSidebarPref] = React.useState<boolean | null>(readSidebarPreference);
  const [narrowDesktop, setNarrowDesktop] = React.useState(() =>
    typeof window !== 'undefined' ? window.innerWidth >= 1024 && window.innerWidth < 1280 : false
  );
  const menuButtonRef = React.useRef<HTMLButtonElement>(null);
  const closeDrawerRef = React.useRef<HTMLButtonElement>(null);
  const drawerRef = React.useRef<HTMLElement>(null);
  const wasMobileOpen = React.useRef(false);
  const [routeNotice, setRouteNotice] = React.useState<string | null>(null);
  const [bugDraft, setBugDraft] = React.useState<BugDraft | null>(null);
  const [targetMission, setTargetMission] = React.useState<{ prompt: string; target: string }>();
  const [projectMission, setProjectMission] = React.useState<{ prompt: string; projectId: string }>();

  const [scheme, setScheme] = React.useState<ColorScheme>(readColorScheme);
  const [theme, setTheme] = React.useState<ColorTheme>(readColorTheme);
  const [radius, setRadius] = React.useState<RadiusPreset>(readRadiusPreset);

  // Multi-Agent Orchestrator Thread
  const [orchPrompt, setOrchPrompt] = React.useState('');
  const [orchBusy, setOrchBusy] = React.useState(false);
  const [orchLog, setOrchLog] = React.useState<OrchestratorEntry[]>([]);
  const orchTranscript = React.useRef<HTMLDivElement>(null);

  React.useEffect(() => {
    const transcript = orchTranscript.current;
    transcript?.scrollTo({ top: transcript.scrollHeight });
  }, [orchLog, workspaceTab, view]);

  React.useEffect(() => {
    applyColorScheme(scheme);
    if (scheme !== 'system') return;
    const preference = window.matchMedia('(prefers-color-scheme: dark)');
    const update = () => applyColorScheme(scheme);
    preference.addEventListener('change', update);
    return () => preference.removeEventListener('change', update);
  }, [scheme]);

  React.useEffect(() => { applyColorTheme(theme); }, [theme]);
  React.useEffect(() => { applyRadiusPreset(radius); }, [radius]);

  React.useEffect(() => {
    const onResize = () => {
      setNarrowDesktop(window.innerWidth >= 1024 && window.innerWidth < 1280);
    };
    window.addEventListener('resize', onResize);
    return () => window.removeEventListener('resize', onResize);
  }, []);

  React.useEffect(() => {
    if (ADVANCED_IDS.has(view)) setAdvancedOpen(true);
  }, [view]);

  React.useEffect(() => {
    if (mobileMenuOpen) {
      requestAnimationFrame(() => closeDrawerRef.current?.focus());
    } else if (wasMobileOpen.current) {
      menuButtonRef.current?.focus();
    }
    wasMobileOpen.current = mobileMenuOpen;
  }, [mobileMenuOpen]);

  React.useEffect(() => {
    if (!mobileMenuOpen) return;
    const onTrap = (e: KeyboardEvent) => {
      if (e.key !== 'Tab' || !drawerRef.current) return;
      const focusables = [...drawerRef.current.querySelectorAll<HTMLElement>(
        'button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])'
      )].filter((el) => el.offsetParent !== null);
      if (!focusables.length) return;
      const first = focusables[0];
      const last = focusables[focusables.length - 1];
      const focused = document.activeElement;
      const outsideDrawer = !drawerRef.current.contains(focused);
      if (outsideDrawer || focused === (e.shiftKey ? first : last)) {
        e.preventDefault();
        (e.shiftKey ? last : first).focus();
      }
    };
    window.addEventListener('keydown', onTrap);
    return () => window.removeEventListener('keydown', onTrap);
  }, [mobileMenuOpen]);

  const sidebarCollapsed = sidebarPref ?? narrowDesktop;

  function toggleSidebar() {
    const next = !sidebarCollapsed;
    setSidebarPref(next);
    try {
      localStorage.setItem('qaforge-sidebar-collapsed', String(next));
    } catch {
      // ignore
    }
  }

  React.useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        setMobileMenuOpen(false);
        setPaletteOpen(false);
      }
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'k') {
        e.preventDefault();
        setPaletteOpen((prev) => !prev);
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, []);

  async function runOrchestratorPrompt(raw: string, notice?: string, useSpecialists = false) {
    const clean = raw.trim();
    if (!clean) return;
    setView('workspace');
    const lower = clean.toLowerCase();
    if (!/^[@#/]/.test(clean) && (lower.includes('web-form-001') || /\binvoice fixture\b/.test(lower) || (!workspace && /\binvoice\b/.test(lower)))) {
      setWorkspaceTab('target-qa');
      setTargetMission({
        prompt: clean,
        target: lower.includes('web-form-001') ? 'web-fixture' : 'invoice-fixture',
      });
      if (notice) setRouteNotice(notice);
      return;
    }
    if (workspace && !useSpecialists && !/@security\b/i.test(clean)) {
      setWorkspaceTab('chat');
      setProjectMission({ prompt: clean, projectId: workspace.id });
      if (notice) setRouteNotice(notice);
      return;
    }
    setWorkspaceTab('multi-agent');
    if (notice) setRouteNotice(notice);
    setOrchLog((prev) => [...prev, { role: 'user', text: clean }]);
    setOrchPrompt('');
    setOrchBusy(true);
    try {
      const res = await invokeIpc<AgentResponse & {
        agents: string[];
        skills: string[];
      }>('ipc_orchestrate_turn', { prompt: clean });
      setOrchLog((prev) => [
        ...prev,
        {
          role: 'assistant',
          text: res.reply,
          agents: res.agents,
          skills: res.skills,
          response: res,
        },
      ]);
    } catch (err) {
      toast.error(String(err));
      setOrchLog((prev) => [
        ...prev,
        { role: 'assistant', text: String(err) },
      ]);
    } finally {
      setOrchBusy(false);
    }
  }

  function navigate(next: NavViewId) {
    setView(next);
    setRouteNotice(null);
    if (next === 'workspace') setWorkspaceTab('chat');
    if (next === 'qa-lab') setDemoLab(false);
  }

  function chooseFolder() {
    void openFolder().then(folder => { if (folder) navigate('workspace'); });
  }

  const currentNav = NAV_ITEMS.find((n) => n.id === view) ?? NAV_ITEMS[0];
  const projectLab = view === 'qa-lab' && !demoLab;

  const renderNav = (collapsed: boolean, inDrawer = false) => {
    const showGroup = (group: 'Workspace' | 'Analysis') => (
      <div className="studio-nav-group" key={group}>
        {!collapsed && <div className="studio-nav-label">{group}</div>}
        {NAV_ITEMS.filter((item) => item.group === group).map(({ id, label, icon: Icon }) => (
          <button
            key={id}
            data-testid={id === 'qa-lab' && !inDrawer ? 'nav-test-runs' : undefined}
            type="button"
            className="studio-nav-item"
            title={collapsed ? label : undefined}
            aria-label={label}
            aria-current={view === id ? 'page' : undefined}
            onClick={() => {
              navigate(id);
              if (inDrawer) setMobileMenuOpen(false);
            }}
          >
            <Icon className="size-4 shrink-0" aria-hidden="true" />
            {!collapsed && <span className="truncate">{label}</span>}
          </button>
        ))}
      </div>
    );

    const advancedItems = NAV_ITEMS.filter((item) => item.group === 'Advanced');
    const settingsItem = NAV_ITEMS.find((item) => item.id === 'settings')!;
    const SettingsIcon = settingsItem.icon;

    return (
      <nav className="studio-nav" aria-label="Primary navigation">
        {showGroup('Workspace')}
        {showGroup('Analysis')}
        <div className="studio-nav-group">
          {!collapsed ? (
            <button
              type="button"
              className="studio-nav-label cursor-pointer"
              aria-expanded={advancedOpen}
              onClick={() => setAdvancedOpen((prev) => !prev)}
            >
              <span>Advanced</span>
              {advancedOpen ? <ChevronDown className="size-3.5" aria-hidden="true" /> : <ChevronRight className="size-3.5" aria-hidden="true" />}
            </button>
          ) : (
            <div className="my-1.5 border-t border-border/60" aria-hidden="true" />
          )}
          {(collapsed || advancedOpen) &&
            advancedItems.map(({ id, label, icon: Icon }) => (
              <button
                key={id}
                type="button"
                className="studio-nav-item"
                title={collapsed ? label : undefined}
                aria-label={label}
                aria-current={view === id ? 'page' : undefined}
                onClick={() => {
                  navigate(id);
                  if (inDrawer) setMobileMenuOpen(false);
                }}
              >
                <Icon className="size-4 shrink-0" aria-hidden="true" />
                {!collapsed && <span className="truncate">{label}</span>}
              </button>
            ))}
        </div>
        <div className="studio-nav-group border-t border-border/60 pt-2">
          <button
            type="button"
            className="studio-nav-item"
            title={collapsed ? settingsItem.label : undefined}
            aria-label={settingsItem.label}
            aria-current={view === 'settings' ? 'page' : undefined}
            onClick={() => {
              navigate('settings');
              if (inDrawer) setMobileMenuOpen(false);
            }}
          >
            <SettingsIcon className="size-4 shrink-0" aria-hidden="true" />
            {!collapsed && <span className="truncate">{settingsItem.label}</span>}
          </button>
        </div>
      </nav>
    );
  };

  return (
    <div className="forge-app">
      <aside className={`forge-sidebar ${sidebarCollapsed ? 'is-collapsed' : ''}`} aria-label="Sidebar">
        <div className="forge-brand">
          {!sidebarCollapsed && (
            <div className="forge-brand-mark">
              <span className="forge-brand-badge" aria-hidden="true">QA</span>
              <span className="truncate">QA Forge Studio</span>
            </div>
          )}
          <Button
            variant="ghost"
            size="icon"
            className="size-7 shrink-0"
            onClick={toggleSidebar}
            aria-label={sidebarCollapsed ? 'Expand sidebar' : 'Collapse sidebar'}
            title={sidebarCollapsed ? 'Expand sidebar' : 'Collapse sidebar'}
          >
            {sidebarCollapsed ? <PanelLeftOpen className="size-4" /> : <PanelLeftClose className="size-4" />}
          </Button>
        </div>
        {renderNav(sidebarCollapsed)}
        <div
          id="forge-sidebar-history"
          className={`min-h-0 min-w-0 flex-1 overflow-y-auto border-t border-border/60 px-2 py-2 empty:hidden ${sidebarCollapsed ? 'hidden' : ''}`}
        />
        {sidebarCollapsed && (
          <div className="border-t border-border/60 p-2 flex justify-center">
            <Button
              variant="ghost"
              size="icon"
              className="size-8"
              aria-label="Show conversations"
              title="Show conversations"
              onClick={toggleSidebar}
            >
              <MessageSquare className="size-4" />
            </Button>
          </div>
        )}
      </aside>

      {mobileMenuOpen && (
        <div className="fixed inset-0 z-50 flex bg-black/50 lg:hidden" onClick={() => setMobileMenuOpen(false)}>
          <aside ref={drawerRef} role="dialog" aria-modal="true" className="forge-mobile-nav" aria-label="Navigation drawer" onClick={e => e.stopPropagation()}>
            <div className="forge-brand">
              <div className="forge-brand-mark">
                <span className="forge-brand-badge" aria-hidden="true">QA</span>
                <span>QA Forge Studio</span>
              </div>
              <Button ref={closeDrawerRef} variant="ghost" size="icon" onClick={() => setMobileMenuOpen(false)} aria-label="Close navigation">
                <X className="size-4" />
              </Button>
            </div>
            {renderNav(false, true)}
            <div id="forge-mobile-history" className="min-h-0 min-w-0 flex-1 overflow-y-auto border-t border-border/60 px-2 py-2 empty:hidden" />
          </aside>
        </div>
      )}

      <div className="forge-main">
        <header className="forge-topbar">
          <div className="forge-breadcrumb">
            <Button
              ref={menuButtonRef}
              variant="ghost"
              size="icon"
              className="lg:hidden shrink-0"
              onClick={() => setMobileMenuOpen(true)}
              aria-label="Open navigation menu"
            >
              <Menu className="size-4" />
            </Button>
            <span>{currentNav.label}</span>
            {workspace && (view === 'workspace' || view === 'qa-lab') && <span className="forge-folder" title={workspace.path}>
              <span aria-hidden="true"> / </span>{workspace.path.split(/[\\/]/).filter(Boolean).at(-1)}
            </span>}
          </div>
          <div className="flex items-center gap-1.5 shrink-0">
            {workspace && (
              <Button
                variant={projectStartup.session?.running ? 'default' : 'outline'}
                size="sm"
                onClick={() => setStartupOpen(true)}
                data-testid="topbar-start-project"
                title="Analyze and start project services"
              >
                {projectStartup.session?.running ? <Square className="size-3.5" /> : <Play className="size-3.5" />}
                <span className="hidden min-[520px]:inline">
                  {projectStartup.session?.running ? 'Running' : 'Start Project'}
                </span>
              </Button>
            )}
            <Button variant="outline" size="sm" disabled={folderBusy}
              onClick={chooseFolder}
              title={workspace?.path ?? 'Open a source folder'} aria-label="Open Folder">
              <FolderOpen className="size-4" />
              <span className="hidden min-[460px]:inline">{folderBusy ? 'Opening...' : 'Open Folder'}</span>
            </Button>
            <Button variant="outline" size="sm" onClick={() => setPaletteOpen(true)} aria-label="Search (Ctrl+K)">
              <Search className="size-4" />
              <span className="hidden min-[460px]:inline">Search</span>
              <kbd className="hidden sm:inline text-muted-foreground">Ctrl+K</kbd>
            </Button>
            <Button variant="ghost" size="icon"
              onClick={() => setScheme(document.documentElement.dataset.theme === 'dark' ? 'light' : 'dark')}
              aria-label="Toggle light and dark theme" title="Toggle light and dark theme">
              <Sun className="hidden size-4 dark:block" />
              <Moon className="size-4 dark:hidden" />
            </Button>
          </div>
        </header>

        {routeNotice && (
          <div className="flex items-center justify-between gap-2 border-b border-border bg-card px-4 py-1.5 text-xs">
            <span>{routeNotice}</span>
            <button
              type="button"
              onClick={() => setRouteNotice(null)}
              className="text-muted-foreground hover:text-foreground cursor-pointer"
            >
              Dismiss
            </button>
          </div>
        )}

        {view === 'workspace' && (
          <div className="forge-workspace-tabs" role="group" aria-label="Workspace mode">
            <button type="button" aria-pressed={workspaceTab === 'chat'} onClick={() => navigate('workspace')}>Chat</button>
            <button type="button" data-testid="workspace-test-cases" aria-pressed={workspaceTab === 'test-cases'} onClick={() => setWorkspaceTab('test-cases')}>Tests</button>
            <button type="button" data-testid="workspace-project-files" aria-pressed={workspaceTab === 'project'} onClick={() => setWorkspaceTab('project')}>Files</button>
          </div>
        )}

        <main className="forge-view">
          <div
            className={!projectLab && (view !== 'workspace' || workspaceTab !== 'chat') ? 'hidden' : 'flex h-full min-h-0 flex-col'}
            hidden={!projectLab && (view !== 'workspace' || workspaceTab !== 'chat')}
          >
            {projectLab && (
              <div className="mx-auto mt-4 w-full max-w-4xl shrink-0 px-4 sm:px-6">
                <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-border bg-card p-4 text-xs">
                  <div className="min-w-0 space-y-1">
                    <div className="text-sm font-semibold text-foreground">Test Runs</div>
                    <p className="max-w-[72ch] text-muted-foreground">
                      Run checks against the open project below. Examples use separate sample apps.
                    </p>
                  </div>
                  <div className="flex gap-2">
                    <Button variant="ghost" size="sm" data-testid="workspace-specialists" onClick={() => { setView('workspace'); setWorkspaceTab('multi-agent'); }}>Specialists</Button>
                    <Button variant="ghost" size="sm" data-testid="workspace-examples" onClick={() => { setView('workspace'); setWorkspaceTab('target-qa'); }}>Examples</Button>
                    <Button variant="outline" size="sm" onClick={() => setDemoLab(true)}>Open demo tools</Button>
                  </div>
                </div>
              </div>
            )}
            <ProjectChat key={`${workspace?.id ?? 'none'}-${cacheEpoch}-${chatEpoch}`} workspace={workspace} opening={folderBusy} openFolder={chooseFolder}
              importRepository={importRepository}
              startupSession={projectStartup.session}
              onOpenStartupPanel={() => setStartupOpen(true)}
              onStopStartup={projectStartup.stop}
              drawerOpen={mobileMenuOpen}
              onSelectConversation={() => setMobileMenuOpen(false)}
              onCreateBug={(draft) => { setBugDraft(draft); navigate('defects'); }}
              mission={projectMission?.projectId === workspace?.id ? projectMission : undefined}
              openFiles={() => { setView('workspace'); setWorkspaceTab('project'); }} />
          </div>
          <div hidden={view !== 'workspace' || workspaceTab !== 'test-cases'}>
            <TestCasesEvidenceView key={`${workspace?.id ?? 'none'}-${cacheEpoch}`} workspace={workspace} onOpenFolder={chooseFolder} />
          </div>
          <div hidden={view !== 'workspace' || workspaceTab !== 'project'}>
            <ProjectReviewView key={`${workspace?.id ?? 'none'}-${cacheEpoch}`} workspace={workspace} folderBusy={folderBusy}
              startupPlan={projectStartup.plan}
              startupSession={projectStartup.session}
              onOpenStartupPanel={() => setStartupOpen(true)}
              onOpenFolder={chooseFolder} onImport={importRepository} onBrowseRepo={() => navigate('repo-library')} />
          </div>
          <div className="forge-chat-view" hidden={view !== 'workspace' || workspaceTab !== 'target-qa'}>
            {(workspaceTab === 'target-qa' || targetMission) &&
              <InvoiceStudio mission={targetMission} onMissionLoaded={() => setTargetMission(undefined)} />}
          </div>

          {view === 'workspace' && workspaceTab === 'multi-agent' && (
            <section className="forge-specialist" aria-label="Specialist chat">
              <div className="forge-specialist-heading">
                <h1>Specialist chat</h1>
                <p>These tools use QA Forge’s built-in targets. To review your repository, go to Project.</p>
              </div>
              <div className="forge-specialist-log" ref={orchTranscript} role="log" aria-label="Conversation messages">
                {!orchLog.length && <div className="invoice-empty">
                  <h3>What would you like to review?</h3>
                  <div className="flex flex-wrap gap-2">
                    {[
                      ['Compare functions', '@qe #qe-function-diff'],
                      ['Check response headers', '@security #sec-localhost-probes'],
                      ['Review code boundaries', '@review #qe-arch-boundaries'],
                    ].map(([label, chip]) => (
                      <Button key={chip} variant="outline" onClick={() => setOrchPrompt(p => p ? `${chip} ${p}` : `${chip} `)}>{label}</Button>
                    ))}
                  </div>
                </div>}
                {orchLog.map((entry, index) => (
                  <article key={index} className={`invoice-message ${entry.role === 'user' ? 'request' : 'reply'}`}>
                    <span>{entry.role === 'user' ? 'You' : 'QA Forge'}</span>
                    {entry.response ? <AgentReply response={entry.response} markdown /> : <p>{entry.text}</p>}
                    {!!(entry.response?.tool_trace?.length || entry.agents?.length || entry.skills?.length) && (
                      <details className="forge-trace" open={!!entry.response?.failure}>
                        <summary>Run details</summary>
                        <div className="flex flex-wrap gap-1.5">
                          {entry.agents?.map(agent => <Badge key={agent} variant="outline" className="font-mono">@{agent}</Badge>)}
                          {entry.skills?.map(skill => <Badge key={skill} variant="outline" className="font-mono">#{skill}</Badge>)}
                        </div>
                        <AgentTrace entries={entry.response?.tool_trace} />
                      </details>
                    )}
                  </article>
                ))}
              </div>
              {orchBusy && <div role="status" className="py-2 text-muted-foreground">Working on your request...</div>}
              <form className="invoice-compose-row forge-specialist-composer" onSubmit={e => {
                e.preventDefault();
                if (!orchBusy) void runOrchestratorPrompt(orchPrompt, undefined, true);
              }}>
                <Input value={orchPrompt} onChange={e => setOrchPrompt(e.target.value)}
                  data-testid="specialist-input" aria-label="Ask a specialist" placeholder="Ask a question or mention a specialist..." />
                <Button data-testid="specialist-send" type="submit" disabled={orchBusy || !orchPrompt.trim()}>
                  <Send className="size-4" aria-hidden="true" /> Send
                </Button>
              </form>
            </section>
          )}

          {view === 'overview' && (
            <OverviewView
              onNavigate={navigate}
              onLaunchMission={(prompt, notice) => void runOrchestratorPrompt(prompt, notice)}
            />
          )}
          {view === 'gitops-diff' && (
            <GitOpsDiffView
              key={workspace?.id}
              workspace={workspace}
              onLaunchMission={(prompt, notice) => void runOrchestratorPrompt(prompt, notice)}
            />
          )}
          {view === 'qa-lab' && demoLab && <QaLabView onReturn={() => setDemoLab(false)} />}
          {view === 'defects' && (
            <DefectsView
              repositoryId={workspace?.git ? workspace.id : undefined}
              initialDraft={bugDraft}
              onConsumeDraft={() => setBugDraft(null)}
              onRunTest={() => navigate('workspace')}
            />
          )}
          {view === 'code-quality' && <CodeQualityView key={workspace?.id} workspace={workspace} />}
          {view === 'repo-library' && <RepoLibraryView key={workspace?.id} workspace={workspace} />}
          {view === 'agents-skills' && (
            <AgentsSkillsView
              onLaunchMission={(prompt, notice) => void runOrchestratorPrompt(prompt, notice)}
            />
          )}
          {view === 'harness' && <HarnessSchedulesView />}
          {view === 'settings' && (
            <SettingsView
              workspace={workspace} cacheBusy={cacheBusy} clearCache={clearCache}
              scheme={scheme}
              theme={theme}
              radius={radius}
              onSchemeChange={setScheme}
              onThemeChange={setTheme}
              onRadiusChange={setRadius}
              onChatsCleared={() => setChatEpoch(v => v + 1)}
            />
          )}
        </main>
      </div>

      <CommandPalette
        open={paletteOpen}
        onOpenChange={setPaletteOpen}
        onNavigate={navigate}
        onLaunchMission={(prompt) => void runOrchestratorPrompt(prompt)}
        onSelectScheme={setScheme}
        onSelectTheme={setTheme}
      />
      {startupOpen && workspace && (
        <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4" onClick={() => setStartupOpen(false)}>
          <div
            role="dialog"
            aria-modal="true"
            aria-label="How to start this project"
            className="max-h-[85vh] w-full max-w-2xl overflow-y-auto rounded-xl border border-border bg-card p-5 shadow-xl"
            onClick={e => e.stopPropagation()}
          >
            <div className="mb-4 flex items-center justify-between gap-2">
              <h2 className="text-base font-semibold">How to start this project</h2>
              <Button variant="ghost" size="icon" onClick={() => setStartupOpen(false)} aria-label="Close startup panel">
                <X className="size-4" />
              </Button>
            </div>
            <ProjectStartupPanel
              plan={projectStartup.plan}
              session={projectStartup.session}
              analyzing={projectStartup.analyzing}
              starting={projectStartup.starting}
              error={projectStartup.error}
              onAnalyze={() => void projectStartup.analyze()}
              onStart={ids => void projectStartup.start(ids)}
              onStop={() => void projectStartup.stop()}
            />
          </div>
        </div>
      )}
      <Toaster position="bottom-right" />
    </div>
  );
}
