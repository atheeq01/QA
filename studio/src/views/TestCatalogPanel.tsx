import { useCallback, useEffect, useRef, useState } from 'react';
import { Badge, Button, Input } from '@/components/ui/primitives';
import { invokeIpc } from '@/lib/ipc';

export type TestCaseCategory = 'documented' | 'discovered' | 'generated' | 'executed';
export type CategoryFilter = 'all' | TestCaseCategory;

export type UnifiedTestCase = {
  id: string;
  category: TestCaseCategory;
  title: string;
  module: string;
  requirement_ids: string[];
  source_ref: string;
  expected: string;
  verdict: string;
};

export type CategoryCounts = {
  documented: number;
  discovered: number;
  generated: number;
  executed: number;
};

export type PaginatedTestCatalog = {
  workspace_id: string;
  total_count: number;
  counts_by_category: CategoryCounts;
  offset: number;
  limit: number;
  has_more: boolean;
  items: UnifiedTestCase[];
  uncovered_requirements: string[];
};

export type CapabilityItem = {
  supported: boolean;
  detail: string;
};

export type ExistingTestCapability = {
  supported: boolean;
  runners: string[];
  detail: string;
};

export type TargetCapabilities = {
  web: CapabilityItem;
  desktop: CapabilityItem;
  backend_api: CapabilityItem;
  database: CapabilityItem;
  existing_tests: ExistingTestCapability;
  authentication: CapabilityItem;
  unsupported_technologies: string[];
  missing_environment: string[];
};

const PAGE_SIZE = 25;

const CATEGORY_OPTIONS: Array<{ value: CategoryFilter; label: string }> = [
  { value: 'all', label: 'All' },
  { value: 'documented', label: 'Documented' },
  { value: 'discovered', label: 'Discovered' },
  { value: 'generated', label: 'Generated' },
  { value: 'executed', label: 'Executed' },
];

function verdictVariant(verdict: string): 'success' | 'destructive' | 'warning' | 'secondary' {
  const normalized = verdict.trim().toLowerCase();
  if (normalized === 'passed') return 'success';
  if (normalized === 'failed' || normalized === 'blocked') return 'destructive';
  if (normalized === 'partial execution' || normalized === 'unable to verify') return 'warning';
  return 'secondary';
}

export function TestCatalogPanel({
  workspaceId,
  compose,
  refreshToken = 0,
  openFiles,
}: {
  workspaceId: string;
  compose?: (text: string) => void;
  refreshToken?: number;
  openFiles: () => void;
}) {
  const [category, setCategory] = useState<CategoryFilter>('all');
  const [topicInput, setTopicInput] = useState('');
  const [appliedTopic, setAppliedTopic] = useState('');
  const [requirementInput, setRequirementInput] = useState('');
  const [appliedRequirement, setAppliedRequirement] = useState('');
  const [offset, setOffset] = useState(0);

  const [catalog, setCatalog] = useState<PaginatedTestCatalog | null>(null);
  const [catalogLoading, setCatalogLoading] = useState(false);
  const [catalogError, setCatalogError] = useState<string | null>(null);

  const [capabilities, setCapabilities] = useState<TargetCapabilities | null>(null);
  const [capabilitiesLoading, setCapabilitiesLoading] = useState(false);
  const [capabilitiesError, setCapabilitiesError] = useState<string | null>(null);

  const activeWorkspaceRef = useRef(workspaceId);
  const catalogSeqRef = useRef(0);
  const capabilitiesSeqRef = useRef(0);

  useEffect(() => {
    activeWorkspaceRef.current = workspaceId;
    catalogSeqRef.current += 1;
    capabilitiesSeqRef.current += 1;
    setCategory('all');
    setTopicInput('');
    setAppliedTopic('');
    setRequirementInput('');
    setAppliedRequirement('');
    setOffset(0);
    setCatalog(null);
    setCatalogError(null);
    setCapabilities(null);
    setCapabilitiesError(null);
  }, [workspaceId]);

  const loadCapabilities = useCallback(async () => {
    const targetWorkspace = workspaceId;
    const seq = ++capabilitiesSeqRef.current;
    setCapabilitiesLoading(true);
    setCapabilitiesError(null);
    try {
      const next = await invokeIpc<TargetCapabilities>('ipc_discover_target_capabilities', {
        id: targetWorkspace,
      });
      if (activeWorkspaceRef.current !== targetWorkspace || capabilitiesSeqRef.current !== seq) {
        return;
      }
      setCapabilities(next);
    } catch (error) {
      if (activeWorkspaceRef.current !== targetWorkspace || capabilitiesSeqRef.current !== seq) {
        return;
      }
      setCapabilities(null);
      setCapabilitiesError(error instanceof Error ? error.message : String(error));
    } finally {
      if (activeWorkspaceRef.current === targetWorkspace && capabilitiesSeqRef.current === seq) {
        setCapabilitiesLoading(false);
      }
    }
  }, [workspaceId]);

  const loadCatalog = useCallback(async () => {
    const targetWorkspace = workspaceId;
    const seq = ++catalogSeqRef.current;
    setCatalogLoading(true);
    setCatalogError(null);
    try {
      const next = await invokeIpc<PaginatedTestCatalog>('ipc_query_test_catalog', {
        id: targetWorkspace,
        query: {
          category: category === 'all' ? null : category,
          topic: appliedTopic || null,
          requirement_id: appliedRequirement || null,
          offset,
          limit: PAGE_SIZE,
        },
      });
      if (
        activeWorkspaceRef.current !== targetWorkspace ||
        catalogSeqRef.current !== seq ||
        next.workspace_id !== targetWorkspace
      ) {
        return;
      }
      setCatalog(next);
    } catch (error) {
      if (activeWorkspaceRef.current !== targetWorkspace || catalogSeqRef.current !== seq) {
        return;
      }
      setCatalog(null);
      setCatalogError(error instanceof Error ? error.message : String(error));
    } finally {
      if (activeWorkspaceRef.current === targetWorkspace && catalogSeqRef.current === seq) {
        setCatalogLoading(false);
      }
    }
  }, [workspaceId, category, appliedTopic, appliedRequirement, offset, refreshToken]);

  useEffect(() => {
    void loadCapabilities();
  }, [loadCapabilities]);

  useEffect(() => {
    void loadCatalog();
  }, [loadCatalog]);

  function selectCategory(next: CategoryFilter) {
    setCategory(next);
    setOffset(0);
  }

  function applyFilters() {
    setAppliedTopic(topicInput.trim());
    setAppliedRequirement(requirementInput.trim());
    setOffset(0);
  }

  function resetFilters() {
    setCategory('all');
    setTopicInput('');
    setAppliedTopic('');
    setRequirementInput('');
    setAppliedRequirement('');
    setOffset(0);
  }

  const counts = catalog?.counts_by_category;
  const totalCount = catalog?.total_count ?? 0;
  const pageStart = totalCount === 0 ? 0 : (catalog?.offset ?? 0) + 1;
  const pageEnd = totalCount === 0 ? 0 : (catalog?.offset ?? 0) + (catalog?.items.length ?? 0);

  return (
    <div data-testid="test-catalog-panel" className="space-y-3 border-t border-border/70 pt-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="text-xs font-medium text-foreground">
          Test catalog &amp; target capabilities
        </div>
        <Button
          variant="outline"
          size="sm"
          disabled={catalogLoading || capabilitiesLoading}
          onClick={() => {
            void loadCapabilities();
            void loadCatalog();
          }}
        >
          {catalogLoading || capabilitiesLoading ? 'Refreshing…' : 'Refresh catalog'}
        </Button>
      </div>

      {capabilitiesLoading && !capabilities && (
        <p role="status" className="text-xs text-muted-foreground">
          Discovering target capabilities…
        </p>
      )}
      {capabilitiesError && (
        <div role="alert" className="rounded-md border border-destructive/40 bg-fail-surface px-2.5 py-2 text-xs text-destructive">
          Target capability discovery failed: {capabilitiesError}
        </div>
      )}
      {capabilities && (
        <div
          data-testid="target-capabilities"
          className="rounded-md border border-border/70 bg-muted/20 px-2.5 py-2 text-xs space-y-1.5"
        >
          <div className="flex flex-wrap gap-1.5">
            {(
              [
                ['Web', capabilities.web.supported, 'Configured', 'Setup needed', capabilities.web.detail],
                ['Desktop', capabilities.desktop.supported, 'Detected', 'No target detected', capabilities.desktop.detail],
                ['API', capabilities.backend_api.supported, 'Configured', 'Setup needed', capabilities.backend_api.detail],
                ['Database', capabilities.database.supported, 'Configured', 'Setup needed', capabilities.database.detail],
                ['Test login', capabilities.authentication.supported, 'Configured', 'Setup needed', capabilities.authentication.detail],
                [
                  capabilities.existing_tests.runners.length > 0
                    ? `Tests (${capabilities.existing_tests.runners.join(', ')})`
                    : 'Tests',
                  capabilities.existing_tests.supported,
                  'Detected',
                  'None detected',
                  capabilities.existing_tests.detail,
                ],
              ] as const
            ).map(([label, supported, available, missing, detail]) => (
              <div key={label} className="min-w-0 basis-[13rem] grow space-y-1 p-1">
                <Badge variant={supported ? 'success' : 'secondary'}>
                  {label} · {supported ? available : missing}
                </Badge>
                <p className="break-words text-muted-foreground">{detail}</p>
              </div>
            ))}
          </div>
          {capabilities.unsupported_technologies.length > 0 && (
            <div className="text-warning">
              Unsupported: {capabilities.unsupported_technologies.join(' · ')}
            </div>
          )}
          <Button type="button" variant="ghost" size="sm" onClick={openFiles}>Open project setup</Button>
        </div>
      )}

      <div className="flex flex-wrap items-center gap-1.5" role="group" aria-label="Test case category">
        {CATEGORY_OPTIONS.map((opt) => {
          const count =
            opt.value === 'all'
              ? counts
                ? counts.documented + counts.discovered + counts.generated + counts.executed
                : null
              : counts
                ? counts[opt.value]
                : null;
          const active = category === opt.value;
          return (
            <Button
              key={opt.value}
              size="sm"
              variant={active ? 'default' : 'outline'}
              aria-pressed={active}
              onClick={() => selectCategory(opt.value)}
            >
              {opt.label}
              {count !== null ? ` (${count})` : ''}
            </Button>
          );
        })}
      </div>

      <form
        onSubmit={(event) => {
          event.preventDefault();
          applyFilters();
        }}
        className="grid gap-2 sm:grid-cols-[minmax(0,1fr)_minmax(0,140px)_auto_auto]"
      >
        <Input
          aria-label="Filter by topic"
          placeholder="Filter by topic or title…"
          value={topicInput}
          onChange={(event) => setTopicInput(event.target.value)}
        />
        <Input
          aria-label="Filter by requirement ID"
          placeholder="Req ID (e.g. REQ-01)"
          value={requirementInput}
          onChange={(event) => setRequirementInput(event.target.value)}
        />
        <Button type="submit" size="sm" variant="outline" disabled={catalogLoading}>
          Filter
        </Button>
        {(category !== 'all' || appliedTopic || appliedRequirement) && (
          <Button type="button" size="sm" variant="ghost" onClick={resetFilters}>
            Clear
          </Button>
        )}
      </form>

      {catalogLoading && (
        <p role="status" className="text-xs text-muted-foreground">
          Loading test catalog…
        </p>
      )}
      {catalogError && (
        <div role="alert" className="rounded-md border border-destructive/40 bg-fail-surface px-2.5 py-2 text-xs text-destructive">
          Test catalog query failed: {catalogError}
        </div>
      )}

      {!catalogLoading && !catalogError && catalog && (
        <div className="space-y-2">
          {catalog.uncovered_requirements.length > 0 && (
            <div className="rounded-md border border-border/70 bg-warning-surface/40 px-2.5 py-1.5 text-xs text-warning">
              Uncovered requirements ({catalog.uncovered_requirements.length}):{' '}
              {catalog.uncovered_requirements.slice(0, 8).join(', ')}
              {catalog.uncovered_requirements.length > 8 ? '…' : ''}
            </div>
          )}

          {catalog.items.length === 0 ? (
            <p className="text-xs text-muted-foreground">
              No test cases match the current workspace or filters.
            </p>
          ) : (
            <ul className="space-y-1.5" data-testid="test-catalog-items">
              {catalog.items.map((item) => (
                <li
                  key={`${item.category}:${item.id}:${item.source_ref}`}
                  className="rounded-md border border-border/70 bg-background/60 px-2.5 py-2 text-xs space-y-1"
                >
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div className="flex flex-wrap items-center gap-1.5 font-medium text-foreground">
                      <span>{item.id}</span>
                      <Badge variant="outline">{item.category}</Badge>
                      {item.module && <span className="text-muted-foreground">· {item.module}</span>}
                    </div>
                    <Badge variant={verdictVariant(item.verdict)}>{item.verdict}</Badge>
                  </div>
                  <div className="text-foreground">{item.title}</div>
                  {item.expected && (
                    <div className="text-muted-foreground">Expected: {item.expected}</div>
                  )}
                  <div className="flex flex-wrap items-center justify-between gap-2 text-[11px] text-muted-foreground">
                    <span className="truncate" title={item.source_ref}>
                      {item.source_ref}
                      {item.requirement_ids.length > 0
                        ? ` · Reqs: ${item.requirement_ids.join(', ')}`
                        : ''}
                    </span>
                    {compose && (
                      <Button
                        type="button"
                        variant="ghost"
                        size="sm"
                        onClick={() => compose(`${item.category === 'discovered' ? 'Run' : 'Inspect'} test case ${item.id}: ${item.title}`)}
                      >
                        {item.category === 'discovered' ? 'Run in chat' : 'Use in chat'}
                      </Button>
                    )}
                  </div>
                </li>
              ))}
            </ul>
          )}

          <div className="flex flex-wrap items-center justify-between gap-2 pt-1 text-xs text-muted-foreground">
            <span>
              {totalCount === 0
                ? '0 items'
                : `Showing ${pageStart}–${pageEnd} of ${totalCount}`}
            </span>
            <div className="flex items-center gap-1.5">
              <Button
                type="button"
                size="sm"
                variant="outline"
                disabled={catalogLoading || offset === 0}
                onClick={() => setOffset((prev) => Math.max(0, prev - PAGE_SIZE))}
              >
                Previous
              </Button>
              <Button
                type="button"
                size="sm"
                variant="outline"
                disabled={catalogLoading || !catalog.has_more}
                onClick={() => setOffset((prev) => prev + PAGE_SIZE)}
              >
                Next
              </Button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
