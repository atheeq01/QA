import { clsx, type ClassValue } from 'clsx';
import { twMerge } from 'tailwind-merge';

export function cn(...inputs: ClassValue[]) {
  return twMerge(clsx(inputs));
}

export function formatShortTime(epochMs?: number | null): string {
  if (!epochMs) return '—';
  try {
    return new Date(epochMs).toISOString().replace('T', ' ').slice(0, 16);
  } catch {
    return '—';
  }
}

export function shortSha(sha?: string | null): string {
  if (!sha) return '—';
  return sha.slice(0, 10);
}

export function downloadTextFile(
  filename: string,
  content: string,
  mimeType = 'text/markdown;charset=utf-8'
) {
  const blob = new Blob([content], { type: mimeType });
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = filename;
  document.body.appendChild(a);
  a.click();
  document.body.removeChild(a);
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}
