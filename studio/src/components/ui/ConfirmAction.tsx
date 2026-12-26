import type { ReactNode } from 'react';
import { AlertDialog } from 'radix-ui';
import { Trash2, X } from 'lucide-react';
import { Button } from './primitives';

export const modalSurface = 'fixed left-1/2 top-1/2 z-50 w-[calc(100%-2rem)] max-w-lg -translate-x-1/2 -translate-y-1/2 rounded-xl border border-border bg-card p-5 text-card-foreground shadow-xl sm:p-6';
export const modalBackdrop = 'fixed inset-0 z-50 bg-black/55';

export function ConfirmAction({ open, title, description, label, busy, error, close, confirm }: {
  open: boolean; title: string; description: ReactNode; label: string; busy: boolean;
  error?: string; close: () => void; confirm: () => void;
}) {
  return <AlertDialog.Root open={open} onOpenChange={value => { if (!value && !busy) close(); }}>
    <AlertDialog.Portal>
      <AlertDialog.Overlay className={modalBackdrop} />
      <AlertDialog.Content className={modalSurface} onEscapeKeyDown={event => { if (busy) event.preventDefault(); }}>
        <div className="mb-3 flex items-start justify-between">
          <span className="rounded-lg bg-fail-surface p-2.5 text-destructive"><Trash2 className="size-4" aria-hidden="true" /></span>
          <AlertDialog.Cancel asChild><Button type="button" size="icon" variant="ghost" disabled={busy} aria-label="Close dialog"><X className="size-4" /></Button></AlertDialog.Cancel>
        </div>
        <AlertDialog.Title className="text-lg font-semibold">{title}</AlertDialog.Title>
        <AlertDialog.Description asChild><div className="mt-2 space-y-2 text-sm leading-relaxed text-muted-foreground">{description}</div></AlertDialog.Description>
        {error && <p role="alert" className="mt-3 text-sm text-destructive">{error}</p>}
        <div className="mt-5 flex justify-end gap-2">
          <AlertDialog.Cancel asChild><Button type="button" variant="outline" disabled={busy}>Cancel</Button></AlertDialog.Cancel>
          <Button type="button" variant="destructive" disabled={busy} onClick={confirm}>{busy ? 'Working…' : label}</Button>
        </div>
      </AlertDialog.Content>
    </AlertDialog.Portal>
  </AlertDialog.Root>;
}
