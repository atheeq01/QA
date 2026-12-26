import * as React from 'react';
import { toast } from 'sonner';
import { hasTauriBridge, invokeIpc } from './ipc';

export interface CodeWorkspace {
  id: string;
  path: string;
  git: boolean;
  analysis?: { directory: string; structure: string; ba: string; areas: number; surfaces: number };
  inventory: {
    files: number;
    skipped: number;
    limited: boolean;
    packages: { manifest: string; ecosystem: string }[];
  };
}

export interface ClearCacheReport {
  workspace_id: string | null;
  removed_entries: number;
  freed_bytes: number;
  cleared_paths: string[];
  preserved: string[];
  failed_paths?: string[];
}

const selectionKey = 'qa-forge.code-workspace';

function formatBytes(bytes: number) {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}

export function useCodeWorkspace() {
  const [workspace, setWorkspace] = React.useState<CodeWorkspace>();
  const [busy, setBusy] = React.useState(() => Boolean(localStorage.getItem(selectionKey)));
  const [cacheBusy, setCacheBusy] = React.useState(false);
  const [cacheEpoch, setCacheEpoch] = React.useState(0);
  React.useEffect(() => {
    const id = localStorage.getItem(selectionKey);
    if (!id || !hasTauriBridge()) {
      setBusy(false);
      return;
    }
    let active = true;
    void invokeIpc<CodeWorkspace>('ipc_restore_code_folder', { id })
      .then((folder) => {
        if (active) setWorkspace(folder);
      })
      .catch((error: unknown) => {
        if (!active) return;
        localStorage.removeItem(selectionKey);
        toast.error(String(error));
      })
      .finally(() => {
        if (active) setBusy(false);
      });
    return () => {
      active = false;
    };
  }, []);

  async function clearCache(id: string) {
    setCacheBusy(true);
    try {
      const report = await invokeIpc<ClearCacheReport>('ipc_clear_project_cache', {
        id,
        includeProfiles: false,
      });
      setWorkspace((prev) => (prev?.id === id ? { ...prev, analysis: undefined } : prev));
      setCacheEpoch((n) => n + 1);
      if (report.failed_paths && report.failed_paths.length > 0) {
        toast.error(
          `Could not remove locked cache paths: ${report.failed_paths.join(', ')}. Close running targets and retry.`,
        );
      } else if (report.removed_entries > 0) {
        toast.success(
          `Cleared ${report.removed_entries} cache items (${formatBytes(report.freed_bytes)}). Ready for clean uncached run.`,
        );
      } else {
        toast.success('Project cache is already clean.');
      }
      return report;
    } catch (error) {
      toast.error(String(error));
      return null;
    } finally {
      setCacheBusy(false);
    }
  }

  async function openFolder() {
    setBusy(true);
    try {
      const folder = await invokeIpc<CodeWorkspace | null>('ipc_open_code_folder');
      if (folder) {
        localStorage.setItem(selectionKey, folder.id);
        setWorkspace(folder);
        setCacheEpoch((n) => n + 1);
      }
      return folder;
    } catch (error) {
      toast.error(String(error));
      return null;
    } finally {
      setBusy(false);
    }
  }

  async function importRepository(url: string) {
    setBusy(true);
    try {
      const folder = await invokeIpc<CodeWorkspace>('ipc_import_public_repository', { url });
      localStorage.setItem(selectionKey, folder.id);
      setWorkspace(folder);
      setCacheEpoch((n) => n + 1);
      return folder;
    } finally {
      setBusy(false);
    }
  }

  return {
    workspace,
    busy,
    cacheBusy,
    cacheEpoch,
    openFolder,
    importRepository,
    clearCache,
  };
}
