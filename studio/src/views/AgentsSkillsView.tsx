import * as React from 'react';
import { Users, BookOpen, Play, Plug, Plus } from 'lucide-react';
import { toast } from 'sonner';
import {
  Badge,
  Button,
  Card,
  CardContent,
  CardDescription,
  CardFooter,
  CardHeader,
  CardTitle,
  Input,
  Label,
  ModalDialog,
  Page,
  PageHeader,
  SelectNative,
  SlideDrawer,
  Textarea,
} from '@/components/ui/primitives';
import {
  invokeIpc,
  type McpToolCatalogItem,
  type SkillItem,
  type SpecialistItem,
} from '@/lib/ipc';

const specialistCopy: Record<string, { name: string; description: string }> = {
  qa: { name: 'QA testing', description: 'Run approved web and desktop checks, then verify the results.' },
  qe: { name: 'Git changes and tests', description: 'Find changed functions and suggest tests for the affected code.' },
  review: { name: 'Code review', description: 'Review changes for errors, broken contracts, and missing related edits.' },
  security: { name: 'Security review', description: 'Check fixture headers, secret redaction, and lockfiles.' },
  api: { name: 'API testing', description: 'Check HTTP and JSON-RPC contracts and compare results with stored data.' },
  a11y: { name: 'Accessibility', description: 'Check contrast, control sizes, clipping, and accessibility names.' },
  perf: { name: 'Performance', description: 'Compare response times and check for hangs or timeouts.' },
  release: { name: 'Release readiness', description: 'Review test evidence, open defects, and Git history before release.' },
  architect: { name: 'Architecture', description: 'Check module boundaries, circular dependencies, and dependency policy.' },
  triage: { name: 'Defect triage', description: 'Find duplicates, suggest severity and owners, and prepare notifications for review.' },
  knowledge: { name: 'QA reference', description: 'Answer questions about testing, accessibility, and architecture.' },
  report: { name: 'QA reports', description: 'Summarize defects, evidence, and release checks.' },
};

const accessLabels: Record<string, string> = {
  read_only: 'Read only',
  local_action: 'Local checks',
  external_notify: 'Notifications',
};

export function AgentsSkillsView({
  onLaunchMission,
}: {
  onLaunchMission: (prompt: string, notice?: string) => void;
}) {
  const [tab, setTab] = React.useState<'agents' | 'mcp' | 'skills'>('agents');
  const [agents, setAgents] = React.useState<SpecialistItem[]>([]);
  const [mcpTools, setMcpTools] = React.useState<McpToolCatalogItem[]>([]);
  const [skills, setSkills] = React.useState<SkillItem[]>([]);
  const [selectedSkill, setSelectedSkill] = React.useState<SkillItem | null>(null);
  const [query, setQuery] = React.useState('');

  // Create custom skill modal
  const [showNewSkill, setShowNewSkill] = React.useState(false);
  const [skillName, setSkillName] = React.useState('');
  const [skillCat, setSkillCat] = React.useState('qa');
  const [skillDesc, setSkillDesc] = React.useState('');
  const [skillBody, setSkillBody] = React.useState('');

  async function loadAll() {
    try {
      const [a, m, s] = await Promise.all([
        invokeIpc<SpecialistItem[]>('ipc_specialists_list'),
        invokeIpc<McpToolCatalogItem[]>('ipc_mcp_tools_catalog'),
        invokeIpc<SkillItem[]>('ipc_skills_list'),
      ]);
      setAgents(a);
      setMcpTools(m);
      setSkills(s);
    } catch {
      // ignore offline
    }
  }

  React.useEffect(() => {
    void loadAll();
  }, []);

  async function openSkill(name: string) {
    try {
      const doc = await invokeIpc<SkillItem>('ipc_skill_get', { name });
      setSelectedSkill(doc);
    } catch (err) {
      toast.error(String(err));
    }
  }

  async function handleSaveSkill(e: React.FormEvent) {
    e.preventDefault();
    try {
      await invokeIpc('ipc_skill_save', {
        name: skillName.trim(),
        category: skillCat,
        description: skillDesc.trim(),
        body: skillBody.trim(),
      });
      toast.success(`Saved skill #${skillName.trim()}`);
      setShowNewSkill(false);
      setSkillName('');
      setSkillDesc('');
      setSkillBody('');
      await loadAll();
    } catch (err) {
      toast.error(String(err));
    }
  }

  const q = query.trim().toLowerCase();

  return (
    <Page>
      <PageHeader
        title="Agents & MCP"
        description="Choose a specialist, browse MCP tools, or manage SKILL.md playbooks."
        actions={
          <Button onClick={() => setShowNewSkill(true)}>
            <Plus className="size-3.5" /> New skill
          </Button>
        }
      />

      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap gap-1.5">
          <Button
            size="sm"
            variant={tab === 'agents' ? 'default' : 'ghost'}
            aria-pressed={tab === 'agents'}
            onClick={() => setTab('agents')}
          >
            <Users className="size-3.5" /> Specialists ({agents.length})
          </Button>
          <Button
            size="sm"
            variant={tab === 'mcp' ? 'default' : 'ghost'}
            aria-pressed={tab === 'mcp'}
            onClick={() => setTab('mcp')}
          >
            <Plug className="size-3.5" /> MCP tools ({mcpTools.length})
          </Button>
          <Button
            size="sm"
            variant={tab === 'skills' ? 'default' : 'ghost'}
            aria-pressed={tab === 'skills'}
            onClick={() => setTab('skills')}
          >
            <BookOpen className="size-3.5" /> Skills ({skills.length})
          </Button>
        </div>

        <Input
          className="max-w-xs"
          aria-label="Filter specialists, tools, or skills"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder="Filter specialists, tools, or skills..."
        />
      </div>

      {tab === 'agents' && (
        <div className="grid gap-4 md:grid-cols-2 xl:grid-cols-3">
          {agents
            .filter((a) => !q || `${a.id} ${a.name} ${a.role} ${a.description}`.toLowerCase().includes(q))
            .map((a) => (
              <Card key={a.id} className="flex flex-col justify-between">
                <CardHeader>
                  <div className="flex items-center justify-between gap-2">
                    <CardTitle>{specialistCopy[a.id]?.name ?? a.name}</CardTitle>
                    <Badge variant={a.risk_tier === 'read_only' ? 'secondary' : 'outline'}>
                      <code>@{a.id}</code> · {accessLabels[a.risk_tier] ?? a.risk_tier}
                    </Badge>
                  </div>
                </CardHeader>
                <CardContent className="space-y-2 text-xs">
                  <p className="text-muted-foreground leading-relaxed">{specialistCopy[a.id]?.description ?? a.description}</p>
                  <div className="flex flex-wrap gap-1 pt-1">
                    {a.default_skills.slice(0, 4).map((sk) => (
                      <Badge key={sk} variant="outline" className="font-mono text-[10px]">
                        #{sk}
                      </Badge>
                    ))}
                  </div>
                </CardContent>
                <CardFooter>
                  <Button
                    size="sm"
                    variant="outline"
                    onClick={() =>
                      onLaunchMission(
                        `@${a.id} run automated inspection and report verified findings`,
                        `Opened @${a.id} (${a.name})`
                      )
                    }
                  >
                    <Play className="size-3" /> Open @{a.id} in chat
                  </Button>
                </CardFooter>
              </Card>
            ))}
        </div>
      )}

      {tab === 'mcp' && (
        <Card>
          <CardHeader>
            <CardTitle>MCP tools (2025-11-25)</CardTitle>
            <CardDescription>
              Tool access depends on your MCP scope.
            </CardDescription>
          </CardHeader>
          <CardContent>
            <div className="overflow-x-auto">
              <table className="w-full text-left text-xs border-collapse">
                <thead>
                  <tr className="border-b border-border text-[11px] uppercase text-muted-foreground">
                    <th className="py-2 pr-3">MCP Tool</th>
                    <th className="py-2 pr-3">Group</th>
                    <th className="py-2 pr-3">Origin</th>
                    <th className="py-2 pr-3">Scopes</th>
                    <th className="py-2 pr-3">Access</th>
                    <th className="py-2">Description</th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-border">
                  {mcpTools
                    .filter((t) => !q || `${t.name} ${t.group} ${t.description}`.toLowerCase().includes(q))
                    .map((t) => (
                      <tr key={t.name} className="hover:bg-muted/40">
                        <td className="py-2.5 pr-3 font-mono font-semibold">{t.name}</td>
                        <td className="py-2.5 pr-3">
                          <Badge variant="secondary">{t.group}</Badge>
                        </td>
                        <td className="py-2.5 pr-3">
                          {t.senior_project_exclusive ? (
                            <Badge variant="default">
                              Studio tool
                            </Badge>
                          ) : (
                            <Badge variant="outline">Rust port</Badge>
                          )}
                        </td>
                        <td className="py-2.5 pr-3 font-mono text-[11px] text-muted-foreground">
                          {t.scopes.join(', ')}
                        </td>
                        <td className="py-2.5 pr-3">
                          <Badge variant={t.requires_approval ? 'warning' : 'success'}>
                            {t.risk_tier}
                          </Badge>
                        </td>
                        <td className="py-2.5 text-muted-foreground">{t.description}</td>
                      </tr>
                    ))}
                </tbody>
              </table>
            </div>
          </CardContent>
        </Card>
      )}

      {tab === 'skills' && (
        <div className="grid gap-3 md:grid-cols-2 xl:grid-cols-3">
          {skills
            .filter((s) => !q || `${s.name} ${s.category} ${s.description}`.toLowerCase().includes(q))
            .map((s) => (
              <Card key={s.name} className="flex flex-col justify-between">
                <CardHeader>
                  <div className="flex items-center justify-between gap-2">
                    <CardTitle className="font-mono text-xs">#{s.name}</CardTitle>
                    <Badge variant="secondary">{s.category}</Badge>
                  </div>
                  <CardDescription>{s.description}</CardDescription>
                </CardHeader>
                <CardFooter className="justify-between">
                  <Button size="sm" variant="outline" onClick={() => void openSkill(s.name)}>
                    Read Playbook
                  </Button>
                  <Button
                    size="sm"
                    onClick={() =>
                      onLaunchMission(`#${s.name} execute this playbook against the current target`)
                    }
                  >
                    Attach #{s.name}
                  </Button>
                </CardFooter>
              </Card>
            ))}
        </div>
      )}

      <SlideDrawer
        open={Boolean(selectedSkill)}
        onClose={() => setSelectedSkill(null)}
        title={selectedSkill ? `#${selectedSkill.name}` : ''}
        subtitle={selectedSkill?.description}
      >
        {selectedSkill && (
          <pre className="whitespace-pre-wrap rounded-lg border border-border bg-background p-3 font-mono text-xs leading-relaxed">
            {selectedSkill.body ?? ''}
          </pre>
        )}
      </SlideDrawer>

      <ModalDialog
        open={showNewSkill}
        onClose={() => setShowNewSkill(false)}
        title="New SKILL.md skill"
        description="Skills are saved in .qa-data/skills/. Add #skill-slug to a chat request to use one."
      >
        <form onSubmit={handleSaveSkill} className="space-y-3">
          <div className="grid grid-cols-2 gap-2">
            <div className="space-y-1">
              <Label>Skill ID (a-z0-9-)</Label>
              <Input
                value={skillName}
                onChange={(e) => setSkillName(e.target.value)}
                placeholder="qa-custom-checkout"
                required
              />
            </div>
            <div className="space-y-1">
              <Label>Category</Label>
              <SelectNative
                className="w-full"
                value={skillCat}
                onChange={(e) => setSkillCat(e.target.value)}
              >
                <option value="qa">qa</option>
                <option value="qe">qe</option>
                <option value="security">security</option>
                <option value="core">core</option>
              </SelectNative>
            </div>
          </div>
          <div className="space-y-1">
            <Label>Description</Label>
            <Input value={skillDesc} onChange={(e) => setSkillDesc(e.target.value)} required />
          </div>
          <div className="space-y-1">
            <Label>Instructions (Markdown)</Label>
            <Textarea
              rows={6}
              className="font-mono"
              value={skillBody}
              onChange={(e) => setSkillBody(e.target.value)}
              required
            />
          </div>
          <div className="flex justify-end gap-2">
            <Button variant="outline" onClick={() => setShowNewSkill(false)}>
              Cancel
            </Button>
            <Button type="submit">Save skill</Button>
          </div>
        </form>
      </ModalDialog>
    </Page>
  );
}
