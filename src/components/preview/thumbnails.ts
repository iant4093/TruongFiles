import { invoke } from '@tauri-apps/api/core';
import { useFolderOptions } from '../../store/folderOptions';
import { previewId } from '../../store/preview';

type Present = (blob: Blob) => void;
type Version = readonly [size: number | null, modified: number | null];
type Task = {
  key: string;
  path: string;
  version: Version;
  edge: number;
  subscribers: Set<Present>;
  delay?: ReturnType<typeof setTimeout>;
  request?: number;
};

const pending = new Map<string, Task>();
const waiting = new Set<Task>();
const cache = new Map<string, Blob>();
const unsupported = new Map<string, number>();
let memory = 0;
let running = 0;

function retire(task: Task) {
  clearTimeout(task.delay);
  waiting.delete(task);
  if (pending.get(task.key) === task) pending.delete(task.key);
  task.subscribers.clear();
  if (task.request !== undefined) {
    void invoke('preview_cancel', { request: task.request }).catch(() => {});
    task.request = undefined;
  }
}

function clear() {
  for (const task of pending.values()) retire(task);
  cache.clear();
  unsupported.clear();
  memory = 0;
}

const unsubscribe = useFolderOptions.subscribe((next, previous) => {
  if (!next.thumbnails && previous.thumbnails) clear();
});
if (import.meta.hot)
  import.meta.hot.dispose(() => {
    unsubscribe();
    clear();
  });

function remember(key: string, blob: Blob) {
  cache.set(key, blob);
  memory += blob.size;
  while (memory > 24 * 1024 * 1024 || cache.size > 256) {
    const first = cache.entries().next().value;
    if (!first) break;
    cache.delete(first[0]);
    memory -= first[1].size;
  }
}

async function run(task: Task) {
  task.request = previewId();
  try {
    const data = await invoke<ArrayBuffer>('preview_thumbnail', {
      uri: { scheme: 'local', path: task.path },
      edge: task.edge,
      version: task.version,
      request: task.request,
    });
    if (pending.get(task.key) !== task) return;
    const blob = new Blob([data], {
      type: new Uint8Array(data)[0] === 137 ? 'image/png' : 'image/webp',
    });
    remember(task.key, blob);
    for (const show of task.subscribers) show(blob);
  } catch (e) {
    // Briefly suppress repeated expensive decoder errors when scrolling
    // back and forth. Cancellations and transient I/O errors can retry.
    if (
      pending.get(task.key) === task &&
      e &&
      typeof e === 'object' &&
      'code' in e &&
      e.code === 'unsupported'
    ) {
      unsupported.set(task.key, Date.now() + 30_000);
      if (unsupported.size > 256) {
        const first = unsupported.keys().next();
        if (!first.done) unsupported.delete(first.value);
      }
    }
  } finally {
    task.request = undefined;
    retire(task);
  }
}
function pump() {
  while (running < 2 && waiting.size) {
    const task = waiting.values().next().value;
    if (!task) break;
    waiting.delete(task);
    running++;
    void run(task).finally(() => {
      running--;
      pump();
    });
  }
}

// The same photo can be visible in both panes. Keep its decoder alive
// until the final subscriber leaves. Cache hits bypass the decoder queue.
export function requestThumbnail(path: string, version: Version, edge: 224 | 448, show: Present) {
  if (!useFolderOptions.getState().thumbnails) return;
  const revision = JSON.stringify([path, ...version]);
  const key = revision + ':' + edge;
  const candidates = edge === 224 ? [key, revision + ':448'] : [key];
  for (const candidate of candidates) {
    const found = cache.get(candidate);
    if (found) {
      cache.delete(candidate);
      cache.set(candidate, found);
      // Return cleanup before delivering, even if the component remounts in strict mode.
      let active = true;
      queueMicrotask(() => {
        if (active && useFolderOptions.getState().thumbnails && cache.get(candidate) === found)
          show(found);
      });
      return () => {
        active = false;
      };
    }
  }
  const blocked = unsupported.get(key);
  if (blocked && blocked > Date.now()) return;
  unsupported.delete(key);

  const existing = pending.get(key) ?? (edge === 224 ? pending.get(revision + ':448') : undefined);
  const task: Task = existing ?? { key, path, version, edge, subscribers: new Set() };
  task.subscribers.add(show);
  if (!existing) {
    pending.set(key, task);
    task.delay = setTimeout(() => {
      if (pending.get(key) !== task) return;
      waiting.add(task);
      pump();
    }, 65);
  }
  return () => {
    task.subscribers.delete(show);
    if (!task.subscribers.size) retire(task);
  };
}
