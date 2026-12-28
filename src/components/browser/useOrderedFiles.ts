import {
  attachPrefixes,
  orderedItems,
  packOrderKeys,
  type OrderOptions,
  type OrderReply,
  type OrderRequest,
} from '../../lib/ordering';
import { useEffect, useMemo, useState, useRef } from 'react';
import { sortFiles, type Display, type FileEntry } from '../../lib/files';

// A large listing is sorted and filtered off-thread. Transfer only the sort
// keys once per listing, never file bodies or long duplicate parent paths.
export function useOrderedFiles(entries: FileEntry[], options: Display) {
  // A layout change must not send the whole folder back through the sort worker.
  const { sort, desc, filter, foldersFirst, hidden } = options;
  const display = useMemo<OrderOptions>(
    () => ({ sort, desc, filter, foldersFirst, hidden }),
    [sort, desc, filter, foldersFirst, hidden],
  );
  const [failed, setFailed] = useState(false);
  const [sorted, setSorted] = useState<{
    source: FileEntry[];
    display: OrderOptions;
    items: FileEntry[];
  }>();
  const worker = useRef<Worker | null>(null);
  const last = useRef<FileEntry[] | null>(null);
  const latest = useRef(0);
  const asyncSort = entries.length > 2048 && typeof Worker !== 'undefined' && !failed;
  useEffect(() => {
    return () => {
      worker.current?.terminate();
      worker.current = null;
      last.current = null;
    };
  }, []);
  useEffect(() => {
    if (!asyncSort) {
      worker.current?.terminate();
      worker.current = null;
      last.current = null;
      setSorted(undefined);
      return;
    }
    const serial = ++latest.current;
    let live = true;
    const timer = setTimeout(
      () => {
        try {
          const task = (worker.current ??= new Worker(
            new URL('../../lib/ordering.worker.ts', import.meta.url),
            { type: 'module' },
          ));
          let visible: FileEntry[] | undefined;
          task.onerror = () => {
            if (live) setFailed(true);
          };
          task.onmessage = (e: MessageEvent<OrderReply>) => {
            if (!live || serial !== e.data.serial) return;
            if ('prefixes' in e.data) {
              if (visible) attachPrefixes(visible, e.data.prefixes);
              return;
            }
            visible = orderedItems(entries, e.data.order);
            setSorted({ source: entries, display, items: visible });
          };
          const rows = last.current === entries ? undefined : packOrderKeys(entries);
          const request: OrderRequest = { rows, display, serial };
          task.postMessage(
            request,
            rows ? [rows.size.buffer, rows.modified_ms.buffer, rows.flags.buffer] : [],
          );
          last.current = entries;
        } catch {
          setFailed(true);
        }
      },
      last.current === entries ? 16 : 0,
    );
    return () => {
      clearTimeout(timer);
      live = false;
    };
  }, [asyncSort, entries, display]);
  const items = useMemo(
    () =>
      asyncSort
        ? // FileTable remounts for a new location or tab. On a refresh keep
          // this folder's last complete order so virtual scroll doesn't clamp
          // to the first 64 rows while the replacement is being sorted.
          sorted
          ? sorted.items
          : sortFiles(entries.slice(0, 64), display)
        : sortFiles(entries, display),
    [asyncSort, display, entries, sorted],
  );
  return {
    items,
    ordering: asyncSort && (sorted?.source !== entries || sorted.display !== display),
  };
}
