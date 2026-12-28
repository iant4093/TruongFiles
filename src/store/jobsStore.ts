import type { VfsUri } from '../lib/vfsUri';
import { useEffect } from 'react';
import { create } from 'zustand';
import { Channel, invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { native, describeError } from '../lib/ipc';
import { useBrowser } from './browser';
import { useWorkspace } from './panesStore';
import { toast } from './feedback';

export type Progress = { job_id: number; bytes_done: number; bytes_total: number | null };
export type Activity = Progress & {
  label: string;
  generation?: number;
  destination?: VfsUri;
  source_folder?: VfsUri;
  refresh_all?: boolean;
  status: 'queued' | 'running' | 'paused' | 'cancelling' | 'cancelled' | 'failed' | 'done';
  pausable: boolean;
  speed_bps: number;
  eta_sec: number | null;
  detail: string;
  revision: number;
};
export const finished = (a: Activity) => ['done', 'failed', 'cancelled'].includes(a.status);
export const percent = (a: Progress) =>
  a.bytes_total ? Math.min(100, Math.round((100 * a.bytes_done) / a.bytes_total)) : null;
interface History {
  items: Activity[];
  generation: number;
  activeAtClear: Set<number>;
}
export const useJobs = create<History>(() => ({
  items: [],
  generation: 0,
  activeAtClear: new Set(),
}));
type ClearEvent = { generation: number; active: number[] };

export function clearJobs({ generation, active }: ClearEvent) {
  const current = useJobs.getState();
  if (generation <= current.generation) return;
  const activeAtClear = new Set(active);
  useJobs.setState({
    generation,
    activeAtClear,
    items: current.items.filter(
      (a) => (a.generation ?? 0) >= generation || activeAtClear.has(a.job_id),
    ),
  });
}

function related(one: VfsUri, two: VfsUri): boolean {
  if (one.scheme === 'archive') return related(one.outer, two);
  if (two.scheme === 'archive') return related(one, two.outer);
  const within = (a: string, b: string) =>
    a === b || !a || !b || a.startsWith(b + '/') || b.startsWith(a + '/');
  if (one.scheme === 'wsl')
    return (
      two.scheme === 'wsl' &&
      one.distro === two.distro &&
      within(one.linux_path.replace(/\/+$/, ''), two.linux_path.replace(/\/+$/, ''))
    );
  if (one.scheme === 'cloud')
    return (
      two.scheme === 'cloud' &&
      one.remote === two.remote &&
      within(one.path.toLowerCase(), two.path.toLowerCase())
    );
  const key = (path: string) =>
    (path.startsWith('/') ? path : path.replaceAll('\\', '/'))
      .normalize('NFC')
      .toLowerCase()
      .replace(/\/+$/, '');
  return two.scheme === 'local' && within(key(one.path), key(two.path));
}

const refreshing = new Set<() => void>();
function refreshAffected(job: Activity) {
  const browser = useBrowser.getState();
  for (const side of ['left', 'right'] as const) {
    const table = browser[side];
    if (!table) continue;
    const { destination, source_folder } = job;
    if (
      !job.refresh_all &&
      (destination || source_folder) &&
      !(destination && related(table.uri, destination)) &&
      !(source_folder && related(table.uri, source_folder))
    )
      continue;
    const refresh = table.refresh;
    if (refreshing.has(refresh)) continue;
    refreshing.add(refresh);
    setTimeout(() => {
      refreshing.delete(refresh);
      if (useBrowser.getState()[side]?.refresh === refresh) refresh();
    }, 75);
  }
}

// A fast job may finish and be cleared in another window while the
// initiating invoke still waits for its ID. Retain replies only in flight.
const early = new Map<number, Activity>();
let registering = 0;
const waiting = new Map<number, (item: Activity) => void>();
function settled(item: Activity) {
  const callback = waiting.get(item.job_id);
  if (callback) {
    waiting.delete(item.job_id);
    callback(item);
  }
}
export function updateJob(item: Activity, initial = false) {
  const state = useJobs.getState();
  const previous = state.items.find((row) => row.job_id === item.job_id);
  if (previous && (previous.revision >= item.revision || finished(previous))) return;
  const cleared =
    (item.generation ?? 0) < state.generation && !state.activeAtClear.has(item.job_id);
  const done = finished(item);
  if (!cleared) {
    // Changing byte counts does not change the position of a running task.
    const items =
      previous && !done
        ? state.items.map((row) => (row === previous ? item : row))
        : [item, ...state.items.filter((row) => row !== previous)]
            .sort((a, b) => Number(finished(a)) - Number(finished(b)) || b.job_id - a.job_id)
            .slice(0, 228);
    useJobs.setState({ items });
  }
  if (done) {
    if (registering) early.set(item.job_id, item);
    settled(item);
    if (!initial) {
      if (!cleared && item.status === 'failed') toast.error(item.detail, item.label);
      refreshAffected(item);
    }
  }
}
export function useJobEvents() {
  useEffect(() => {
    if (!native()) return;
    let closed = false;
    const handlers = [
      listen<Activity>('jobs:update', (e) => {
        if (!closed) updateJob(e.payload);
      }),
      listen<ClearEvent>('jobs:cleared', (event) => {
        if (!closed) clearJobs(event.payload);
      }),
    ];
    void Promise.all(handlers)
      .then(() => invoke<Activity[]>('job_list'))
      .then((rows) => {
        if (!closed) rows.forEach((item) => updateJob(item, true));
      })
      .catch(() => {});
    return () => {
      closed = true;
      handlers.forEach((p) => void p.then((stop) => stop()).catch(() => {}));
    };
  }, []);
}
type JobCommand =
  'job_transfer' | 'job_delete' | 'job_archive' | 'job_convert' | 'job_batch_rename' | 'job_sync';
export async function enqueue(
  command: JobCommand,
  args: Record<string, unknown>,
  onEnd?: (activity: Activity) => void,
) {
  const onProgress = new Channel<Progress>();
  onProgress.onmessage = (progress) => {
    const current = useJobs.getState().items.find((x) => x.job_id === progress.job_id);
    if (current && current.status === 'running' && progress.bytes_done > current.bytes_done) {
      useJobs.setState(({ items }) => ({
        items: items.map((row) => (row === current ? { ...row, ...progress } : row)),
      }));
    }
  };
  if (onEnd) registering++;
  try {
    const id = await invoke<number>(command, { ...args, onProgress });
    const known = early.get(id) ?? useJobs.getState().items.find((x) => x.job_id === id);
    if (onEnd) {
      waiting.set(id, onEnd);
      if (known && finished(known)) settled(known);
    }
    // Keep fast transfers out of the way. Slow or blocked work opens the drawer.
    setTimeout(() => {
      const item = useJobs.getState().items.find((x) => x.job_id === id);
      const s = useWorkspace.getState();
      if (item && !finished(item) && !s.drawer && !s.settings) s.patch({ drawer: 'transfers' });
    }, 650);
    return id;
  } catch (e) {
    toast.error(describeError(e), 'Could not start task');
    return null;
  } finally {
    if (onEnd && --registering === 0) early.clear();
  }
}
export function jobAction(
  command: 'job_cancel' | 'job_pause' | 'job_clear',
  jobId?: number,
  paused?: boolean,
) {
  void invoke(command, { jobId, paused }).catch((e) => toast.error(describeError(e)));
}
