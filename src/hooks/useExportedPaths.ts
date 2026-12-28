import { useEffect, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import type { ExportHistoryEntry } from '../components/modals/ExportHistoryModal';
import { Invokes } from '../types/invokes';

/** The photos the export history says were exported without an error. */
export function useExportedPaths(): ReadonlySet<string> {
  const [paths, setPaths] = useState<ReadonlySet<string>>(new Set());

  useEffect(() => {
    const load = () =>
      invoke<ExportHistoryEntry[]>(Invokes.GetExportHistory)
        .then((entries) => setPaths(new Set(entries.filter((entry) => !entry.error).map((entry) => entry.path))))
        .catch((error) => console.error('Failed to read the export history:', error));
    void load();
    const unlisten = listen('export-history-changed', load);
    return () => {
      void unlisten.then((stop) => stop());
    };
  }, []);

  return paths;
}
