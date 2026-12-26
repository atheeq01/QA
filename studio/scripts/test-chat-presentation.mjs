// node --experimental-strip-types studio/scripts/test-chat-presentation.mjs
import assert from 'node:assert/strict';
import { normalizeStatus } from '../src/lib/status.ts';
import { buildLiveTimeline, presentRunOutcome, progressPercentage, reconcileProgress, resolveCancellationOutcome } from '../src/lib/chatPresentation.ts';

// 1. Warning only must never become Passed
{
  const res = presentRunOutcome({
    run: { cases: [{ id: 'W1', title: 'Contrast check', status: 'warning' }] },
  });
  assert.notEqual(res.verdict, 'passed');
  assert.equal(res.caseCounts?.passed, 0);
  assert.equal(res.caseCounts?.warning, 1);
  assert.equal(res.warnings.length, 1);
}

// 2. Passed with warning: authoritative passed + separate warning indicator
{
  const res = presentRunOutcome({
    workflow: {
      steps: [
        {
          title: 'Run order check',
          tool: 'project_run_universal_qa',
          status: 'passed',
          summary: 'Order verified',
          checks: [
            { title: 'Submit order', status: 'passed', detail: '201 Created', cleanup: false },
            { title: 'Console notice', status: 'warning', detail: 'Deprecated header', cleanup: false, kind: 'supporting' },
          ],
        },
      ],
    },
  });
  assert.equal(res.verdict, 'passed');
  assert.equal(res.warnings.length, 1);
}

// 3. Passed with pending: incomplete state, not unqualified Passed
{
  const res = presentRunOutcome({
    run: {
      cases: [
        { id: 'C1', title: 'Login', status: 'passed' },
        { id: 'C2', title: 'Checkout', status: 'pending' },
      ],
    },
  });
  assert.notEqual(res.verdict, 'passed');
  assert.equal(res.incomplete, true);
  assert.equal(res.caseCounts?.total, 2);
  assert.equal(res.caseCounts?.passed, 1);
  assert.equal(res.caseCounts?.pending, 1);
}

// 4. Passed with skipped: visible skipped count + incomplete coverage
{
  const res = presentRunOutcome({
    run: {
      cases: [
        { id: 'C1', title: 'Login', status: 'passed' },
        { id: 'C2', title: 'Export PDF', status: 'skipped', observed: 'PDF printer unavailable' },
      ],
    },
  });
  assert.notEqual(res.verdict, 'passed');
  assert.equal(res.incomplete, true);
  assert.equal(res.caseCounts?.total, 2);
  assert.equal(res.caseCounts?.passed, 1);
  assert.equal(res.caseCounts?.skipped, 1);
}

// 5. Failed with blocked
{
  const res = presentRunOutcome({
    run: {
      cases: [
        { id: 'C1', title: 'Login', status: 'failed' },
        { id: 'C2', title: 'Checkout', status: 'blocked' },
      ],
    },
  });
  assert.equal(res.mixed, true);
  assert.equal(res.verdict, 'failed');
  assert.equal(res.caseCounts?.failed, 1);
  assert.equal(res.caseCounts?.blocked, 1);
}

// 6. All skipped
{
  const res = presentRunOutcome({
    run: { cases: [{ id: 'S1', title: 'Skip 1', status: 'skipped' }] },
  });
  assert.equal(res.verdict, 'skipped');
  assert.equal(res.caseCounts?.skipped, 1);
}

// 7. All pending
{
  const res = presentRunOutcome({
    run: { cases: [{ id: 'P1', title: 'Pend 1', status: 'pending' }] },
  });
  assert.equal(res.verdict, 'pending');
  assert.equal(res.caseCounts?.pending, 1);
}

// 8. All blocked
{
  const res = presentRunOutcome({
    run: { cases: [{ id: 'B1', title: 'Block 1', status: 'blocked' }] },
  });
  assert.equal(res.verdict, 'blocked');
  assert.equal(res.caseCounts?.blocked, 1);
}

// 9. All inconclusive
{
  const res = presentRunOutcome({
    run: { cases: [{ id: 'I1', title: 'Inc 1', status: 'inconclusive' }] },
  });
  assert.equal(res.verdict, 'inconclusive');
  assert.equal(res.caseCounts?.inconclusive, 1);
}

// 10. Mixed results (passed + blocked + inconclusive)
{
  const res = presentRunOutcome({
    run: {
      cases: [
        { id: 'C1', title: 'Login', status: 'passed' },
        { id: 'C2', title: 'Checkout', status: 'blocked' },
        { id: 'C3', title: 'Receipt', status: 'inconclusive' },
      ],
    },
  });
  assert.equal(res.mixed, true);
  assert.equal(res.caseCounts?.total, 3);
  assert.equal(res.caseCounts?.passed, 1);
  assert.equal(res.caseCounts?.blocked, 1);
  assert.equal(res.caseCounts?.inconclusive, 1);
}

// 11. Unknown status never turns green
{
  const meta = normalizeStatus('weird_custom_state');
  assert.equal(meta.state, 'unknown');
  assert.equal(meta.label, 'Status unavailable');
  const res = presentRunOutcome({
    run: { cases: [{ id: 'U1', title: 'Unknown', status: 'weird_custom_state' }] },
  });
  assert.notEqual(res.verdict, 'passed');
  assert.equal(res.caseCounts?.unknown, 1);
}

// 12. Duplicate case identifiers are not counted twice
{
  const res = presentRunOutcome({
    run: {
      cases: [
        { id: 'DUP-1', title: 'Login', status: 'passed' },
        { id: 'DUP-1', title: 'Login', status: 'passed' },
      ],
    },
  });
  assert.equal(res.caseCounts?.total, 1);
  assert.equal(res.caseCounts?.passed, 1);
}

// 13. Conflicting duplicate results preserve conservative failure
{
  const res = presentRunOutcome({
    run: {
      cases: [
        { id: 'CONF-1', title: 'Order', status: 'failed' },
        { id: 'CONF-1', title: 'Order', status: 'passed' },
      ],
    },
  });
  assert.equal(res.caseCounts?.total, 1);
  assert.equal(res.caseCounts?.failed, 1);
  assert.equal(res.caseCounts?.passed, 0);
  assert.equal(res.verdict, 'failed');
}

// 14. Passed step with failed primary check detects contradiction
{
  const res = presentRunOutcome({
    workflow: {
      steps: [
        {
          title: 'Verify total',
          tool: null,
          status: 'passed',
          summary: '',
          checks: [
            { title: 'Order total', status: 'failed', detail: 'Value mismatch', cleanup: false },
          ],
        },
      ],
    },
  });
  assert.notEqual(res.verdict, 'passed');
  assert.equal(res.contradictoryEvidence, true);
  assert.match(res.reason, /Value mismatch/);
}

// 15. Passed step with failed cleanup keeps cleanup visible separately
{
  const res = presentRunOutcome({
    workflow: {
      steps: [
        {
          title: 'Create & reset',
          tool: 'project_run_universal_qa',
          status: 'passed',
          summary: 'Verified',
          checks: [
            { title: 'Create order', status: 'passed', detail: '201', cleanup: false },
            { title: 'Delete order', status: 'failed', detail: 'Lock timeout', cleanup: true },
          ],
        },
      ],
    },
  });
  assert.equal(res.verdict, 'passed');
  assert.equal(res.cleanupFailures.length, 1);
  assert.match(res.nextAction, /Lock timeout/);
}

// 16. Blocked runtime with contradictory model text does not use "Passed" as reason
{
  const res = presentRunOutcome({
    workflow: {
      steps: [
        { title: 'Run check', tool: 'project_run_universal_qa', status: 'blocked', summary: '' },
      ],
    },
    fallbackText: 'Passed! Everything worked great.',
  });
  assert.equal(res.verdict, 'blocked');
  assert.doesNotMatch(res.reason, /\bpassed\b/i);
}

// 17. Empty runtime evidence
{
  const res = presentRunOutcome({
    workflow: { steps: [] },
  });
  assert.equal(res.hasRun, true);
  assert.equal(res.verdict, 'inconclusive');
}

// 18. Ordinary Git explanation has no verdict badge
{
  const res = presentRunOutcome({
    fallbackText: 'The last two commits updated the sidebar.',
  });
  assert.equal(res.hasRun, false);
  assert.equal(res.verdict, null);
}

// 19. Supporting checks excluded from case totals
{
  const res = presentRunOutcome({
    workflow: {
      page: { cases: [{ id: 'C1', title: 'Login', status: 'passed' }] },
      steps: [
        {
          title: 'Login',
          tool: null,
          status: 'passed',
          summary: 'OK',
          checks: [
            { title: 'DOM snapshot', status: 'observed', detail: 'Captured', cleanup: false, kind: 'supporting' },
            { title: 'Network trace', status: 'passed', detail: '200 OK', cleanup: false, kind: 'supporting' },
          ],
        },
      ],
    },
  });
  assert.equal(res.caseCounts?.total, 1);
  assert.equal(res.supportingChecks.length, 2);
}

// 20. Retry attempts with stable case identity remain distinct
{
  const res = presentRunOutcome({
    run: {
      cases: [
        { id: 'RET-1', attempt: 1, title: 'Submit', status: 'failed' },
        { id: 'RET-1', attempt: 2, title: 'Submit', status: 'passed' },
      ],
    },
  });
  assert.equal(res.caseCounts?.total, 2);
  assert.equal(res.caseCounts?.failed, 1);
  assert.equal(res.caseCounts?.passed, 1);
  assert.equal(res.mixed, true);
}

// Progress & cancellation regression checks (Phase 3)
assert.equal(progressPercentage({ revision: 1, phases: ['Scanning'], files_done: 3, files_total: null }), null);
assert.equal(progressPercentage({ revision: 1, phases: ['Scanning'], files_done: 3, files_total: 0 }), null);
assert.equal(progressPercentage({ revision: 1, phases: ['Scanning'], files_done: 3, files_total: 6 }), 50);

const p1 = reconcileProgress(undefined, { revision: 2, phases: ['Indexing', 'Indexing', 'Running'], files_done: 1, files_total: 4 }, false);
assert.deepEqual(p1?.phases, ['Indexing', 'Running']);
assert.equal(reconcileProgress(p1, { revision: 2, phases: ['Stale'], files_done: 2, files_total: 4 }, false), p1);
assert.equal(reconcileProgress(p1, { revision: 3, phases: ['Late'], files_done: 4, files_total: 4 }, true), p1);

// Cancellation lifecycle
const cConfirmed = resolveCancellationOutcome({
  stopRequested: true,
  finalProgress: { revision: 4, cancelled: true, phases: ['Running'], files_done: null, files_total: null },
  reply: { text: 'Partial' },
});
assert.equal(cConfirmed.cancellationState, 'confirmed');
assert.equal(cConfirmed.reply.text, 'Stopped.');

const cRejected = resolveCancellationOutcome({
  stopRequested: true,
  stopError: 'IPC timeout',
  finalProgress: undefined,
  reply: { text: 'Partial' },
});
assert.equal(cRejected.cancellationState, 'unconfirmed');
assert.match(cRejected.reply.text, /Cancellation could not be confirmed/);
assert.match(cRejected.reply.text, /IPC timeout/);

const cCompletedFirst = resolveCancellationOutcome({
  stopRequested: true,
  finalProgress: { revision: 5, cancelled: false, phases: ['Done'], files_done: null, files_total: null },
  reply: { text: 'Expected behavior verified.' },
});
assert.equal(cCompletedFirst.cancellationState, 'completed_before_stop');
assert.match(cCompletedFirst.reply.text, /Completed before stop took effect/);

// Live timeline uses actual events
const timeline = buildLiveTimeline({
  revision: 3,
  phases: ['Running'],
  files_done: null,
  files_total: null,
  events: [
    { sequence: 1, kind: 'tool_started', tool: 'open_app' },
    { sequence: 2, kind: 'tool_finished', call: 1, outcome: 'completed', duration_ms: 1200 },
    { sequence: 3, kind: 'tool_started', tool: 'submit_order' },
  ],
});
assert.equal(timeline.length, 2);
assert.equal(timeline[0].status, 'passed');
assert.equal(timeline[0].durationMs, 1200);
assert.equal(timeline[1].status, 'running');

console.log('test-chat-presentation: all 20+ assertions passed');

for (const [verdict, expected] of [['Unable to verify', 'inconclusive'], ['Not executed', 'pending'], ['Partial execution', 'inconclusive'], ['Blocked', 'blocked'], ['Failed', 'failed']]) {
  const outcome = presentRunOutcome({ workflow: { verdict, steps: [
    { title: 'Save', status: 'passed', tool: 'project_run_universal_qa', summary: 'UI only' },
  ] } });
  assert.equal(outcome.verdict, expected);
}

// 21. Passed page cases + failed primary check must not bypass contradiction detection
{
  const res = presentRunOutcome({
    workflow: {
      verdict: 'Passed',
      page: { cases: [{ id: 'P1', title: 'Order total', status: 'passed' }] },
      steps: [
        {
          title: 'Check',
          tool: 'fixture',
          status: 'passed',
          summary: '',
          checks: [{ title: 'Primary', detail: 'Wrong total', status: 'failed', cleanup: false }],
        },
      ],
    },
  });
  assert.equal(res.verdict, 'failed');
  assert.equal(res.contradictoryEvidence, true);
  assert.match(res.reason, /Wrong total/);
}

// 22. Passed page cases + inconclusive primary check preserves host adjudication
{
  const res = presentRunOutcome({
    workflow: {
      verdict: 'Blocked',
      page: { cases: [{ id: 'P1', title: 'Login', status: 'passed' }] },
      steps: [
        {
          title: 'Check',
          tool: 'fixture',
          status: 'passed',
          summary: '',
          checks: [{ title: 'Primary', detail: 'Missing fixture', status: 'inconclusive', cleanup: false }],
        },
      ],
    },
  });
  assert.equal(res.verdict, 'blocked');
  assert.equal(res.contradictoryEvidence, true);
}

// 23. Fallback model prose is never used as factual reason
for (const text of ['Passed', 'All tests succeeded', 'Everything worked perfectly']) {
  const res = presentRunOutcome({
    workflow: {
      steps: [{ title: 'Check', tool: 'project_run_universal_qa', status: 'blocked', summary: '' }],
    },
    fallbackText: text,
  });
  assert.equal(res.verdict, 'blocked');
  assert.equal(res.reason, normalizeStatus('blocked').explanation);
}

// 24. Missing files_done yields null percentage even when files_total is known
assert.equal(progressPercentage({ revision: 1, phases: ['Scanning'], files_done: null, files_total: 10 }), null);
assert.equal(progressPercentage({ revision: 1, phases: ['Scanning'], files_done: undefined, files_total: 10 }), null);

console.log('test-chat-presentation: all assertions passed');

const { splitTestLogin } = await import('../src/lib/testLogin.ts');
const privateTurn = splitTestLogin('use the username "fixture" password "only for testing"');
assert.deepEqual(privateTurn.login, ['fixture', 'only for testing']);
assert.equal(privateTurn.prompt, 'Use the provided test login and continue');
assert.deepEqual(splitTestLogin("username: alpha password: fake").login, ['alpha','fake']);
assert.equal(splitTestLogin('password="fake" login attempt').invalid, true);
assert.equal(splitTestLogin('continue the test').prompt, 'continue the test');

{
  const res = presentRunOutcome({ workflow: { verdict: 'Blocked', steps: [
    { title: 'Analyze', tool: 'project_plan_cases', status: 'completed', summary: 'Indexed 4 areas.' },
    { title: 'Verify', tool: 'project_run_universal_qa', status: 'blocked', summary: 'Cloud prompts are off.' },
  ] } });
  assert.equal(res.reason, 'Cloud prompts are off.');
}
