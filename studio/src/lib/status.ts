export type CanonicalStatus =
  | 'passed'
  | 'failed'
  | 'warning'
  | 'blocked'
  | 'inconclusive'
  | 'running'
  | 'error'
  | 'pending'
  | 'skipped'
  | 'cancelled'
  | 'unknown';

export interface StatusMeta {
  state: CanonicalStatus;
  label: string;
  explanation: string;
  nextAction?: string;
  isUnknown: boolean;
}

const STATUS_ALIASES: Record<string, CanonicalStatus> = {
  pass: 'passed',
  passed: 'passed',
  ok: 'passed',
  success: 'passed',
  verified: 'passed',
  fail: 'failed',
  failed: 'failed',
  failure: 'failed',
  warn: 'warning',
  warning: 'warning',
  blocked: 'blocked',
  inconclusive: 'inconclusive',
  uncertain: 'inconclusive',
  running: 'running',
  in_progress: 'running',
  active: 'running',
  error: 'error',
  errored: 'error',
  pending: 'pending',
  queued: 'pending',
  skipped: 'skipped',
  cancelled: 'cancelled',
  canceled: 'cancelled',
};

const STATUS_META: Record<CanonicalStatus, Omit<StatusMeta, 'state' | 'isUnknown'>> = {
  passed: {
    label: 'Passed',
    explanation: 'Expected behavior verified.',
    nextAction: 'View evidence.',
  },
  failed: {
    label: 'Failed',
    explanation: 'Expected and actual differ.',
    nextAction: 'Review and draft a bug.',
  },
  warning: {
    label: 'Warning',
    explanation: 'Additional concern observed.',
    nextAction: 'Inspect alongside the verdict.',
  },
  blocked: {
    label: 'Blocked',
    explanation: 'A prerequisite stopped testing.',
    nextAction: 'Check the missing prerequisite.',
  },
  inconclusive: {
    label: 'Inconclusive',
    explanation: 'Evidence cannot decide the result.',
    nextAction: 'Inspect what is missing.',
  },
  running: {
    label: 'Running',
    explanation: 'Check is currently running.',
  },
  error: {
    label: 'Error',
    explanation: 'A tool or system failed.',
    nextAction: 'Open diagnostics.',
  },
  pending: {
    label: 'Pending',
    explanation: 'Waiting to start.',
  },
  skipped: {
    label: 'Skipped',
    explanation: 'Check was skipped.',
  },
  cancelled: {
    label: 'Cancelled',
    explanation: 'Check was cancelled.',
  },
  unknown: {
    label: 'Status unavailable',
    explanation: 'The reported state is not recognized.',
    nextAction: 'Inspect raw details.',
  },
};

export function normalizeStatus(raw?: string | null): StatusMeta {
  const key = (raw ?? '').trim().toLowerCase();
  const mapped = STATUS_ALIASES[key];
  if (!mapped) {
    return {
      state: 'unknown',
      ...STATUS_META.unknown,
      isUnknown: true,
    };
  }
  return {
    state: mapped,
    ...STATUS_META[mapped],
    isUnknown: false,
  };
}
