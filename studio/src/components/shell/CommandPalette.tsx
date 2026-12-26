import * as React from 'react';
import { Command } from 'cmdk';
import {
  Activity,
  BookOpen,
  Users,
  Bug,
  ClipboardCheck,
  FlaskConical,
  GitCompareArrows,
  LayoutDashboard,
  MessageSquare,
  Moon,
  Search,
  Settings,
  ShieldAlert,
  Sun,
  Workflow,
} from 'lucide-react';
import { COLOR_THEMES, type ColorScheme, type ColorTheme } from '@/lib/themes';
import type { NavViewId } from '@/lib/ipc';

interface CommandPaletteProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onNavigate: (view: NavViewId) => void;
  onLaunchMission: (prompt: string) => void;
  onSelectScheme: (scheme: ColorScheme) => void;
  onSelectTheme: (theme: ColorTheme) => void;
}

export function CommandPalette({
  open,
  onOpenChange,
  onNavigate,
  onLaunchMission,
  onSelectScheme,
  onSelectTheme,
}: CommandPaletteProps) {
  const [search, setSearch] = React.useState('');

  React.useEffect(() => {
    if (!open) setSearch('');
  }, [open]);

  if (!open) return null;

  const run = (fn: () => void) => {
    onOpenChange(false);
    fn();
  };

  return (
    <div
      className="fixed inset-0 z-50 flex items-start justify-center bg-black/55 pt-[12vh] p-4"
      onClick={() => onOpenChange(false)}
    >
      <div
        className="w-full max-w-xl overflow-hidden rounded-xl border border-border bg-popover text-popover-foreground"
        onClick={(e) => e.stopPropagation()}
      >
        <Command className="w-full" label="Search Studio">
          <div className="flex items-center gap-2 border-b border-border px-3 py-2.5">
            <Search className="size-4 text-muted-foreground shrink-0" />
            <Command.Input
              autoFocus
              value={search}
              onValueChange={setSearch}
              placeholder="Find a page or command..."
              className="flex-1 bg-transparent text-xs text-foreground placeholder:text-muted-foreground focus:outline-none"
            />
            <kbd className="rounded border border-border bg-muted px-1.5 py-0.5 font-mono text-[10px] text-muted-foreground">
              ESC
            </kbd>
          </div>

          <Command.List className="max-h-80 overflow-y-auto p-2 text-xs">
            <Command.Empty className="py-6 text-center text-xs text-muted-foreground">
              No matching commands or pages.
            </Command.Empty>

            <Command.Group
              heading="Navigation"
              className="[&_[cmdk-group-heading]]:px-2 [&_[cmdk-group-heading]]:py-1.5 [&_[cmdk-group-heading]]:text-[10px] [&_[cmdk-group-heading]]:font-semibold [&_[cmdk-group-heading]]:uppercase [&_[cmdk-group-heading]]:tracking-wider [&_[cmdk-group-heading]]:text-muted-foreground"
            >
              {[
                { id: 'workspace' as const, label: 'Chat', keywords: ['Workspace', 'QA Chat'], icon: MessageSquare },
                { id: 'overview' as const, label: 'Overview', keywords: [], icon: LayoutDashboard },
                { id: 'qa-lab' as const, label: 'Test Runs', keywords: ['QA Lab', 'Demo tools'], icon: FlaskConical },
                { id: 'defects' as const, label: 'Bugs', keywords: ['Defects', 'Jira'], icon: Bug },
                { id: 'gitops-diff' as const, label: 'Git Changes', keywords: ['GitOps Diff'], icon: GitCompareArrows },
                { id: 'code-quality' as const, label: 'Code Quality', keywords: [], icon: ClipboardCheck },
                { id: 'repo-library' as const, label: 'Repositories', keywords: ['Repo Library'], icon: BookOpen },
                { id: 'agents-skills' as const, label: 'Agents & Tools', keywords: ['Agents & MCP'], icon: Users },
                { id: 'harness' as const, label: 'Rules & Automation', keywords: ['Rules & Schedules', 'Business Rules', 'Scheduled Tests'], icon: Workflow },
                { id: 'settings' as const, label: 'Settings', keywords: [], icon: Settings },
              ].map((item) => {
                const Icon = item.icon;
                return (
                  <Command.Item
                    key={item.id}
                    value={item.label}
                    keywords={item.keywords}
                    onSelect={() => run(() => onNavigate(item.id))}
                    className="flex cursor-pointer items-center gap-2.5 rounded-lg px-2.5 py-2 aria-selected:bg-accent aria-selected:text-accent-foreground"
                  >
                    <Icon className="size-4 text-muted-foreground" />
                    <span>{item.label}</span>
                  </Command.Item>
                );
              })}
            </Command.Group>

            <Command.Group
              heading="Quick tasks"
              className="mt-2 [&_[cmdk-group-heading]]:px-2 [&_[cmdk-group-heading]]:py-1.5 [&_[cmdk-group-heading]]:text-[10px] [&_[cmdk-group-heading]]:font-semibold [&_[cmdk-group-heading]]:uppercase [&_[cmdk-group-heading]]:tracking-wider [&_[cmdk-group-heading]]:text-muted-foreground"
            >
              {[
                {
                  label: 'Compare functions and suggest tests',
                  prompt: '@qe @review #qe-function-diff inspect recent function-level git diff and recommend QA checks',
                  icon: GitCompareArrows,
                },
                {
                  label: 'Review repository security',
                  prompt: '@security #sec-secret-supply-chain audit repository secret hygiene and lockfiles',
                  icon: ShieldAlert,
                },
                {
                  label: 'Prepare web replay (WEB-FORM-001)',
                  prompt: 'Replay WEB-FORM-001',
                  icon: Activity,
                },
              ].map((m) => {
                const Icon = m.icon;
                return (
                  <Command.Item
                    key={m.label}
                    value={m.label}
                    onSelect={() => run(() => onLaunchMission(m.prompt))}
                    className="flex cursor-pointer items-center gap-2.5 rounded-lg px-2.5 py-2 aria-selected:bg-accent aria-selected:text-accent-foreground"
                  >
                    <Icon className="size-4 text-primary" />
                    <span>{m.label}</span>
                  </Command.Item>
                );
              })}
            </Command.Group>

            <Command.Group
              heading="Appearance"
              className="mt-2 [&_[cmdk-group-heading]]:px-2 [&_[cmdk-group-heading]]:py-1.5 [&_[cmdk-group-heading]]:text-[10px] [&_[cmdk-group-heading]]:font-semibold [&_[cmdk-group-heading]]:uppercase [&_[cmdk-group-heading]]:tracking-wider [&_[cmdk-group-heading]]:text-muted-foreground"
            >
              <Command.Item
                value="Switch to Dark Mode"
                onSelect={() => run(() => onSelectScheme('dark'))}
                className="flex cursor-pointer items-center gap-2.5 rounded-lg px-2.5 py-2 aria-selected:bg-accent"
              >
                <Moon className="size-4 text-muted-foreground" />
                <span>Dark Theme</span>
              </Command.Item>
              <Command.Item
                value="Switch to Light Mode"
                onSelect={() => run(() => onSelectScheme('light'))}
                className="flex cursor-pointer items-center gap-2.5 rounded-lg px-2.5 py-2 aria-selected:bg-accent"
              >
                <Sun className="size-4 text-muted-foreground" />
                <span>Light Theme</span>
              </Command.Item>
              {COLOR_THEMES.map((t) => (
                <Command.Item
                  key={t.id}
                  value={`Surface tone ${t.label}`}
                  onSelect={() => run(() => onSelectTheme(t.id))}
                  className="flex cursor-pointer items-center gap-2.5 rounded-lg px-2.5 py-2 aria-selected:bg-accent"
                >
                  <span>Surface tone · {t.label}</span>
                </Command.Item>
              ))}
            </Command.Group>
          </Command.List>
        </Command>
      </div>
    </div>
  );
}
