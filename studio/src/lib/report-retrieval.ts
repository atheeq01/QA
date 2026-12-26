const reportSearchKey = 'qa-forge.report-search';
const reportStrategyKey = 'qa-forge.report-strategy';

export type ReportSearchMode = 'local' | 'gemini';
export type ReportSearchStrategy = 'keyword' | 'semantic' | 'hybrid';

export interface ReportCoverageSummary {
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
  cache_hits: number;
  cache_misses: number;
  api_requests: number;
  indexing_state: string;
  key_configured: boolean;
}

export interface EmbeddingConnectionStatus {
  key_configured: boolean;
  ok: boolean;
  model: string;
  dimensions: number;
  message: string;
}

export function reportSearchMode(): ReportSearchMode {
  return localStorage.getItem(reportSearchKey) === 'gemini' ? 'gemini' : 'local';
}

export function saveReportSearchMode(mode: ReportSearchMode) {
  localStorage.setItem(reportSearchKey, mode);
}

export function reportSearchStrategy(): ReportSearchStrategy {
  const stored = localStorage.getItem(reportStrategyKey);
  if (stored === 'keyword' || stored === 'semantic' || stored === 'hybrid') {
    return stored;
  }
  return reportSearchMode() === 'gemini' ? 'hybrid' : 'keyword';
}

export function saveReportSearchStrategy(strategy: ReportSearchStrategy) {
  localStorage.setItem(reportStrategyKey, strategy);
}
