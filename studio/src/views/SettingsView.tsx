import * as React from 'react';
import { Copy, KeyRound, Palette, Plug, Plus, ShieldCheck } from 'lucide-react';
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
  Switch,
} from '@/components/ui/primitives';
import {
  COLOR_THEMES,
  type ColorScheme,
  type ColorTheme,
  type RadiusPreset,
} from '@/lib/themes';
import { ProviderModelFields } from '@/components/ProviderModelFields';
import { ConfirmAction } from '@/components/ui/ConfirmAction';
import type { ClearCacheReport, CodeWorkspace } from '@/lib/workspace';
import { invokeIpc, type ConnectorInfo } from '@/lib/ipc';
import {
  arePermissionsEqual,
  buildPrivacySavePayload,
  buildProviderSavePayload,
} from '@/lib/settingsPolicy';
import {
  reportSearchMode,
  reportSearchStrategy,
  saveReportSearchMode,
  saveReportSearchStrategy,
  type EmbeddingConnectionStatus,
  type ReportCoverageSummary,
  type ReportSearchMode,
  type ReportSearchStrategy,
} from '@/lib/report-retrieval';

const API_KEY_NAMES: Record<string, string> = {
  opencode: 'OPENCODE_API_KEY',
  opencode_go: 'OPENCODE_API_KEY',
  openai: 'OPENAI_API_KEY',
  gemini: 'GEMINI_API_KEY',
  anthropic: 'ANTHROPIC_API_KEY',
  nvidia: 'NVIDIA_API_KEY',
};

interface ProviderStatus {
  provider: string;
  model: string;
  model_override: string | null;
  reasoning: string | null;
  allow_cloud: boolean;
  is_local: boolean;
  endpoint_host: string;
  key_configured: boolean;
  egress_allowed: boolean;
  context_permissions: string[];
}

const CONTEXT_PERMISSIONS = [
  ['conversation', 'Conversation and history'],
  ['qa_prompt', 'New QA requests'],
  ['qa_source', 'Source excerpts and graph summaries'],
  ['qa_runtime', 'Browser observations'],
  ['qa_git_diff', 'Git diff evidence'],
  ['qa_database_evidence', 'Database evidence'],
  ['qa_logs', 'Backend logs'],
  ['qa_screenshot', 'Screenshots'],
] as const;

type SettingsCategory = 'general' | 'ai-provider' | 'data-privacy' | 'integrations' | 'advanced';

const SETTINGS_CATEGORIES: { id: SettingsCategory; label: string; desc: string }[] = [
  { id: 'general', label: 'General', desc: 'Theme, surface, radius & build info' },
  { id: 'ai-provider', label: 'AI Provider', desc: 'Model selection & local API keys' },
  { id: 'data-privacy', label: 'Data & Privacy', desc: 'Cloud consent & context permissions' },
  { id: 'integrations', label: 'Integrations', desc: 'Webhooks, DPAPI & MCP config' },
  { id: 'advanced', label: 'Advanced', desc: 'Report search index & storage cache' },
];

const PERMISSION_EXAMPLES: Record<string, string> = {
  conversation: 'e.g. your recent chat turns and follow-up questions',
  qa_prompt: 'e.g. the test request you type in the composer',
  qa_source: 'e.g. selected function signatures and graph summaries',
  qa_runtime: 'e.g. DOM text and HTTP status',
  qa_git_diff: 'e.g. changed files and patch excerpts in Git Chat',
  qa_database_evidence: 'e.g. SQLite schema and check results',
  qa_logs: 'e.g. scanned server error lines (redacted)',
  qa_screenshot: 'e.g. captured PNG screenshots (with sensitive controls masked)',
};

export function SettingsView({
  workspace, cacheBusy, clearCache,
  scheme,
  theme,
  radius,
  onSchemeChange,
  onThemeChange,
  onRadiusChange,
  onChatsCleared,
}: {
  workspace?: CodeWorkspace;
  cacheBusy: boolean;
  clearCache: (id: string) => Promise<ClearCacheReport | null>;
  scheme: ColorScheme;
  theme: ColorTheme;
  radius: RadiusPreset;
  onSchemeChange: (s: ColorScheme) => void;
  onThemeChange: (t: ColorTheme) => void;
  onRadiusChange: (r: RadiusPreset) => void;
  onChatsCleared?: () => void;
}) {
  const [category, setCategory] = React.useState<SettingsCategory>('general');
  const [cacheDialog, setCacheDialog] = React.useState(false);
  const [cacheError, setCacheError] = React.useState('');
  const [allCacheDialog, setAllCacheDialog] = React.useState(false);
  const [allCacheBusy, setAllCacheBusy] = React.useState(false);
  const [allCacheError, setAllCacheError] = React.useState('');
  const [clearChatsDialog, setClearChatsDialog] = React.useState(false);
  const [clearChatsBusy, setClearChatsBusy] = React.useState(false);
  const [clearChatsError, setClearChatsError] = React.useState('');
  const [provider, setProvider] = React.useState('agy_acp');
  const [reportMode, setReportMode] = React.useState(reportSearchMode);
  const [reportStrategy, setReportStrategy] = React.useState<ReportSearchStrategy>(reportSearchStrategy);
  const [embedKeyDraft, setEmbedKeyDraft] = React.useState('');
  const [embedKeySaving, setEmbedKeySaving] = React.useState(false);
  const [embedTesting, setEmbedTesting] = React.useState(false);
  const [embedTestResult, setEmbedTestResult] = React.useState<EmbeddingConnectionStatus | null>(null);
  const [ragCoverage, setRagCoverage] = React.useState<ReportCoverageSummary | null>(null);
  const [ragBusy, setRagBusy] = React.useState(false);

  const refreshRagCoverage = React.useCallback(async () => {
    if (!workspace?.id) {
      setRagCoverage(null);
      return;
    }
    try {
      const cov = await invokeIpc<ReportCoverageSummary>('ipc_report_knowledge_coverage', { id: workspace.id });
      setRagCoverage(cov);
    } catch {
      setRagCoverage(null);
    }
  }, [workspace?.id]);

  React.useEffect(() => {
    void refreshRagCoverage();
  }, [refreshRagCoverage]);
  const [model, setModel] = React.useState('');
  const [reasoning, setReasoning] = React.useState('');
  const [allowCloud, setAllowCloud] = React.useState(false);
  const [contextPermissions, setContextPermissions] = React.useState<string[]>([]);
  const [providerStatus, setProviderStatus] = React.useState<ProviderStatus | null>(null);
  const [savingProvider, setSavingProvider] = React.useState(false);
  const [providerFeedback, setProviderFeedback] = React.useState<string | null>(null);
  const [providerError, setProviderError] = React.useState<string | null>(null);
  const [savingPrivacy, setSavingPrivacy] = React.useState(false);
  const [privacyFeedback, setPrivacyFeedback] = React.useState<string | null>(null);
  const [privacyError, setPrivacyError] = React.useState<string | null>(null);
  const [keyDraft, setKeyDraft] = React.useState<{ provider: string; value: string } | null>(null);
  const [savingKey, setSavingKey] = React.useState(false);
  const [savedKeyProvider, setSavedKeyProvider] = React.useState<string | null>(null);
  const keyName = API_KEY_NAMES[provider];
  const apiKey = keyDraft?.provider === provider ? keyDraft.value : '';
  const keyConfigured = savedKeyProvider === provider || (providerStatus?.provider === provider && providerStatus.key_configured);

  const [mcpScope, setMcpScope] = React.useState<'dev' | 'qa' | 'support'>('dev');
  const [mcpSnippet, setMcpSnippet] = React.useState('');

  // DPAPI Connector form
  const [connectors, setConnectors] = React.useState<ConnectorInfo[]>([]);
  const [buildInfo, setBuildInfo] = React.useState<{ productName: string; buildVersion: string }>({ productName: 'QA Forge Studio', buildVersion: '0.2.0' });
  const [connName, setConnName] = React.useState('Engineering MS Teams');
  const [connKind, setConnKind] = React.useState<'ms_teams_webhook' | 'generic_webhook' | 'n8n_webhook'>(
    'ms_teams_webhook'
  );
  const [connUrl, setConnUrl] = React.useState('');

  async function refreshAll() {
    try {
      const snap = await invokeIpc<{ product_name?: string; build_version?: string; provider: ProviderStatus }>('ipc_get_snapshot');
      if (snap.build_version) {
        setBuildInfo({ productName: snap.product_name ?? 'QA Forge Studio', buildVersion: snap.build_version });
      }
      setProviderStatus((prev) => {
        if (!prev) {
          setProvider(snap.provider.provider);
          setModel(snap.provider.model_override ?? '');
          setReasoning(snap.provider.reasoning ?? '');
          setAllowCloud(snap.provider.allow_cloud);
          setContextPermissions(snap.provider.context_permissions ?? []);
        }
        return snap.provider;
      });
    } catch (err) {
      setProviderError(String(err));
    }
    try {
      setConnectors(await invokeIpc<ConnectorInfo[]>('ipc_connectors_list'));
    } catch (err) {
      toast.error(String(err));
    }
  }

  React.useEffect(() => { void refreshAll(); }, []);

  React.useEffect(() => {
    let current = true;
    setMcpSnippet('');
    void invokeIpc<string>('ipc_mcp_config_snippet', { scope: mcpScope })
      .then(snippet => { if (current) setMcpSnippet(snippet); })
      .catch(err => { if (current) toast.error(String(err)); });
    return () => { current = false; };
  }, [mcpScope]);

  // Both forms write one policy. Wait for the previous persisted snapshot.
  const policyUnavailable = !providerStatus || savingProvider || savingPrivacy;

  async function handleSaveProvider(e: React.FormEvent) {
    e.preventDefault();
    if (policyUnavailable) return;
    setSavingProvider(true);
    setProviderError(null);
    setProviderFeedback(null);
    try {
      const st = await invokeIpc<ProviderStatus>(
        'ipc_set_provider_policy',
        buildProviderSavePayload({ provider, model, reasoning }, providerStatus)
      );
      setProviderStatus(st);
      setProvider(st.provider);
      setModel(st.model_override ?? '');
      setReasoning(st.reasoning ?? '');
      setProviderFeedback(`Saved ${st.provider}. Privacy permissions were left unchanged.`);
      toast.success(`Provider saved (${st.provider})`);
    } catch (err) {
      const msg = String(err);
      setProviderError(msg);
      toast.error(msg);
    } finally {
      setSavingProvider(false);
    }
  }

  async function handleSavePrivacy(e: React.FormEvent) {
    e.preventDefault();
    if (policyUnavailable) return;
    setSavingPrivacy(true);
    setPrivacyError(null);
    setPrivacyFeedback(null);
    try {
      const st = await invokeIpc<ProviderStatus>(
        'ipc_set_provider_policy',
        buildPrivacySavePayload({ allowCloud, contextPermissions }, providerStatus, provider)
      );
      setProviderStatus(st);
      setAllowCloud(st.allow_cloud);
      setContextPermissions(st.context_permissions ?? []);
      setPrivacyFeedback('Saved cloud privacy settings. Provider selection was left unchanged.');
      toast.success('Privacy settings saved');
    } catch (err) {
      const msg = String(err);
      setPrivacyError(msg);
      toast.error(msg);
    } finally {
      setSavingPrivacy(false);
    }
  }

  function discardProviderChanges() {
    if (!providerStatus) return;
    setProvider(providerStatus.provider);
    setModel(providerStatus.model_override ?? '');
    setReasoning(providerStatus.reasoning ?? '');
    setKeyDraft(null);
    setProviderError(null);
    setProviderFeedback(null);
  }

  function discardPrivacyChanges() {
    if (!providerStatus) return;
    setAllowCloud(providerStatus.allow_cloud);
    setContextPermissions(providerStatus.context_permissions ?? []);
    setPrivacyError(null);
    setPrivacyFeedback(null);
  }

  async function handleSaveApiKey() {
    if (!keyName || !apiKey.trim() || savingKey) return;
    setSavingKey(true);
    try {
      await invokeIpc<void>('ipc_save_provider_api_key', { provider, apiKey: apiKey.trim() });
      setKeyDraft(null);
      setSavedKeyProvider(provider);
      const message = providerStatus?.provider === provider
        ? 'Key stored locally. The next run will use it.'
        : `Key stored. Select Save provider to switch from ${providerStatus?.provider ?? 'the current provider'} to ${provider}.`;
      setProviderFeedback(message);
      toast.success(message);
    } catch (err) {
      toast.error(String(err));
    } finally {
      setSavingKey(false);
    }
  }

  async function handleSaveConnector(e: React.FormEvent) {
    e.preventDefault();
    if (!connName.trim() || !connUrl.trim()) return;
    try {
      await invokeIpc('ipc_connector_upsert', {
        name: connName.trim(),
        kind: connKind,
        secretUrl: connUrl.trim(),
      });
      setConnUrl('');
      toast.success('Connector saved with DPAPI encryption');
      await refreshAll();
    } catch (err) {
      toast.error(String(err));
    }
  }

  const hasUnsavedProvider = Boolean(
    providerStatus && (
      provider !== providerStatus.provider
      || model !== (providerStatus.model_override ?? '')
      || reasoning !== (providerStatus.reasoning ?? '')
      || Boolean(keyDraft?.value)
    )
  );

  const hasUnsavedPrivacy = Boolean(
    providerStatus && (
      allowCloud !== providerStatus.allow_cloud
      || !arePermissionsEqual(contextPermissions, providerStatus.context_permissions ?? [])
    )
  );

  const hasAnyUnsaved = hasUnsavedProvider || hasUnsavedPrivacy;

  React.useEffect(() => {
    if (!hasAnyUnsaved) return;
    const onBeforeUnload = (e: BeforeUnloadEvent) => {
      e.preventDefault();
      e.returnValue = '';
    };
    window.addEventListener('beforeunload', onBeforeUnload);
    return () => window.removeEventListener('beforeunload', onBeforeUnload);
  }, [hasAnyUnsaved]);

  return (
    <Page>
      <PageHeader
        title="Settings"
        description="Configure appearance, model providers, cloud privacy controls, integrations, and local report search."
      />

      {hasAnyUnsaved && (
        <div role="status" className="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-[#854D0E]/30 bg-[#FEFCE8] px-4 py-2.5 text-xs text-[#854D0E] dark:border-[#FACC15]/35 dark:bg-[#2B2412] dark:text-[#FACC15]">
          <span>
            Unsaved changes in:{' '}
            {[hasUnsavedProvider && 'AI Provider', hasUnsavedPrivacy && 'Data & Privacy'].filter(Boolean).join(' and ')}.
            Each category saves independently.
          </span>
          <div className="flex flex-wrap gap-2">
            {hasUnsavedProvider && category !== 'ai-provider' && (
              <Button size="sm" variant="outline" onClick={() => setCategory('ai-provider')}>Review AI Provider</Button>
            )}
            {hasUnsavedPrivacy && category !== 'data-privacy' && (
              <Button size="sm" variant="outline" onClick={() => setCategory('data-privacy')}>Review Data &amp; Privacy</Button>
            )}
          </div>
        </div>
      )}

      <div className="md:hidden space-y-1.5">
        <Label htmlFor="settings-category-select">Settings category</Label>
        <SelectNative
          id="settings-category-select"
          className="w-full"
          value={category}
          onChange={(e) => setCategory(e.target.value as SettingsCategory)}
        >
          {SETTINGS_CATEGORIES.map((c) => {
            const dirty = (c.id === 'ai-provider' && hasUnsavedProvider) || (c.id === 'data-privacy' && hasUnsavedPrivacy);
            return <option key={c.id} value={c.id}>{c.label}{dirty ? ' (unsaved)' : ''}</option>;
          })}
        </SelectNative>
      </div>

      <div className="grid gap-4 md:grid-cols-[210px_minmax(0,1fr)] items-start">
        <nav aria-label="Settings categories" className="hidden md:flex flex-col gap-1 rounded-xl border border-border bg-card p-2">
          {SETTINGS_CATEGORIES.map((c) => {
            const active = category === c.id;
            const dirty = (c.id === 'ai-provider' && hasUnsavedProvider) || (c.id === 'data-privacy' && hasUnsavedPrivacy);
            return (
              <button
                key={c.id}
                type="button"
                aria-current={active ? 'page' : undefined}
                onClick={() => setCategory(c.id)}
                className={`flex flex-col items-start rounded-lg px-3 py-2 text-left transition-colors cursor-pointer ${
                  active
                    ? 'bg-accent text-foreground font-semibold'
                    : 'text-muted-foreground hover:bg-muted/60 hover:text-foreground'
                }`}
              >
                <span className="flex w-full items-center justify-between gap-2 text-xs">
                  <span>{c.label}</span>
                  {dirty && <span className="rounded bg-warning-surface px-1.5 py-0.5 text-[10px] font-medium text-warning">Unsaved</span>}
                </span>
                <span className="text-[11px] font-normal text-muted-foreground">{c.desc}</span>
              </button>
            );
          })}
        </nav>

        <div className="min-w-0 space-y-4">
        {category === 'general' && <>
        {/* Appearance & Themes */}
        <Card>
          <CardHeader>
            <CardTitle className="flex items-center gap-1.5">
              <Palette className="size-4 text-primary" />
              Appearance
            </CardTitle>
            <CardDescription>Choose color mode, surface tone, and corner radius.</CardDescription>
          </CardHeader>
          <CardContent className="space-y-4 text-xs">
            <div className="space-y-1.5">
              <Label>Theme</Label>
              <div className="flex flex-wrap gap-2">
                {(['light', 'dark', 'system'] as const).map((s) => (
                  <Button
                    key={s}
                    size="sm"
                    variant={scheme === s ? 'default' : 'outline'}
                    aria-pressed={scheme === s}
                    onClick={() => onSchemeChange(s)}
                  >
                    {s[0].toUpperCase() + s.slice(1)}
                  </Button>
                ))}
              </div>
            </div>

            <div className="space-y-1.5">
              <Label>Surface tone</Label>
              <div className="flex flex-wrap gap-2">
                {COLOR_THEMES.map((t) => (
                  <Button
                    key={t.id}
                    size="sm"
                    variant={theme === t.id ? 'default' : 'outline'}
                    aria-pressed={theme === t.id}
                    onClick={() => onThemeChange(t.id)}
                  >
                    {t.label}
                  </Button>
                ))}
              </div>
            </div>

            <div className="space-y-1.5">
              <Label>Rounded corners</Label>
              <div className="flex flex-wrap gap-2">
                {(['none', 'small', 'default', 'large'] as const).map((r) => (
                  <Button
                    key={r}
                    size="sm"
                    variant={radius === r ? 'default' : 'outline'}
                    aria-pressed={radius === r}
                    onClick={() => onRadiusChange(r)}
                  >
                    {r}
                  </Button>
                ))}
              </div>
            </div>
          </CardContent>
        </Card>

        <Card data-testid="settings-about">
          <CardHeader>
            <CardTitle className="text-base">About &amp; Build Identity</CardTitle>
            <CardDescription>Candidate version aligned across installer, executable, reports, and exports.</CardDescription>
          </CardHeader>
          <CardContent className="space-y-1 text-xs">
            <p><span className="font-medium">Product:</span> {buildInfo.productName}</p>
            <p><span className="font-medium">Version:</span> <code data-testid="about-version">{buildInfo.buildVersion}</code></p>
          </CardContent>
        </Card>
        </>}

        {category === 'ai-provider' && (
        <Card>
          <CardHeader>
            <div className="flex flex-wrap items-center justify-between gap-2">
              <CardTitle className="flex items-center gap-1.5">
                <ShieldCheck className="size-4 text-primary" />
                AI Provider
              </CardTitle>
              {hasUnsavedProvider && <Badge variant="warning">Unsaved selection</Badge>}
            </div>
            <CardDescription>
              Choose an ACP agent or a direct API provider. Report retrieval uses its own setting in Advanced.
            </CardDescription>
          </CardHeader>
          <CardContent className="space-y-3 text-xs">
            {providerStatus && (
              <div className="rounded-lg border border-border bg-muted/40 p-2.5 text-xs text-muted-foreground">
                Active: <strong className="text-foreground">{providerStatus.provider}</strong> · Model: <strong className="text-foreground">{providerStatus.model}</strong> · Host: <code>{providerStatus.endpoint_host}</code>
              </div>
            )}
            <form onSubmit={handleSaveProvider} className="space-y-3">
              <div className="grid gap-2 sm:grid-cols-2">
                <div className="space-y-1">
                  <Label htmlFor="settings-provider">Provider</Label>
                  <SelectNative
                    className="w-full"
                    id="settings-provider"
                    data-testid="settings-provider-picker"
                    value={provider}
                    disabled={savingKey}
                    onChange={(e) => { setProvider(e.target.value); setModel(''); setReasoning(''); setKeyDraft(null); setProviderFeedback(null); }}
                  >
                    <optgroup label="ACP">
                      <option value="agy_acp">Antigravity (agy acp, default)</option>
                      <option value="codex_acp">Codex (ACP)</option>
                      <option value="gemini_acp">Gemini CLI (ACP)</option>
                      <option value="acp">Compatible agents (ACP stdio)</option>
                    </optgroup>
                    <optgroup label="Direct API">
                      <option value="opencode">OpenCode</option>
                      <option value="opencode_go">OpenCode Go</option>
                      <option value="openai">GPT (OpenAI)</option>
                      <option value="gemini">Gemini (Google)</option>
                      <option value="anthropic">Claude (Anthropic)</option>
                      <option value="nvidia">NVIDIA NIM</option>
                    </optgroup>
                  </SelectNative>
                </div>
                <ProviderModelFields
                  id="settings"
                  provider={provider}
                  model={model}
                  reasoning={reasoning}
                  onModelChange={setModel}
                  onReasoningChange={setReasoning}
                />
              </div>

              {keyName && <div className="space-y-1.5">
                <div className="flex items-center justify-between gap-2">
                  <Label htmlFor="settings-api-key">API key</Label>
                  <Badge variant={keyConfigured ? 'success' : 'outline'}>
                    {keyConfigured ? 'Key configured' : 'Not configured'}
                  </Badge>
                </div>
                <div className="flex flex-wrap gap-2">
                  <Input id="settings-api-key" data-testid="settings-api-key" type="password"
                    autoComplete="off" spellCheck={false} maxLength={2048} disabled={savingKey}
                    className="min-w-32 flex-1" value={apiKey} onChange={event => setKeyDraft({ provider, value: event.target.value })}
                    onKeyDown={event => { if (event.key === 'Enter') { event.preventDefault(); void handleSaveApiKey(); } }}
                    placeholder={keyConfigured ? 'Enter a replacement key (stored masked)' : 'Paste your API key'}
                    aria-describedby="settings-api-key-help" />
                  <Button type="button" variant="outline" disabled={savingKey || !apiKey.trim()}
                    onClick={() => void handleSaveApiKey()}>{savingKey ? 'Saving…' : 'Save API key'}</Button>
                </div>
                <p id="settings-api-key-help" className="text-[11px] text-muted-foreground">
                  Stored locally in <code>.env</code> as <code>{keyName}</code>. Keys are never echoed back after saving.
                </p>
              </div>}

              {providerStatus && <p className="text-xs text-muted-foreground">
                Active provider {providerStatus.provider} ? {providerStatus.model}
                {!providerStatus.is_local && (!providerStatus.allow_cloud
                  ? ' ? Cloud access is off in Data & Privacy'
                  : !providerStatus.egress_allowed
                    ? ' ? Blocked by QA_AI_ALLOWED_PROVIDERS'
                    : ['qa_prompt', 'qa_runtime'].some(name => !providerStatus.context_permissions.includes(name))
                      ? ' ? Browser QA needs prompt and runtime permissions in Data & Privacy'
                      : '')}
              </p>}
              {providerFeedback && <p role="status" className="text-xs text-[#166534] dark:text-[#4ADE80]">{providerFeedback}</p>}
              {providerError && <p role="alert" className="text-xs text-destructive">{providerError}</p>}
              <div className="flex flex-wrap items-center gap-2">
                <Button type="submit" disabled={policyUnavailable}>{savingProvider ? 'Saving…' : 'Save provider'}</Button>
                {hasUnsavedProvider && (
                  <Button type="button" variant="outline" disabled={savingProvider} onClick={discardProviderChanges}>
                    Discard changes
                  </Button>
                )}
              </div>
            </form>
          </CardContent>
        </Card>
        )}

        {category === 'data-privacy' && (
        <Card>
          <CardHeader>
            <div className="flex flex-wrap items-center justify-between gap-2">
              <CardTitle className="flex items-center gap-1.5">
                <ShieldCheck className="size-4 text-primary" />
                Data &amp; Privacy
              </CardTitle>
              {hasUnsavedPrivacy && <Badge variant="warning">Unsaved changes</Badge>}
            </div>
            <CardDescription>
              Control whether prompts can leave this computer and which context categories are included.
            </CardDescription>
          </CardHeader>
          <CardContent className="space-y-3 text-xs">
            <form onSubmit={handleSavePrivacy} className="space-y-3">
              <div className="flex items-center justify-between gap-3 rounded-lg border border-border p-3">
                <div>
                  <Label htmlFor="settings-cloud">Allow prompts to cloud providers</Label>
                  <div className="mt-0.5 text-[11px] text-muted-foreground">
                    Studio removes detected secrets from outgoing prompts. When off, only local providers run.
                  </div>
                </div>
                <Switch id="settings-cloud" checked={allowCloud} onCheckedChange={setAllowCloud} />
              </div>
              <fieldset disabled={!allowCloud || !providerStatus} className="space-y-2 rounded-lg border border-border p-3 text-sm disabled:opacity-60">
                <legend className="px-1 text-xs font-medium">Cloud data permissions</legend>
                <p className="text-[11px] text-muted-foreground">
                  Only checked categories are shared when cloud prompts are allowed:
                </p>
                {CONTEXT_PERMISSIONS.map(([id, label]) => (
                  <label key={id} className="flex items-start gap-2 text-xs">
                    <input
                      type="checkbox"
                      className="mt-0.5"
                      checked={contextPermissions.includes(id)}
                      onChange={event => setContextPermissions(current => event.target.checked
                        ? [...current, id] : current.filter(value => value !== id))}
                    />
                    <span>
                      <strong className="font-medium text-foreground">{label}</strong>
                      <span className="block text-[11px] text-muted-foreground">{PERMISSION_EXAMPLES[id]}</span>
                    </span>
                  </label>
                ))}
              </fieldset>
              {privacyFeedback && <p role="status" className="text-xs text-[#166534] dark:text-[#4ADE80]">{privacyFeedback}</p>}
              {privacyError && <p role="alert" className="text-xs text-destructive">{privacyError}</p>}
              <div className="flex flex-wrap items-center gap-2">
                <Button type="submit" disabled={policyUnavailable}>{savingPrivacy ? 'Saving…' : 'Save privacy settings'}</Button>
                {hasUnsavedPrivacy && (
                  <Button type="button" variant="outline" disabled={savingPrivacy} onClick={discardPrivacyChanges}>
                    Discard changes
                  </Button>
                )}
              </div>
            </form>
          </CardContent>
        </Card>
        )}

        {category === 'integrations' && <>
        {/* Windows DPAPI Connectors */}
        <Card>
          <CardHeader>
            <CardTitle className="flex items-center gap-1.5">
              <KeyRound className="size-4 text-primary" />
              Notification connectors (DPAPI)
            </CardTitle>
            <CardDescription>
              Save a Teams, webhook, or n8n URL. Windows DPAPI encrypts it on this device. Outgoing notifications always require an explicit preview and confirmation.
            </CardDescription>
          </CardHeader>
          <CardContent className="space-y-3 text-xs">
            <form onSubmit={handleSaveConnector} className="space-y-2.5">
              <div className="grid gap-2 sm:grid-cols-2">
                <div className="space-y-1">
                  <Label htmlFor="connector-name">Name</Label>
                  <Input id="connector-name" value={connName} onChange={(e) => setConnName(e.target.value)} required />
                </div>
                <div className="space-y-1">
                  <Label htmlFor="connector-type">Type</Label>
                  <SelectNative
                    className="w-full"
                    id="connector-type"
                    value={connKind}
                    onChange={(e) => setConnKind(e.target.value as typeof connKind)}
                  >
                    <option value="ms_teams_webhook">Microsoft Teams Webhook</option>
                    <option value="generic_webhook">Generic JSON Webhook</option>
                    <option value="n8n_webhook">n8n Workflow Trigger</option>
                  </SelectNative>
                </div>
              </div>
              <div className="space-y-1">
                <Label htmlFor="connector-url">Webhook URL (HTTPS or 127.0.0.1)</Label>
                <Input
                  id="connector-url"
                  type="password"
                  value={connUrl}
                  onChange={(e) => setConnUrl(e.target.value)}
                  placeholder="https://outlook.office.com/webhook/..."
                  required
                />
              </div>
              <Button type="submit" size="sm">
                <Plus className="size-3.5" /> Save connector
              </Button>
            </form>

            {connectors.length > 0 && (
              <div className="space-y-1.5 pt-2">
                {connectors.map((c) => (
                  <div
                    key={c.id}
                    className="flex items-center justify-between rounded-lg border border-border px-2.5 py-1.5"
                  >
                    <div>
                      <span className="font-medium">{c.name}</span>{' '}
                      <span className="font-mono text-[11px] text-muted-foreground">({c.kind})</span>
                    </div>
                    <Badge variant={c.has_secret ? 'success' : 'warning'}>
                      {c.has_secret ? 'DPAPI Encrypted' : 'Unconfigured'}
                    </Badge>
                  </div>
                ))}
              </div>
            )}
          </CardContent>
        </Card>

        {/* Custom Rust MCP Server Config Generator */}
        <Card>
          <CardHeader>
            <div className="flex flex-wrap items-center justify-between gap-2">
              <CardTitle className="flex items-center gap-1.5">
                <Plug className="size-4 text-primary" />
                MCP server (2025-11-25)
              </CardTitle>
              <SelectNative
                aria-label="MCP scope"
                value={mcpScope}
                onChange={(e) => setMcpScope(e.target.value as 'dev' | 'qa' | 'support')}
              >
                <option value="dev">dev · All tools</option>
                <option value="qa">qa · QA tools</option>
                <option value="support">support · Read-only library</option>
              </SelectNative>
            </div>
            <CardDescription>
              Copy the configuration into your MCP client.
            </CardDescription>
          </CardHeader>
          <CardContent className="space-y-2 text-xs">
            <pre className="overflow-x-auto rounded-lg border border-border bg-background p-3 font-mono text-[11px]">
              {mcpSnippet || 'Configuration unavailable'}
            </pre>
            <Button
              size="sm"
              variant="outline"
              disabled={!mcpSnippet}
              onClick={() => {
                void navigator.clipboard.writeText(mcpSnippet)
                  .then(() => toast.success('MCP configuration copied'))
                  .catch(() => toast.error('Could not copy MCP configuration'));
              }}
            >
              <Copy className="size-3" /> Copy .mcp.json
            </Button>
          </CardContent>
        </Card>
        </>}

        {category === 'advanced' && <>
        <Card>
          <CardHeader>
            <CardTitle>Report Search &amp; Embeddings</CardTitle>
            <CardDescription>
              All chat providers share the same workspace report index and query cache. Changing the chat provider does not reindex.
            </CardDescription>
          </CardHeader>
          <CardContent className="space-y-3 text-xs">
            <div className="grid gap-2 sm:grid-cols-2">
              <div className="space-y-1">
                <Label htmlFor="report-search-mode">Embedding provider</Label>
                <SelectNative id="report-search-mode" value={reportMode} onChange={event => {
                  const mode = event.target.value as ReportSearchMode;
                  saveReportSearchMode(mode);
                  setReportMode(mode);
                  setReportStrategy(reportSearchStrategy());
                }}>
                  <option value="local">Local keyword search</option>
                  <option value="gemini">Gemini Embedding 001</option>
                </SelectNative>
              </div>
              <div className="space-y-1">
                <Label htmlFor="report-search-strategy">Search strategy</Label>
                <SelectNative id="report-search-strategy" disabled={reportMode === 'local'} value={reportMode === 'local' ? 'keyword' : reportStrategy} onChange={event => {
                  const next = event.target.value as ReportSearchStrategy;
                  saveReportSearchStrategy(next);
                  setReportStrategy(next);
                }}>
                  <option value="keyword">Keyword (BM25 + exact IDs)</option>
                  <option value="semantic">Semantic (Cosine 768d)</option>
                  <option value="hybrid">Hybrid (BM25 + Semantic RRF, recommended)</option>
                </SelectNative>
              </div>
            </div>

            <div className="space-y-1.5 rounded-lg border border-border p-2.5">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <span className="font-medium">Gemini embedding API key</span>
                <Badge variant={ragCoverage?.key_configured || embedTestResult?.key_configured ? 'default' : 'outline'}>
                  {ragCoverage?.key_configured || embedTestResult?.key_configured ? 'Key configured' : 'Not configured'}
                </Badge>
              </div>
              <div className="flex flex-wrap gap-2">
                <Input
                  id="embedding-gemini-key"
                  type="password"
                  autoComplete="off"
                  spellCheck={false}
                  maxLength={2048}
                  disabled={embedKeySaving}
                  className="min-w-32 flex-1"
                  value={embedKeyDraft}
                  onChange={e => setEmbedKeyDraft(e.target.value)}
                  placeholder="Enter a Gemini API key from Google AI Studio"
                />
                <Button
                  type="button"
                  size="sm"
                  variant="outline"
                  disabled={embedKeySaving || !embedKeyDraft.trim()}
                  onClick={async () => {
                    setEmbedKeySaving(true);
                    try {
                      await invokeIpc('ipc_save_report_embedding_key', { apiKey: embedKeyDraft.trim() });
                      setEmbedKeyDraft('');
                      setEmbedTestResult(null);
                      toast.success('Embedding API key saved locally');
                      await refreshRagCoverage();
                    } catch (err) {
                      toast.error(String(err));
                    } finally {
                      setEmbedKeySaving(false);
                    }
                  }}
                >
                  {embedKeySaving ? 'Saving…' : 'Save API key'}
                </Button>
                <Button
                  type="button"
                  size="sm"
                  variant="outline"
                  disabled={embedTesting}
                  onClick={async () => {
                    setEmbedTesting(true);
                    try {
                      const res = await invokeIpc<EmbeddingConnectionStatus>('ipc_report_embedding_test_connection');
                      setEmbedTestResult(res);
                      if (res.ok) toast.success(res.message);
                      else toast.error(res.message);
                    } catch (err) {
                      toast.error(String(err));
                    } finally {
                      setEmbedTesting(false);
                    }
                  }}
                >
                  {embedTesting ? 'Testing…' : 'Test connection'}
                </Button>
              </div>
              {embedTestResult && (
                <div className={embedTestResult.ok ? 'text-muted-foreground' : 'text-destructive'}>
                  {embedTestResult.message}
                </div>
              )}
            </div>

            {workspace?.id && ragCoverage && (
              <div className="space-y-2 rounded-lg border border-border bg-muted/30 p-2.5">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <span className="font-medium text-foreground">Workspace index: {ragCoverage.readiness}</span>
                  <span className="font-mono text-[11px] text-muted-foreground">
                    State: {ragCoverage.indexing_state} · Mode: {ragCoverage.actual_query_mode}
                  </span>
                </div>
                <div className="grid grid-cols-2 gap-x-4 gap-y-1 font-mono text-[11px] text-muted-foreground sm:grid-cols-3">
                  <div>Model: {ragCoverage.embedding_model ?? 'gemini-embedding-001'}</div>
                  <div>Dimensions: {ragCoverage.embedding_dimensions ?? 768}d</div>
                  <div>Documents: {ragCoverage.active_documents}</div>
                  <div>Indexed passages: {ragCoverage.valid_vectors}/{ragCoverage.total_chunks}</div>
                  <div>Pending: {ragCoverage.pending_chunks} · Failed: {ragCoverage.failed_chunks}</div>
                  <div>Cache hits: {ragCoverage.cache_hits} · API calls: {ragCoverage.api_requests}</div>
                </div>
                {ragCoverage.fallback_reason && (
                  <div className="text-muted-foreground">{ragCoverage.fallback_reason}</div>
                )}
                {ragCoverage.last_error && (
                  <div className="text-destructive">Last indexing error: {ragCoverage.last_error}</div>
                )}
                <div className="flex flex-wrap gap-2 pt-1">
                  <Button type="button" size="sm" variant="outline" disabled={ragBusy} onClick={async () => {
                    setRagBusy(true);
                    try {
                      await invokeIpc('ipc_index_project_reports', { id: workspace.id });
                      toast.success('Approved project drafts indexed');
                      await refreshRagCoverage();
                    } catch (err) { toast.error(String(err)); } finally { setRagBusy(false); }
                  }}>Index approved documents</Button>
                  <Button type="button" size="sm" variant="outline" disabled={ragBusy} onClick={async () => {
                    try {
                      await invokeIpc('ipc_report_indexing_pause', { id: workspace.id });
                      await refreshRagCoverage();
                    } catch (err) { toast.error(String(err)); }
                  }}>Pause indexing</Button>
                  <Button type="button" size="sm" variant="outline" disabled={ragBusy} onClick={async () => {
                    setRagBusy(true);
                    try {
                      await invokeIpc('ipc_report_indexing_resume', { id: workspace.id });
                      await refreshRagCoverage();
                    } catch (err) { toast.error(String(err)); } finally { setRagBusy(false); }
                  }}>Resume indexing</Button>
                  <Button type="button" size="sm" variant="outline" disabled={ragBusy} onClick={async () => {
                    setRagBusy(true);
                    try {
                      await invokeIpc('ipc_report_indexing_rebuild', { id: workspace.id, gemini: reportMode === 'gemini' });
                      toast.success('Index rebuilt');
                      await refreshRagCoverage();
                    } catch (err) { toast.error(String(err)); } finally { setRagBusy(false); }
                  }}>Rebuild index</Button>
                </div>
              </div>
            )}

            <p className="text-[11px] text-muted-foreground">
              Cloud disclosure: When Gemini Embedding 001 is enabled, only approved synthetic report passages and explicit search queries are sent to Google Gemini (<code>generativelanguage.googleapis.com</code>) to compute 768-dimensional vectors. Confidential BA reports, credentials, source code, Git diffs, and database records are never transmitted automatically; keyword-only search remains available offline.
            </p>
          </CardContent>
        </Card>

        <Card>
          <CardHeader><CardTitle>Storage &amp; Cache</CardTitle>
            <CardDescription>Rebuild source indexes and cached knowledge graphs for the selected project.</CardDescription></CardHeader>
          <CardContent className="space-y-2 text-xs">
            <p className="text-muted-foreground">
              {workspace ? `Selected project: ${workspace.path}` : 'Open a project folder to manage its local cache.'}
            </p>
            <div className="flex flex-wrap gap-2">
              <Button variant="outline" data-testid="clear-project-cache" disabled={!workspace || cacheBusy}
                onClick={() => { setCacheError(''); setCacheDialog(true); }}>Clear project cache</Button>
              <Button variant="outline" data-testid="clear-all-cache" disabled={allCacheBusy}
                onClick={() => { setAllCacheError(''); setAllCacheDialog(true); }}>Clear all cache &amp; free space</Button>
              <Button variant="destructive" data-testid="clear-all-chats-settings" disabled={clearChatsBusy}
                onClick={() => { setClearChatsError(''); setClearChatsDialog(true); }}>Clear all chats &amp; data</Button>
            </div>
          </CardContent>
        </Card>
        </>}
        </div>
      </div>

      <ConfirmAction open={cacheDialog} title="Clear project cache?" label="Clear cache" busy={cacheBusy} error={cacheError}
        close={() => setCacheDialog(false)}
        description={<><p>This removes rebuildable source indexes and cached knowledge graphs for the selected project. The next analysis will rebuild them.</p><p>Conversations, source files, QA reports, defects, screenshots and runtime profiles stay available.</p></>}
        confirm={() => {
          if (!workspace || cacheBusy) return;
          void clearCache(workspace.id).then(report => {
            if (report && !report.failed_paths?.length) setCacheDialog(false);
            else setCacheError('Some cache items could not be removed. See the error notification for details.');
          });
        }} />
      <ConfirmAction open={allCacheDialog} title="Clear all cache & free space?" label="Clear all cache" busy={allCacheBusy} error={allCacheError}
        close={() => setAllCacheDialog(false)}
        description={<><p>This removes all cached graphs, screenshots, browser profiles, and temporary run artifacts across QA Forge to free disk space.</p><p>Saved projects, credentials, skills, defects, and imported reports stay preserved.</p></>}
        confirm={() => {
          if (allCacheBusy) return;
          setAllCacheBusy(true);
          setAllCacheError('');
          void invokeIpc<ClearCacheReport>('ipc_clear_all_cache', {})
            .then(report => {
              const mb = (report.freed_bytes / (1024 * 1024)).toFixed(1);
              toast.success(`Cleared ${report.removed_entries} cache items (${mb} MB freed).`);
              setAllCacheDialog(false);
            })
            .catch(err => setAllCacheError(String(err)))
            .finally(() => setAllCacheBusy(false));
        }} />
      <ConfirmAction open={clearChatsDialog} title="Clear all chats & data?" label="Clear all chats" busy={clearChatsBusy} error={clearChatsError}
        close={() => setClearChatsDialog(false)}
        description={<><p>This permanently deletes all saved conversations and chat history across all projects.</p><p>Source files, defects, and imported reports stay available.</p></>}
        confirm={() => {
          if (clearChatsBusy) return;
          setClearChatsBusy(true);
          setClearChatsError('');
          void invokeIpc<number>('ipc_clear_all_workspace_chats', { workspaceId: null })
            .then(count => {
              try {
                for (const key of Object.keys(localStorage)) {
                  if (key.startsWith('qa-forge.project-chat.v1.')) localStorage.removeItem(key);
                }
              } catch {
                // ignore storage errors
              }
              toast.success(`Deleted ${count} saved conversation(s).`);
              onChatsCleared?.();
              setClearChatsDialog(false);
            })
            .catch(err => setClearChatsError(String(err)))
            .finally(() => setClearChatsBusy(false));
        }} />
    </Page>
  );
}
