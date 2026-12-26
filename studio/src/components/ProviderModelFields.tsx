import { useEffect, useState } from 'react';
import { Button, Input, Label, SelectNative } from '@/components/ui/primitives';
import { invokeIpc } from '@/lib/ipc';

const ACP_PROVIDERS = ['agy_acp', 'codex_acp', 'gemini_acp', 'acp'];

type Choice = { id: string; name: string };
type AcpOptions = {
  models: Choice[];
  current_model: string | null;
  reasoning: Choice[];
  current_reasoning: string | null;
  configuration_error: string | null;
  capabilities: { protocol_version: number; can_load_session: boolean; mcp_http: boolean; mcp_sse: boolean; prompt_images: boolean; advertised_auth_methods: number };
};

type Discovery = { provider: string; model: string; options?: AcpOptions; error?: string };

export function ProviderModelFields({
  id, provider, model, reasoning, onModelChange, onReasoningChange,
}: {
  id: string;
  provider: string;
  model: string;
  reasoning: string;
  onModelChange: (model: string) => void;
  onReasoningChange: (reasoning: string) => void;
}) {
  const isAcp = ACP_PROVIDERS.includes(provider);
  const isOpenCode = provider === 'opencode' || provider === 'opencode_go';
  const [openCodeResult, setOpenCode] = useState<{ provider: string; models: Choice[]; pending: boolean; error?: string }>();
  const openCode = openCodeResult?.provider === provider ? openCodeResult : undefined;
  const [discovery, setDiscovery] = useState<Discovery | null>(null);
  const [requested, setRequested] = useState<{ provider: string } | null>(null);
  const shouldDiscover = isAcp && requested?.provider === provider;

  useEffect(() => {
    if (!shouldDiscover) return;
    let active = true;
    const timer = window.setTimeout(() => {
      void invokeIpc<AcpOptions>('ipc_get_acp_options', { provider, model: model.trim() || null })
        .then(options => {
          if (active) {
            const error = options.models.length === 0
              ? 'This ACP adapter did not advertise any models. Check that the adapter is signed in and up to date.'
              : undefined;
            setDiscovery({ provider, model, options, error });
          }
        })
        .catch(error => {
          if (active) {
            setDiscovery(previous => ({
              provider,
              model,
              options: previous?.provider === provider ? previous.options : undefined,
              error: String(error),
            }));
          }
        });
    }, 180);
    return () => {
      active = false;
      window.clearTimeout(timer);
    };
  }, [shouldDiscover, provider, model, requested]);

  const providerOptions = isAcp && discovery?.provider === provider ? discovery.options : undefined;
  const current = isAcp && discovery?.provider === provider && discovery.model === model ? discovery : null;
  const error = current?.error ?? current?.options?.configuration_error;
  const reasoningOptions = error ? [] : current?.options?.reasoning ?? [];
  const modelList = (isOpenCode ? openCode?.models : providerOptions?.models) ?? [];
  const modelId = `${id}-model`;
  const reasoningId = `${id}-reasoning`;

  function changeModel(value: string) {
    onReasoningChange('');
    onModelChange(value);
  }

  async function loadOpenCodeModels() {
    const models = openCode?.models ?? [];
    setOpenCode({ provider, models, pending: true });
    try {
      const loaded = await invokeIpc<Choice[]>('ipc_get_opencode_models', { provider });
      setOpenCode(current => current?.provider === provider ? { provider, models: loaded, pending: false } : current);
    } catch (error) {
      setOpenCode(current => current?.provider === provider ? { provider, models, pending: false, error: String(error) } : current);
    }
  }

  return (
    <div className="space-y-2">
      <div className="space-y-1">
        <Label htmlFor={modelId}>Model</Label>
        {modelList.length > 0 && !isOpenCode ? (
          <SelectNative id={modelId} data-testid="provider-model-input" className="w-full" value={model} onChange={event => changeModel(event.target.value)}>
            <option value="">Provider default</option>
            {model && !modelList.some(choice => choice.id === model) && <option value={model}>{model}</option>}
            {modelList.map(choice => <option key={choice.id} value={choice.id}>{choice.name}</option>)}
          </SelectNative>
        ) : (
          <Input id={modelId} data-testid="provider-model-input" value={model} onChange={event => changeModel(event.target.value)} placeholder={provider === 'opencode_go' ? 'e.g. beam-contributor' : isOpenCode ? 'Type a model ID' : 'Provider default'} maxLength={128} />
        )}
        {isOpenCode && modelList.length > 0 && (
          <SelectNative aria-label="Choose from available models" data-testid="opencode-model-catalog" className="w-full"
            value={modelList.some(choice => choice.id === model) ? model : ''} onChange={event => changeModel(event.target.value)}>
            <option value="" disabled>Choose from available models</option>
            {modelList.map(choice => <option key={choice.id} value={choice.id}>{choice.name}</option>)}
          </SelectNative>
        )}
      </div>
      {reasoningOptions.length > 0 && (
        <div className="space-y-1">
          <Label htmlFor={reasoningId}>Reasoning</Label>
          <SelectNative id={reasoningId} data-testid="provider-reasoning-select" className="w-full" value={reasoning} onChange={event => onReasoningChange(event.target.value)}>
            <option value="">Model default</option>
            {reasoning && !reasoningOptions.some(choice => choice.id === reasoning) && <option value={reasoning} disabled>{reasoning} (unavailable)</option>}
            {reasoningOptions.map(choice => <option key={choice.id} value={choice.id}>{choice.name}</option>)}
          </SelectNative>
        </div>
      )}
      {isAcp && (!shouldDiscover || error) && (
        <Button type="button" data-testid="load-acp-models" size="sm" variant="outline" onClick={() => { setDiscovery(null); setRequested({ provider }); }}>
          Load available models
        </Button>
      )}
      {isOpenCode && <>
        <Button type="button" data-testid="load-opencode-models" size="sm" variant="outline" disabled={openCode?.pending} onClick={() => void loadOpenCodeModels()}>
          {openCode?.pending ? 'Loading models…' : modelList.length ? 'Refresh models' : 'Load available models'}
        </Button>
        {openCode?.error && <p role="status" className="text-xs text-muted-foreground">{openCode.error}</p>}
        {provider === 'opencode_go' && <p className="text-xs text-muted-foreground">Use a key from your Go workspace. Some free models are limited to the OpenCode client.</p>}
      </>}
      {shouldDiscover && !current && <p role="status" className="text-xs text-muted-foreground">Reading ACP options…</p>}
      {error && <p role="status" className="text-xs text-muted-foreground">{error}</p>}
      {current?.options?.capabilities && <details className="border-t border-border pt-2 text-xs text-muted-foreground">
        <summary className="cursor-pointer text-foreground">Connection details</summary>
        <dl className="mt-2 grid grid-cols-[max-content_1fr] gap-x-4 gap-y-1">
          <dt>Provider</dt><dd>{provider}</dd>
          <dt>Last check</dt><dd>ACP v{current.options.capabilities.protocol_version} handshake and session creation completed</dd>
          <dt>Authentication</dt><dd>{current.options.capabilities.advertised_auth_methods} advertised methods. Check sign-in in the adapter.</dd>
          <dt>Session loading</dt><dd>{current.options.capabilities.can_load_session ? 'Advertised' : 'Unavailable'}</dd>
          <dt>MCP transports</dt><dd>stdio{current.options.capabilities.mcp_http ? ', HTTP' : ''}{current.options.capabilities.mcp_sse ? ', SSE' : ''}</dd>
          <dt>Image prompts</dt><dd>{current.options.capabilities.prompt_images ? 'Advertised' : 'Unavailable'}</dd>
        </dl>
      </details>}
      {current?.options && !error && reasoningOptions.length === 0 && (
        <p className="text-xs text-muted-foreground">This ACP model uses its configured reasoning level.</p>
      )}
    </div>
  );
}
