import { MarkdownContent } from './MarkdownContent';

const outcomes = {
  completed: 'Completed',
  matches: 'Matches found',
  empty: 'No matches',
  missing_index: 'Index unavailable',
  denied: 'Denied',
  invalid: 'Invalid request',
  execution_error: 'Execution error',
  timeout: 'Timed out',
  cancelled: 'Cancelled',
  provider_failure: 'Provider failure',
  limited: 'Context limit reached',
} as const;

type Outcome = keyof typeof outcomes;

interface TraceEntry {
  tool_name: string;
  call_id?: string;
  status?: Outcome;
  approved?: boolean;
  ok?: boolean;
}

export interface AgentResponse {
  reply: string;
  failure?: Outcome | null;
  partial_evidence?: string[];
  tool_trace?: TraceEntry[];
}

function label(status?: Outcome) {
  return status && Object.hasOwn(outcomes, status) ? outcomes[status] : 'Unrecorded';
}

export function AgentReply({ response, markdown }: { response: AgentResponse; markdown?: boolean }) {
  const { failure, reply, partial_evidence, tool_trace } = response;
  if (!failure) {
    return markdown ? <MarkdownContent text={reply} /> : <div className="chat-text">{reply}</div>;
  }
  const recovered = tool_trace?.some(step =>
    step.approved === true && (step.status === 'matches' || step.status === 'completed'));
  return <>
    <div role="alert" className="text-destructive font-medium" data-testid="agent-failure">
      {label(failure)}{reply && <span> ({reply})</span>}
    </div>
    {recovered && !!partial_evidence?.length && (
      <div className="mt-2" data-testid="agent-partial">
        <strong>Partial evidence</strong>
        {partial_evidence.map((text, i) => <p key={i} className="whitespace-pre-wrap break-words">{text}</p>)}
      </div>
    )}
  </>;
}

export function AgentTrace({ entries }: { entries?: TraceEntry[] }) {
  if (!entries?.length) return null;
  return <ul className="trace-mini mt-2 space-y-1 text-xs text-muted-foreground" data-testid="agent-trace">
    {entries.map((entry, index) => (
      <li key={index} className="break-words">
        <code>{entry.tool_name}</code> &middot; Call <code>{entry.call_id || 'unrecorded'}</code>
        {' \u00b7 '}{label(entry.status)}
        {' \u00b7 '}{entry.approved === true ? 'Approved' : entry.approved === false ? 'Not approved' : 'Approval unrecorded'}
      </li>
    ))}
  </ul>;
}
