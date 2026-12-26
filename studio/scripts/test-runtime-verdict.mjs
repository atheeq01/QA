// node --experimental-strip-types studio/scripts/test-runtime-verdict.mjs
import assert from 'node:assert/strict';
import { runtimeVerdict } from '../src/lib/runtimeVerdict.ts';

const observation = { status: 'observed', detail: "Confirmed visible text 'Missing required waiver'.", title: 'Check dialog', cleanup: false };
const obstruction = { status: 'inconclusive', detail: 'Link obstructed', title: 'Navigate', cleanup: false };
const cleanup = { status: 'blocked', detail: 'Catalog still present', title: 'Cleanup', cleanup: true };
const render = (status, checks) => runtimeVerdict({ status, checks, summary: '' });
const message = render('inconclusive', [observation, obstruction, cleanup]);
assert.match(message, /INCONCLUSIVE[\s\S]*Missing required waiver[\s\S]*Link obstructed[\s\S]*Catalog still present/);
assert.doesNotMatch(render('passed', [observation]), /Missing required waiver/);
assert.match(render('failed', [{ ...obstruction, status: 'failed', detail: 'Wrong persisted price' }, cleanup]), /FAIL[\s\S]*Wrong persisted price[\s\S]*Catalog still present/);
assert.match(render('cancelled', []), /CANCELLED/);

const startup = { title: 'Start selected application', status: 'blocked', detail: 'The requested workflow did not run.', cleanup: false };
assert.match(render('blocked', [startup]), /^\*\*BLOCKED\*\*[\s\S]*workflow did not run/);
assert.match(render('inconclusive', [{ ...observation, kind: 'supporting' }, obstruction]), /Missing required waiver/);
assert.doesNotMatch(render('passed', [{ ...observation, kind: 'supporting' }]), /Missing required waiver/);
