import { normalizeStatus, type CanonicalStatus } from './status.ts';

export interface CaseLike {
  id: string;
  attempt?: number | string;
  title: string;
  status: string;
  expected?: string;
  observed?: string;
}

export interface CheckLike {
  title: string;
  status: string;
  detail: string;
  cleanup: boolean;
  kind?: string | null;
}

export interface StepLike {
  title: string;
  tool: string | null;
  status: string;
  summary: string;
  checks?: CheckLike[];
}

export interface WorkflowLike {
  verdict?: string;
  page?: { cases?: CaseLike[] } | null;
  steps: StepLike[];
  backend_logs?: { warnings?: number; unexpected_errors?: number } | null;
  console_issues?: {
    warnings?: number;
    errors?: number;
    items?: { level?: string; source?: string; message?: string }[];
  } | null;
}

export interface CaseCounts {
  total: number;
  passed: number;
  failed: number;
  warning: number;
  blocked: number;
  inconclusive: number;
  error: number;
  skipped: number;
  cancelled: number;
  pending: number;
  unknown: number;
}

export interface PresentedOutcome {
  hasRun: boolean;
  verdict: CanonicalStatus | null;
  mixed: boolean;
  incomplete: boolean;
  contradictoryEvidence: boolean;
  caseCounts: CaseCounts | null;
  supportingChecks: CheckLike[];
  cleanupFailures: CheckLike[];
  failureReasons: string[];
  warnings: string[];
  skippedReasons: string[];
  reason: string;
  nextAction: string;
}

const STATUS_SEVERITY: Record<CanonicalStatus, number> = {
  error: 10,
  failed: 9,
  blocked: 8,
  inconclusive: 7,
  cancelled: 6,
  unknown: 5,
  warning: 4,
  pending: 3,
  skipped: 2,
  running: 1,
  passed: 0,
};

function moreConservative(a: CanonicalStatus, b: CanonicalStatus): CanonicalStatus {
  return STATUS_SEVERITY[a] >= STATUS_SEVERITY[b] ? a : b;
}

export function summarizeCases(
  cases: CaseLike[],
  scope?: { projectId?: string | null; runId?: string | number | null }
): { counts: CaseCounts; warningCases: CaseLike[]; skippedReasons: string[] } {
  const deduped = new Map<string, { item: CaseLike; state: CanonicalStatus }>();
  cases.forEach((item, index) => {
    const idPart = item.id?.trim() ? item.id.trim() : `idx-${index}`;
    const attemptPart = item.attempt != null ? String(item.attempt) : '';
    const key = `${scope?.projectId ?? ''}::${scope?.runId ?? ''}::${idPart}::${attemptPart}`;
    const state = normalizeStatus(item.status).state;
    const prev = deduped.get(key);
    if (!prev) {
      deduped.set(key, { item, state });
    } else {
      const mergedState = moreConservative(prev.state, state);
      const mergedItem = mergedState === state ? item : prev.item;
      deduped.set(key, { item: mergedItem, state: mergedState });
    }
  });

  const counts: CaseCounts = {
    total: deduped.size,
    passed: 0,
    failed: 0,
    warning: 0,
    blocked: 0,
    inconclusive: 0,
    error: 0,
    skipped: 0,
    cancelled: 0,
    pending: 0,
    unknown: 0,
  };
  const warningCases: CaseLike[] = [];
  const skippedReasons: string[] = [];

  for (const { item, state } of deduped.values()) {
    if (state === 'warning') {
      counts.warning += 1;
      warningCases.push(item);
    } else if (state in counts) {
      counts[state as keyof Omit<CaseCounts, 'total'>] += 1;
    } else {
      counts.unknown += 1;
    }
    if (state === 'skipped' && item.observed?.trim()) {
      skippedReasons.push(`${item.title}: ${item.observed.trim()}`);
    }
  }
  return { counts, warningCases, skippedReasons };
}

export function presentRunOutcome(opts: {
  workflow?: WorkflowLike | null;
  run?: { cases?: CaseLike[] } | null;
  fallbackText?: string;
  projectId?: string | null;
  runId?: string | number | null;
}): PresentedOutcome {
  const { workflow, run, projectId, runId } = opts;
  if (!workflow && !run) {
    return {
      hasRun: false,
      verdict: null,
      mixed: false,
      incomplete: false,
      contradictoryEvidence: false,
      caseCounts: null,
      supportingChecks: [],
      cleanupFailures: [],
      failureReasons: [],
      warnings: [],
      skippedReasons: [],
      reason: '',
      nextAction: '',
    };
  }

  const cases = workflow?.page?.cases ?? run?.cases ?? [];
  const summarized = cases.length > 0 ? summarizeCases(cases, { projectId, runId }) : null;
  const caseCounts = summarized ? summarized.counts : null;
  const skippedReasons = summarized ? summarized.skippedReasons : [];

  const allChecks = workflow?.steps.flatMap((s) => s.checks ?? []) ?? [];
  const supportingChecks = allChecks.filter((c) => !c.cleanup && c.kind === 'supporting');
  const cleanupFailures = allChecks.filter((c) => c.cleanup && normalizeStatus(c.status).state !== 'passed');
  const primaryChecks = allChecks.filter((c) => !c.cleanup && c.kind !== 'supporting');

  const warnings: string[] = [];
  if (summarized) {
    for (const wc of summarized.warningCases) {
      warnings.push(`${wc.title}: ${wc.observed?.trim() || 'Warning recorded'}`);
    }
  }
  for (const c of allChecks) {
    if (normalizeStatus(c.status).state === 'warning') {
      warnings.push(`${c.title}: ${c.detail}`);
    }
  }
  const consoleItems = workflow?.console_issues?.items ?? [];
  const consoleErrorMessages = Array.from(
    new Set(
      consoleItems
        .filter((item) => item.level === 'error' || item.level === 'exception')
        .map((item) => item.message?.trim().slice(0, 180) ?? '')
        .filter(Boolean)
    )
  ).slice(0, 3);
  const consoleWarningMessages = Array.from(
    new Set(
      consoleItems
        .filter((item) => item.level === 'warning')
        .map((item) => item.message?.trim().slice(0, 180) ?? '')
        .filter(Boolean)
    )
  ).slice(0, 3);

  if ((workflow?.console_issues?.warnings ?? 0) > 0) {
    if (consoleWarningMessages.length > 0) {
      for (const msg of consoleWarningMessages) {
        warnings.push(`Browser console warning: ${msg}`);
      }
    } else {
      warnings.push(`${workflow!.console_issues!.warnings} browser console warning(s) recorded.`);
    }
  }
  if ((workflow?.backend_logs?.warnings ?? 0) > 0) {
    warnings.push(`${workflow!.backend_logs!.warnings} backend log warning(s) recorded.`);
  }

  const runtimeStep = workflow?.steps.find(
    (s) => s.tool === 'project_replay_erp' || s.tool === 'project_run_universal_qa'
  );

  // Detect contradictory primary evidence (e.g., passed step with failed primary check)
  const badPrimaryCheck = primaryChecks.find((c) => {
    const st = normalizeStatus(c.status).state;
    return st === 'failed' || st === 'error' || st === 'blocked' || st === 'inconclusive' || st === 'unknown';
  });

  let verdict: CanonicalStatus = 'inconclusive';
  let mixed = false;
  let incomplete = false;
  let contradictoryEvidence = false;

  if (runtimeStep) {
    verdict = normalizeStatus(runtimeStep.status).state;
  } else if (caseCounts && caseCounts.total > 0) {
    incomplete = caseCounts.pending > 0 || caseCounts.skipped > 0;
    const distinctNonZero = [
      caseCounts.passed > 0,
      caseCounts.failed > 0,
      caseCounts.warning > 0,
      caseCounts.blocked > 0,
      caseCounts.inconclusive > 0,
      caseCounts.error > 0,
      caseCounts.skipped > 0,
      caseCounts.pending > 0,
      caseCounts.cancelled > 0,
      caseCounts.unknown > 0,
    ].filter(Boolean).length;

    if (distinctNonZero > 1) {
      mixed = true;
      if (caseCounts.error > 0) verdict = 'error';
      else if (caseCounts.failed > 0) verdict = 'failed';
      else if (caseCounts.blocked > 0) verdict = 'blocked';
      else if (caseCounts.cancelled > 0) verdict = 'cancelled';
      else verdict = 'inconclusive';
    } else if (caseCounts.failed > 0) verdict = 'failed';
    else if (caseCounts.error > 0) verdict = 'error';
    else if (caseCounts.blocked > 0) verdict = 'blocked';
    else if (caseCounts.cancelled > 0) verdict = 'cancelled';
    else if (caseCounts.pending > 0) verdict = 'pending';
    else if (caseCounts.skipped > 0) verdict = 'skipped';
    else if (caseCounts.warning > 0) verdict = 'warning';
    else if (caseCounts.inconclusive > 0) verdict = 'inconclusive';
    else if (caseCounts.unknown > 0) verdict = 'unknown';
    else if (caseCounts.passed > 0) verdict = 'passed';
  } else if (workflow?.steps.length) {
    const stepStates = workflow.steps.map((s) => normalizeStatus(s.status).state);
    if (stepStates.includes('cancelled')) verdict = 'cancelled';
    else if (stepStates.includes('error')) verdict = 'error';
    else if (stepStates.includes('failed')) verdict = 'failed';
    else if (stepStates.includes('blocked')) verdict = 'blocked';
    else if (stepStates.includes('inconclusive') || stepStates.includes('unknown')) verdict = 'inconclusive';
    else if (stepStates.includes('pending')) { verdict = 'pending'; incomplete = true; }
    else if (stepStates.includes('skipped')) { verdict = 'skipped'; incomplete = true; }
    else if (stepStates.includes('warning')) verdict = 'warning';
    else if (stepStates.every((s) => s === 'passed')) verdict = 'passed';
    else verdict = 'inconclusive';
  }

  if (caseCounts && (caseCounts.pending > 0 || caseCounts.skipped > 0)) {
    incomplete = true;
  }

  // Handle contradictory primary evidence independently of which branch produced the verdict.
  if (badPrimaryCheck) {
    const badState = normalizeStatus(badPrimaryCheck.status).state;
    if (verdict === 'passed') {
      contradictoryEvidence = true;
      verdict = badState;
    } else if (
      !['failed', 'error', 'blocked', 'cancelled'].includes(verdict) &&
      STATUS_SEVERITY[badState] > STATUS_SEVERITY[verdict]
    ) {
      verdict = badState;
    }
  }

  // Current hosts adjudicate the whole workflow. Never promote a successful
  // step over missing evidence, or hide contradictory checks on legacy runs.
  const host = workflow?.verdict;
  if (host && host !== 'Passed' && !['failed', 'error', 'cancelled'].includes(verdict)) {
    verdict = host === 'Failed' ? 'failed' : host === 'Blocked' ? 'blocked'
      : host === 'Not executed' ? 'pending' : 'inconclusive';
    incomplete ||= host === 'Partial execution';
  }
  const failingCheck = verdict === 'passed'
    ? undefined
    : badPrimaryCheck
      ?? primaryChecks.find((c) => normalizeStatus(c.status).state === verdict)
      ?? primaryChecks.find((c) => normalizeStatus(c.status).state !== 'passed');
  const failingStep = verdict === 'passed'
    ? undefined
    : workflow?.steps.find((s) => normalizeStatus(s.status).state === verdict)
      ?? workflow?.steps.find((s) => normalizeStatus(s.status).state !== 'passed');

  const passingCheck = verdict === 'passed'
    ? [...primaryChecks].reverse().find((c) => normalizeStatus(c.status).state === 'passed' && c.detail?.trim())
    : undefined;
  let reason = verdict === 'passed'
    ? (passingCheck?.detail?.trim() || 'Expected behavior verified by recorded checks.')
    : (failingCheck?.detail || failingStep?.summary || '');
  if (!reason && host && host !== 'Passed') {
    reason = host === 'Unable to verify' ? 'Independent evidence was insufficient to verify this run.' : host;
  }
  if (!reason) {
    if (contradictoryEvidence && badPrimaryCheck) {
      reason = `Inconsistent evidence: ${badPrimaryCheck.title} reported ${badPrimaryCheck.status} (${badPrimaryCheck.detail}).`;
    } else if (incomplete && caseCounts) {
      reason = 'Testing is incomplete.';
    } else if (mixed && caseCounts) {
      reason = `${caseCounts.total} cases finished with mixed outcomes.`;
    } else if (verdict === 'passed') {
      reason = 'Expected behavior verified by recorded checks.';
    } else {
      reason = normalizeStatus(verdict).explanation;
    }
  }

  const meta = normalizeStatus(verdict);
  const nextAction = cleanupFailures.length > 0
    ? `Cleanup needs attention: ${cleanupFailures[0].detail}`
    : meta.nextAction ?? 'Inspect the recorded details below.';

  const failureReasons: string[] = [];
  for (const c of primaryChecks) {
    const st = normalizeStatus(c.status).state;
    if (st === 'failed' || st === 'error' || st === 'blocked' || st === 'inconclusive') {
      let detail = c.detail?.trim() ?? '';
      if (
        c.title === 'Check browser console for errors' &&
        detail &&
        !detail.includes(' — ') &&
        consoleErrorMessages.length > 0
      ) {
        detail = `${detail} — ${consoleErrorMessages.join(' | ')}`;
      }
      const text = detail ? `${c.title}: ${detail}` : c.title;
      if (!failureReasons.includes(text)) {
        failureReasons.push(text);
        if (failureReasons.length >= 3) break;
      }
    }
  }
  const uniqueWarnings = Array.from(new Set(warnings)).slice(0, 4);

  return {
    hasRun: true,
    verdict,
    mixed,
    incomplete,
    contradictoryEvidence,
    caseCounts,
    supportingChecks,
    cleanupFailures,
    failureReasons,
    warnings: uniqueWarnings,
    skippedReasons,
    reason,
    nextAction,
  };
}

export interface ProgressSnapshot {
  revision: number;
  elapsed_ms?: number;
  cancelled?: boolean;
  workspace_id?: string | null;
  turn_sequence?: number | null;
  phases: string[];
  files_done: number | null;
  files_total: number | null;
  events?: { sequence: number; kind: string; label?: string; tool?: string; outcome?: string; duration_ms?: number }[];
  message_preview?: string | null;
}

export interface TimelineEntry {
  key: string;
  label: string;
  status: 'passed' | 'running' | 'failed' | 'cancelled';
  durationMs?: number;
}

export function buildLiveTimeline(progress: ProgressSnapshot | undefined): TimelineEntry[] {
  if (!progress) return [];
  const entries: TimelineEntry[] = [];
  const events = progress.events ?? [];
  const toolCalls = events.filter((e) => e.kind === 'tool_started');
  if (toolCalls.length > 0) {
    for (const call of toolCalls) {
      const finished = events.find((e) => e.kind === 'tool_finished' && (e as { call?: number }).call === call.sequence);
      const status = !finished
        ? 'running'
        : finished.outcome === 'completed'
          ? 'passed'
          : finished.outcome === 'cancelled'
            ? 'cancelled'
            : 'failed';
      entries.push({
        key: `tool-${call.sequence}`,
        label: call.tool ?? 'Tool step',
        status,
        durationMs: finished?.duration_ms,
      });
    }
    return entries;
  }
  progress.phases.forEach((phase, idx) => {
    const isLast = idx === progress.phases.length - 1;
    entries.push({
      key: `phase-${idx}-${phase}`,
      label: phase,
      status: isLast ? 'running' : 'passed',
    });
  });
  return entries;
}

export function resolveCancellationOutcome<T extends { text: string }>(opts: {
  stopRequested: boolean;
  stopError?: string | null;
  finalProgress?: ProgressSnapshot;
  reply: T;
}): { reply: T; cancellationState: 'none' | 'confirmed' | 'completed_before_stop' | 'unconfirmed' } {
  const { stopRequested, stopError, finalProgress, reply } = opts;
  if (!stopRequested) {
    if (finalProgress?.cancelled === true) {
      return { reply: { ...reply, text: 'Stopped.' }, cancellationState: 'confirmed' };
    }
    return { reply, cancellationState: 'none' };
  }
  if (finalProgress?.cancelled === true) {
    return { reply: { ...reply, text: 'Stopped.' }, cancellationState: 'confirmed' };
  }
  if (stopError || !finalProgress) {
    const detail = stopError ? ` (${stopError})` : '';
    return {
      reply: {
        ...reply,
        text: `Cancellation could not be confirmed. The test may still be running.${detail}`,
      },
      cancellationState: 'unconfirmed',
    };
  }
  // finalProgress exists and cancelled === false: test finished before cancellation took effect
  return {
    reply: {
      ...reply,
      text: `${reply.text}\n\nNote: Completed before stop took effect.`,
    },
    cancellationState: 'completed_before_stop',
  };
}

export function reconcileProgress(
  current: ProgressSnapshot | undefined,
  incoming: ProgressSnapshot,
  isTerminal: boolean
): ProgressSnapshot | undefined {
  if (isTerminal) return current;
  if (current && incoming.revision <= current.revision) return current;
  const seenPhases: string[] = [];
  for (const phase of incoming.phases) {
    if (seenPhases[seenPhases.length - 1] !== phase) {
      seenPhases.push(phase);
    }
  }
  return {
    ...incoming,
    phases: seenPhases,
  };
}

export function progressPercentage(progress: ProgressSnapshot | undefined): number | null {
  if (!progress || progress.files_done == null || progress.files_total == null || progress.files_total <= 0) return null;
  const done = Math.max(0, Math.min(progress.files_done, progress.files_total));
  return Math.round((done / progress.files_total) * 100);
}
