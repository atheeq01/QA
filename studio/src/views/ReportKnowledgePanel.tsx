import { useCallback, useEffect, useRef, useState, type FormEvent } from 'react';
import { Button, Input } from '@/components/ui/primitives';
import { ConfirmAction } from '@/components/ui/ConfirmAction';
import { invokeIpc } from '@/lib/ipc';
import { TestCatalogPanel } from './TestCatalogPanel';

export type ReportHit = {
  name: string; sha256: string; kind: string; origin: string;
  start_line: number; end_line: number; text: string;
  version?: number; is_active?: boolean;
};

type ReportKind = 'business_analysis' | 'user_stories' | 'test_report' | 'other';
const reportKinds: Record<ReportKind, string> = {
  business_analysis: 'BA report',
  user_stories: 'User stories',
  test_report: 'Test report',
  other: 'Other document',
};
const reportAccept = '.pdf,.md,.txt,.json,.jsonl,.xml,.csv,.log,.html';

type ReportDocumentCoverage = {
  name: string;
  origin: string;
  kind: ReportKind;
  version: number;
  sha256: string;
  is_active: boolean;
  publish_state: string;
  approved: boolean;
  ambiguous_version: boolean;
  chunks: number;
  valid_vectors: number;
  pending_chunks: number;
  failed_chunks: number;
  embedding_model: string | null;
  last_error: string | null;
  updated_at_ms: number;
};

type Upload = { file: File; kind: ReportKind; gemini: boolean };
type ImportReceipt = {
  name: string; chunks: number; embedding_model: string | null;
  embedding_warning?: string; import_quality?: ImportQualityReport | null;
};
type UploadResult = { name: string; message: string; quality?: ImportQualityReport; error?: boolean };
type DocumentAction =
  | { type: 'edit'; document: ReportDocumentCoverage; name: string; kind: ReportKind }
  | { type: 'replace'; document: ReportDocumentCoverage; file: File | null; gemini: boolean }
  | { type: 'delete'; document: ReportDocumentCoverage };

function ReportTypeField({ kind, change, label = 'Report type', disabled }: {
  kind: ReportKind; change: (kind: ReportKind) => void; label?: string; disabled: boolean;
}) {
  return <select aria-label={label} className="min-w-0 rounded-md border border-border bg-background px-2 py-1 text-sm"
    value={kind} disabled={disabled} onChange={event => change(event.target.value as ReportKind)}>
    {Object.entries(reportKinds).map(([value, name]) => <option key={value} value={value}>{name}</option>)}
  </select>;
}

async function reportFileBase64(file: File) {
  const isPdf = file.name.toLowerCase().endsWith('.pdf');
  if (!file.size || file.size > (isPdf ? 32 : 16) * 1024 * 1024) {
    throw new Error(isPdf ? 'Choose a non-empty PDF up to 32 MiB.' : 'Choose a non-empty UTF-8 file up to 16 MiB.');
  }
  const bytes = new Uint8Array(await file.arrayBuffer());
  const parts: string[] = [];
  for (let offset = 0; offset < bytes.length; offset += 0x8000) {
    parts.push(String.fromCharCode(...bytes.subarray(offset, offset + 0x8000)));
  }
  return btoa(parts.join(''));
}

function uploadResult(receipt: ImportReceipt): UploadResult {
  const quality = receipt.import_quality ?? undefined;
  const indexed = `${receipt.name} indexed in ${receipt.chunks} chunks${receipt.embedding_model ? ' with Gemini vectors' : ''}${quality ? ` · ${quality.import_status}` : ''}.`;
  return {
    name: receipt.name,
    quality,
    message: receipt.embedding_warning
      ? `${indexed} ${receipt.embedding_warning} Use Resume indexing in Settings to retry.`
      : indexed,
  };
}

function groupDocuments(documents: ReportDocumentCoverage[]) {
  const groups = new Map<string, ReportDocumentCoverage[]>();
  for (const document of documents) {
    const key = documentGroupKey(document);
    const versions = groups.get(key) ?? [];
    versions.push(document);
    groups.set(key, versions);
  }
  return [...groups.entries()].sort(([, [a]], [, [b]]) => a.name.localeCompare(b.name));
}

function documentGroupKey({ name, kind, origin }: ReportDocumentCoverage) {
  return JSON.stringify([name, kind, origin]);
}

function documentKey({ name, kind, origin, sha256 }: ReportDocumentCoverage) {
  return { name, kind, origin, sha256 };
}

type ReportCoverage = {
  readiness: string;
  actual_query_mode: string;
  fallback_reason: string | null;
  active_documents: number;
  total_chunks: number;
  valid_vectors: number;
  pending_chunks: number;
  failed_chunks: number;
  embedding_model: string | null;
  embedding_dimensions: number | null;
  last_updated_ms: number | null;
  last_error: string | null;
  cache_hits?: number;
  cache_misses?: number;
  api_requests?: number;
  indexing_state?: string;
  key_configured?: boolean;
  documents: ReportDocumentCoverage[];
};

export type ImportQualityReport = {
  document_name: string;
  source_sha256: string;
  duplicate_detected: boolean;
  pages_detected: number;
  pages_extracted: number;
  pages_requiring_review: number;
  scanned_pages: number[];
  unreadable_pages: number[];
  business_requirements: number;
  user_stories: number;
  acceptance_criteria: number;
  tables: number;
  conflicting_requirements: number;
  unmapped_sections: number;
  headers_footers_deduplicated: number;
  import_status: string;
  warnings: string[];
};

export function ReportKnowledgePanel({ workspaceId, compose, openFiles }: {
  workspaceId: string;
  compose: (text: string) => void;
  openFiles: () => void;
}) {
  const [busy, setBusy] = useState(false);
  const [status, setStatus] = useState('');
  const [coverage, setCoverage] = useState<ReportCoverage | null>(null);
  const [coverageError, setCoverageError] = useState('');
  const [uploads, setUploads] = useState<Upload[]>([]);
  const [results, setResults] = useState<UploadResult[]>([]);
  const [action, setAction] = useState<DocumentAction | null>(null);
  const [actionError, setActionError] = useState('');
  const [catalogRefreshToken, setCatalogRefreshToken] = useState(0);
  const mounted = useRef(false);
  const coverageRequest = useRef(0);

  useEffect(() => {
    mounted.current = true;
    return () => { mounted.current = false; };
  }, []);

  const refreshCoverage = useCallback(async () => {
    const request = ++coverageRequest.current;
    try {
      const next = await invokeIpc<ReportCoverage>('ipc_report_knowledge_coverage', { id: workspaceId });
      if (!mounted.current || request !== coverageRequest.current) return;
      setCoverage(next);
      setCoverageError('');
    } catch (error) {
      if (mounted.current && request === coverageRequest.current) setCoverageError(String(error));
    }
  }, [workspaceId]);

  useEffect(() => {
    void refreshCoverage();
  }, [refreshCoverage]);

  async function refreshIndex() {
    if (!mounted.current) return;
    setCatalogRefreshToken(prev => prev + 1);
    await refreshCoverage();
  }

  async function indexDrafts() {
    setBusy(true);
    setStatus('');
    try {
      await invokeIpc('ipc_index_project_reports', { id: workspaceId });
      if (mounted.current) setStatus('BA and user-story drafts indexed locally.');
      await refreshIndex();
    } catch (error) {
      if (mounted.current) setStatus(String(error));
    } finally {
      if (mounted.current) setBusy(false);
    }
  }

  function changeUpload(index: number, changes: Partial<Upload>) {
    setUploads(current => current.map((item, position) => position === index ? { ...item, ...changes } : item));
  }

  async function importReports(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (busy || !uploads.length) return;
    const form = event.currentTarget;
    setBusy(true);
    setResults([]);
    try {
      for (const { file, kind, gemini } of uploads) {
        if (!mounted.current) return;
        setStatus(`Indexing ${file.name}…`);
        let result: UploadResult;
        try {
          const bytesBase64 = await reportFileBase64(file);
          if (!mounted.current) return;
          const receipt = await invokeIpc<ImportReceipt>('ipc_import_knowledge_report_bytes', {
            id: workspaceId, name: file.name, bytesBase64, kind, geminiTestData: gemini,
          });
          result = uploadResult(receipt);
        } catch (error) {
          result = { name: file.name, message: `${file.name}: ${String(error)}`, error: true };
        }
        if (mounted.current) setResults(current => [...current, result]);
      }
      if (!mounted.current) return;
      setStatus('');
      setUploads([]);
      form.reset();
      await refreshIndex();
    } finally {
      if (mounted.current) setBusy(false);
    }
  }

  function selectAction(next: DocumentAction | null) {
    setActionError('');
    setAction(next);
  }

  async function applyAction() {
    if (!action || busy) return;
    setBusy(true);
    setActionError('');
    setStatus('');
    const args = { id: workspaceId, document: documentKey(action.document) };
    try {
      if (action.type === 'edit') {
        await invokeIpc('ipc_edit_report_document', { ...args, name: action.name, kind: action.kind });
        if (mounted.current) setStatus(`Saved ${action.name.trim()}.`);
      } else if (action.type === 'delete') {
        await invokeIpc('ipc_remove_report_document', args);
        if (mounted.current) setStatus(`Removed ${action.document.name} from the workspace.`);
      } else if (action.file) {
        const bytesBase64 = await reportFileBase64(action.file);
        if (!mounted.current) return;
        const receipt = await invokeIpc<ImportReceipt>('ipc_replace_report_document', {
          ...args, filename: action.file.name, bytesBase64, geminiTestData: action.gemini,
        });
        if (mounted.current) setResults([uploadResult(receipt)]);
      }
      if (mounted.current) setAction(null);
      await refreshIndex();
    } catch (error) {
      if (mounted.current) setActionError(String(error));
      await refreshIndex();
    } finally {
      if (mounted.current) setBusy(false);
    }
  }

  const groups = groupDocuments(coverage?.documents ?? []);

  return <details className="mt-2 min-w-0 shrink-0 open:rounded-lg open:border open:border-border open:p-3">
    <summary className="cursor-pointer text-xs font-medium text-muted-foreground hover:text-foreground">
      Report knowledge{coverage?.active_documents ? ' (' + coverage.active_documents + ')' : ''}
    </summary>
    <div className="mt-3 max-h-[min(50vh,34rem)] space-y-3 overflow-y-auto pr-1">
      <section aria-label="Workspace documents" data-testid="report-documents" className="space-y-2">
        <div className="flex items-center justify-between gap-2">
          <h3 className="text-sm font-semibold">Documents{coverage ? ` (${groups.length})` : ''}</h3>
          <Button type="button" size="sm" variant="ghost" disabled={busy} onClick={() => void refreshCoverage()}>Refresh documents</Button>
        </div>
        {coverageError && <p role="alert" className="break-words text-xs text-destructive">{coverageError}</p>}
        {!coverageError && !coverage && <p className="text-xs text-muted-foreground">Loading documents…</p>}
        {coverage && !groups.length && <p className="text-xs text-muted-foreground">Import files to add documents to this workspace.</p>}
        {!!groups.length && <ul className="divide-y divide-border/70">
          {groups.map(([key, versions]) => {
            const [document] = versions;
            const rowAction = action && action.type !== 'delete' && documentGroupKey(action.document) === key ? action : null;
            const state = document.is_active ? `${document.chunks} searchable chunks` : document.publish_state;
            return <li key={key} className="space-y-2 py-2">
              <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-1">
                <div className="min-w-0 max-w-full">
                  <div className="break-all text-sm font-medium">{document.name}</div>
                  <div className="text-xs text-muted-foreground">
                    {reportKinds[document.kind] ?? document.kind} · {document.origin === 'generated_draft' ? 'Project draft' : 'Import'} · {state}
                  </div>
                </div>
                <div className="flex flex-wrap gap-1">
                  <Button type="button" variant="ghost" size="sm" disabled={busy}
                    onClick={() => selectAction({ type: 'edit', document, name: document.name, kind: document.kind })}>Edit</Button>
                  {document.is_active && document.origin === 'imported_reference' && <Button type="button" variant="ghost" size="sm" disabled={busy}
                    onClick={() => selectAction({ type: 'replace', document, file: null, gemini: false })}>Replace file</Button>}
                  <Button type="button" variant="ghost" size="sm" disabled={busy} className="text-destructive"
                    onClick={() => selectAction({ type: 'delete', document })}>Delete</Button>
                </div>
              </div>
              {document.last_error && <p className="break-words text-xs text-destructive">{document.last_error}</p>}
              {versions.length > 1 && <details className="text-xs text-muted-foreground">
                <summary className="cursor-pointer">{versions.length} versions</summary>
                <ul className="space-y-1 py-1 pl-3">
                  {versions.map(version => <li key={version.sha256}>Version {version.version} · {version.publish_state} · {version.chunks} chunks</li>)}
                </ul>
              </details>}
              {rowAction && <form className="space-y-2 rounded-md border border-border p-2.5"
                onSubmit={event => { event.preventDefault(); void applyAction(); }}>
                {rowAction.type === 'edit' ? <div className="grid gap-2 sm:grid-cols-[minmax(0,1fr)_auto]">
                  <Input aria-label="Document name" value={rowAction.name} required maxLength={240} disabled={busy}
                    onChange={event => setAction({ ...rowAction, name: event.target.value })} />
                  <ReportTypeField kind={rowAction.kind} disabled={busy} change={kind => setAction({ ...rowAction, kind })} />
                </div> : <div className="space-y-2">
                  <Input type="file" aria-label="Replacement file" accept={reportAccept} required disabled={busy}
                    onChange={event => setAction({ ...rowAction, file: event.target.files?.[0] ?? null })} />
                  <label className="flex items-start gap-2 text-xs text-muted-foreground">
                    <input type="checkbox" checked={rowAction.gemini} disabled={busy}
                      onChange={event => setAction({ ...rowAction, gemini: event.target.checked })} className="mt-0.5 shrink-0" />
                    Send this synthetic file to Gemini for embeddings
                  </label>
                </div>}
                <div className="flex flex-wrap gap-2">
                  <Button type="submit" size="sm" disabled={busy || (rowAction.type === 'edit' ? !rowAction.name.trim() : !rowAction.file)}>
                    {rowAction.type === 'edit' ? 'Save changes' : 'Replace document'}
                  </Button>
                  <Button type="button" size="sm" variant="ghost" disabled={busy} onClick={() => selectAction(null)}>Cancel</Button>
                </div>
                {actionError && <p role="alert" className="break-words text-xs text-destructive">{actionError}</p>}
              </form>}
            </li>;
          })}
        </ul>}
      </section>
      {coverage && <div data-testid="report-coverage" className="rounded-md border border-border/70 bg-muted/30 px-2.5 py-2 text-xs text-muted-foreground space-y-1">
        <div className="flex flex-wrap items-center justify-between gap-2 text-foreground">
          <span className="font-medium">{coverage.readiness}</span>
          <span>Mode: {coverage.actual_query_mode}</span>
        </div>
        <div>
          Docs: {coverage.active_documents} · Chunks: {coverage.total_chunks} · Valid vectors: {coverage.valid_vectors}
          {coverage.pending_chunks > 0 ? ` · Pending: ${coverage.pending_chunks}` : ''}
          {coverage.failed_chunks > 0 ? ` · Failed: ${coverage.failed_chunks}` : ''}
        </div>
        {(coverage.cache_hits !== undefined || coverage.api_requests !== undefined) && (
          <div>
            Cache hits: {coverage.cache_hits ?? 0} · API calls: {coverage.api_requests ?? 0}
            {coverage.indexing_state ? ` · State: ${coverage.indexing_state}` : ''}
          </div>
        )}
        {coverage.embedding_model && <div>Embedding: {coverage.embedding_model} ({coverage.embedding_dimensions ?? 0}d)</div>}
        {coverage.fallback_reason && <div>{coverage.fallback_reason}</div>}
        {coverage.key_configured === false && <div>For Gemini vectors, save an API key in Settings → Report Search &amp; Embeddings.</div>}
        {coverage.last_error && <div className="text-destructive">Last error: {coverage.last_error}</div>}
      </div>}
      <div className="flex flex-wrap gap-2">
        <Button variant="outline" size="sm" disabled={busy} onClick={() => void indexDrafts()}>Index BA and story drafts</Button>
        <Button variant="ghost" size="sm" onClick={() => compose('/reports ')}>Search reports</Button>
        <Button variant="ghost" size="sm" onClick={() => compose('/reports-gemini ')}>Search with Gemini</Button>
        <Button variant="ghost" size="sm" onClick={() => compose('/reports-summary ')}>Summarize test reports</Button>
        <Button variant="ghost" size="sm" onClick={() => compose('Show all requirements')}>All requirements</Button>
        <Button variant="ghost" size="sm" onClick={() => compose('Find conflicting requirements')}>Find conflicts</Button>
      </div>
      <form onSubmit={importReports} className="grid min-w-0 gap-2">
        <Input type="file" aria-label="Select report files" name="report" accept={reportAccept} multiple required
          disabled={busy} className="w-full min-w-0" onChange={event => {
            setUploads(Array.from(event.target.files ?? [], file => ({ file, kind: 'business_analysis', gemini: false })));
          }} />
        {uploads.map(({ file, kind, gemini }, index) => <div key={index} className="grid min-w-0 gap-1.5 rounded-md border border-border/70 px-2.5 py-2">
          <div className="grid items-center gap-2 sm:grid-cols-[minmax(0,1fr)_auto]">
            <span className="break-all text-sm">{file.name}</span>
            <ReportTypeField kind={kind} label={`Type for ${file.name}`} disabled={busy} change={kind => changeUpload(index, { kind })} />
          </div>
          <label className="flex items-start gap-2 text-xs text-muted-foreground">
            <input name="gemini" type="checkbox" checked={gemini} disabled={busy}
              onChange={event => changeUpload(index, { gemini: event.target.checked })} className="mt-0.5 shrink-0" />
            Send this synthetic file to Gemini for embeddings
          </label>
        </div>)}
        <Button type="submit" variant="outline" size="sm" disabled={busy || !uploads.length} className="justify-self-start">
          {uploads.length > 1 ? `Import ${uploads.length} reports` : 'Import report'}
        </Button>
      </form>
      {results.map(({ name, message, error, quality: importQuality }, index) => <div key={`${name}-${index}`} className="space-y-1">
        <p role={error ? 'alert' : undefined} className={`break-words text-xs ${error ? 'text-destructive' : 'text-muted-foreground'}`}>{message}</p>
        {importQuality && <div data-testid="import-quality-report" className="rounded-md border border-border/70 bg-muted/20 px-2.5 py-2 text-xs text-muted-foreground space-y-1">
        <div className="flex flex-wrap items-center justify-between gap-2 text-foreground">
          <span className="font-medium">Document: {importQuality.document_name}</span>
          <span>Status: {importQuality.import_status}{importQuality.duplicate_detected ? ' (duplicate)' : ''}</span>
        </div>
        <div>
          Pages: {importQuality.pages_extracted}/{importQuality.pages_detected} extracted
          {importQuality.pages_requiring_review > 0 ? ` · Review required: ${importQuality.pages_requiring_review}` : ''}
          {' · '}Tables: {importQuality.tables}
        </div>
        <div>
          Requirements: {importQuality.business_requirements} · User stories: {importQuality.user_stories} · AC: {importQuality.acceptance_criteria}
          {importQuality.conflicting_requirements > 0 ? ` · Conflicts: ${importQuality.conflicting_requirements}` : ''}
          {importQuality.unmapped_sections > 0 ? ` · Unmapped sections: ${importQuality.unmapped_sections}` : ''}
        </div>
        {importQuality.warnings.length > 0 && (
          <ul className="list-disc pl-4 text-amber-600 dark:text-amber-400">
            {importQuality.warnings.slice(0, 5).map((w, i) => <li key={i}>{w}</li>)}
          </ul>
        )}
        </div>}
      </div>)}
      {status && <p role="status" className="break-words text-sm text-muted-foreground">{status}</p>}
      {action?.type === 'delete' && <ConfirmAction open title="Delete document?"
        description={<>Remove <strong className="break-all">{action.document.name}</strong> and all its versions from this workspace’s index. The original files stay on disk.</>}
        label="Delete document" busy={busy} error={actionError}
        close={() => selectAction(null)} confirm={() => void applyAction()} />}
      <TestCatalogPanel workspaceId={workspaceId} compose={compose} refreshToken={catalogRefreshToken} openFiles={openFiles} />
    </div>
  </details>;
}
