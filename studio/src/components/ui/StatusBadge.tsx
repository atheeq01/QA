import * as React from 'react';
import {
  Ban,
  CircleCheck,
  CircleHelp,
  CircleStop,
  CircleX,
  Clock,
  LoaderCircle,
  OctagonAlert,
  SkipForward,
  TriangleAlert,
} from 'lucide-react';
import { cn } from '@/lib/utils';
import { normalizeStatus, type CanonicalStatus, type StatusMeta } from '@/lib/status';

export { normalizeStatus, type CanonicalStatus, type StatusMeta };

const STATUS_STYLES: Record<CanonicalStatus, string> = {
  passed: 'border-[#166534]/30 bg-[#EDF7F1] text-[#166534] dark:border-[#4ADE80]/35 dark:bg-[#14291D] dark:text-[#4ADE80]',
  failed: 'border-[#991B1B]/30 bg-[#FEF2F2] text-[#991B1B] dark:border-[#F87171]/35 dark:bg-[#2E1618] dark:text-[#F87171]',
  warning: 'border-[#854D0E]/30 bg-[#FEFCE8] text-[#854D0E] dark:border-[#FACC15]/35 dark:bg-[#2B2412] dark:text-[#FACC15]',
  blocked: 'border-[#9A3412]/30 bg-[#FFF7ED] text-[#9A3412] dark:border-[#FB923C]/35 dark:bg-[#2D1D12] dark:text-[#FB923C]',
  inconclusive: 'border-[#075985]/30 bg-[#F0F9FF] text-[#075985] dark:border-[#38BDF8]/35 dark:bg-[#122532] dark:text-[#38BDF8]',
  running: 'border-[#1E40AF]/30 bg-[#EFF6FF] text-[#1E40AF] dark:border-[#60A5FA]/35 dark:bg-[#162238] dark:text-[#60A5FA]',
  error: 'border-[#9F1239]/30 bg-[#FFF1F2] text-[#9F1239] dark:border-[#FB7185]/35 dark:bg-[#31151E] dark:text-[#FB7185]',
  pending: 'border-[#475569]/30 bg-[#F8FAFC] text-[#475569] dark:border-[#A1A1AA]/30 dark:bg-[#222429] dark:text-[#A1A1AA]',
  skipped: 'border-[#475569]/30 bg-[#F8FAFC] text-[#475569] dark:border-[#94A3B8]/30 dark:bg-[#1E2229] dark:text-[#94A3B8]',
  cancelled: 'border-[#475569]/30 bg-[#F8FAFC] text-[#475569] dark:border-[#9CA3AF]/30 dark:bg-[#212327] dark:text-[#9CA3AF]',
  unknown: 'border-[#475569]/30 bg-[#F8FAFC] text-[#475569] dark:border-[#A1A1AA]/30 dark:bg-[#222429] dark:text-[#A1A1AA]',
};

function StatusIcon({ state, className }: { state: CanonicalStatus; className?: string }) {
  const cls = cn('size-3.5 shrink-0', className);
  switch (state) {
    case 'passed':
      return <CircleCheck className={cls} aria-hidden="true" />;
    case 'failed':
      return <CircleX className={cls} aria-hidden="true" />;
    case 'warning':
      return <TriangleAlert className={cls} aria-hidden="true" />;
    case 'blocked':
      return <Ban className={cls} aria-hidden="true" />;
    case 'inconclusive':
      return <CircleHelp className={cls} aria-hidden="true" />;
    case 'running':
      return <LoaderCircle className={cn(cls, 'motion-safe:animate-spin')} aria-hidden="true" />;
    case 'error':
      return <OctagonAlert className={cls} aria-hidden="true" />;
    case 'pending':
      return <Clock className={cls} aria-hidden="true" />;
    case 'skipped':
      return <SkipForward className={cls} aria-hidden="true" />;
    case 'cancelled':
      return <CircleStop className={cls} aria-hidden="true" />;
    default:
      return <CircleHelp className={cls} aria-hidden="true" />;
  }
}

export interface StatusBadgeProps extends React.HTMLAttributes<HTMLSpanElement> {
  status?: string | null;
  label?: string;
}

export function StatusBadge({ status, label, className, title, ...props }: StatusBadgeProps) {
  const meta = normalizeStatus(status);
  const displayLabel = label ?? meta.label;
  const safeRaw = meta.isUnknown && status ? `Raw state: ${String(status)}` : undefined;
  return (
    <span
      data-status={meta.state}
      title={title ?? safeRaw ?? meta.explanation}
      className={cn(
        'inline-flex items-center gap-1.5 rounded-md border px-2 py-0.5 text-xs font-medium whitespace-nowrap',
        STATUS_STYLES[meta.state],
        className
      )}
      {...props}
    >
      <StatusIcon state={meta.state} />
      <span>{displayLabel}</span>
    </span>
  );
}
