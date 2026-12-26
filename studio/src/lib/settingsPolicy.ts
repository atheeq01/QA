export interface PersistedProviderPolicy {
  provider: string;
  model_override: string | null;
  reasoning: string | null;
  allow_cloud: boolean;
  context_permissions: string[];
}

export interface ProviderDraft {
  provider: string;
  model: string;
  reasoning: string;
}

export interface PrivacyDraft {
  allowCloud: boolean;
  contextPermissions: string[];
}

export function arePermissionsEqual(a: string[], b: string[]): boolean {
  if (a.length !== b.length) return false;
  const sa = [...a].sort();
  const sb = [...b].sort();
  return sa.every((v, i) => v === sb[i]);
}

export function buildProviderSavePayload(
  draft: ProviderDraft,
  persisted: PersistedProviderPolicy | null
) {
  return {
    provider: draft.provider,
    model: draft.model.trim() || null,
    reasoning: draft.reasoning || null,
    allowCloud: persisted?.allow_cloud ?? false,
    contextPermissions: persisted?.context_permissions ?? [],
  };
}

export function buildPrivacySavePayload(
  draft: PrivacyDraft,
  persisted: PersistedProviderPolicy | null,
  fallbackProvider: string
) {
  return {
    provider: persisted?.provider ?? fallbackProvider,
    model: persisted?.model_override ?? null,
    reasoning: persisted?.reasoning ?? null,
    allowCloud: draft.allowCloud,
    contextPermissions: draft.contextPermissions,
  };
}
