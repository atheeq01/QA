// node --experimental-strip-types studio/scripts/test-settings-policy.mjs
import assert from 'node:assert/strict';
import {
  arePermissionsEqual,
  buildPrivacySavePayload,
  buildProviderSavePayload,
} from '../src/lib/settingsPolicy.ts';

const persisted = {
  provider: 'opencode',
  model_override: 'gpt-4o',
  reasoning: 'medium',
  allow_cloud: false,
  context_permissions: ['conversation'],
};

// Saving AI Provider preserves persisted privacy permissions even if privacy draft was edited
const provPayload = buildProviderSavePayload(
  { provider: 'gemini', model: 'gemini-2.5-flash', reasoning: 'high' },
  persisted
);
assert.equal(provPayload.provider, 'gemini');
assert.equal(provPayload.model, 'gemini-2.5-flash');
assert.equal(provPayload.allowCloud, false);
assert.deepEqual(provPayload.contextPermissions, ['conversation']);

// Saving Data & Privacy preserves persisted provider & model even if provider draft was edited
const privPayload = buildPrivacySavePayload(
  { allowCloud: true, contextPermissions: ['conversation', 'qa_prompt'] },
  persisted,
  'gemini'
);
assert.equal(privPayload.provider, 'opencode');
assert.equal(privPayload.model, 'gpt-4o');
assert.equal(privPayload.reasoning, 'medium');
assert.equal(privPayload.allowCloud, true);
assert.deepEqual(privPayload.contextPermissions, ['conversation', 'qa_prompt']);

assert.equal(arePermissionsEqual(['a', 'b'], ['b', 'a']), true);
assert.equal(arePermissionsEqual(['a'], ['a', 'b']), false);

console.log('test-settings-policy: all assertions passed');
