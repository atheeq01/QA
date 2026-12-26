type Check = { title: string; detail: string; status: string; cleanup: boolean; kind?: string | null };
type Runtime = { status: string; checks?: Check[]; summary: string };

// Explain recorded observations separately from the host's authoritative verdict.
export function runtimeVerdict(runtime: Runtime) {
  const statuses: Record<string, string> = { passed: 'PASS', failed: 'FAIL', blocked: 'BLOCKED', error: 'ERROR', inconclusive: 'INCONCLUSIVE', cancelled: 'CANCELLED' };
  const checks = runtime.checks ?? [];
  const primary = checks.filter(c => !c.cleanup && c.kind !== 'supporting');
  const cause = primary.find(c => c.status === runtime.status && c.status !== 'passed')
    ?? primary.find(c => c.title === 'Verify the requested control' && c.status === runtime.status);
  const cleanup = checks.find(c => c.cleanup && c.status !== 'passed');
  const incomplete = ['inconclusive', 'blocked', 'error'].includes(runtime.status);
  const observed = incomplete && checks.find(c => !c.cleanup && c.status === 'observed' &&
    /^(?:Confirmed|Observed) (?:visible |expected )?text /i.test(c.detail) &&
    /\b(?:required|missing|invalid|denied|rejected|unavailable|failed|cannot|forbidden)\b/i.test(c.detail));
  const message = cause?.detail || (!checks.length && runtime.summary) ||
    (runtime.status === 'passed' ? 'The requested runtime checks passed.' : 'The requested behavior could not be verified.');
  const parts = [`**${statuses[runtime.status] ?? 'INCONCLUSIVE'}**`];
  if (observed) parts.push(`The application displayed ${observed.detail.replace(/^(?:Confirmed|Observed) (?:visible |expected )?text /i, '').slice(0, 400)}`);
  parts.push(observed ? `Verification stopped. ${message}` : message);
  if (cleanup) parts.push(`Cleanup needs attention. ${cleanup.detail}`);
  return parts.join('\n\n');
}
