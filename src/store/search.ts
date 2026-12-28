import { useEffect } from 'react';
import { Channel, invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { create } from 'zustand';
import { getSetting, setSetting } from '../lib/appSettings';
import { native, describeError } from '../lib/ipc';
import { type VfsUri } from '../lib/vfsUri';
import { toast } from './feedback';
import { useUI } from './uiStore';

export type Source = {
  id: number;
  generation: number;
  revision: number;
  uri: VfsUri;
  label: string;
  count: number;
  ignore: string[];
  content: boolean;
  scanning: boolean;
  watching: boolean;
  last_scan: number | null;
  error: string | null;
};
type Identity = Pick<Source, 'id' | 'generation'>;
export const identity = ({ id, generation }: Identity) => ({ id, generation });
export type Hit = {
  uri: VfsUri;
  name: string;
  size: number | null;
  is_dir: boolean;
  modified_ms: number | null;
  score: number;
};
export const choosePath = (folder = true) => invoke<VfsUri | null>('select_path', { folder });
export const useIndex = create<{
  sources: Source[];
  retired: Record<number, number>;
  ready: boolean;
  dismissed: boolean;
  dialog: boolean;
  scope: VfsUri | null;
}>(() => ({
  sources: [],
  retired: {},
  ready: false,
  dismissed: false,
  dialog: false,
  scope: null,
}));
// A status can be delivered by both a job channel and a window event.
// A slow initial snapshot must not overwrite a newer event or removal.
function merge(state: ReturnType<typeof useIndex.getState>, incoming: Source[]) {
  const byId = new Map(state.sources.map((s) => [s.id, s]));
  let changed = false;
  for (const info of incoming) {
    if ((state.retired[info.id] ?? -1) >= info.generation) continue;
    const prior = byId.get(info.id);
    if (
      prior &&
      (prior.generation > info.generation ||
        (prior.generation === info.generation && prior.revision >= info.revision))
    )
      continue;
    byId.set(info.id, info);
    changed = true;
  }
  return changed ? [...byId.values()].sort((a, b) => a.id - b.id) : state.sources;
}
function update(info: Source) {
  useIndex.setState((state) => {
    const sources = merge(state, [info]);
    return sources === state.sources ? state : { sources };
  });
}
export function useIndexEvents() {
  useEffect(() => {
    if (!native()) return;
    let closed = false;
    const handles = [
      listen<Source>('index:status', (e) => {
        if (!closed) update(e.payload);
      }),
      listen<Identity>('index:removed', ({ payload: { id, generation } }) => {
        if (closed) return;
        useIndex.setState((state) => {
          if ((state.retired[id] ?? -1) >= generation) return state;
          return {
            retired: { ...state.retired, [id]: generation },
            sources: state.sources.filter(
              (source) => source.id !== id || source.generation > generation,
            ),
          };
        });
      }),
    ];
    void Promise.all(handles)
      .then(() => invoke<Source[]>('index_status'))
      .then((sources) => {
        if (!closed)
          useIndex.setState((state) => ({
            sources: merge(state, sources),
            ready: true,
            dismissed: getSetting('indexPromptDismissed', false),
          }));
      })
      .catch((e) => {
        if (!closed) toast.error(describeError(e), 'Index unavailable');
      });
    return () => {
      closed = true;
      handles.forEach((handle) => void handle.then((f) => f()).catch(() => {}));
    };
  }, []);
}
export function dismissIndex() {
  useIndex.setState({ dismissed: true });
  setSetting('indexPromptDismissed', true);
}
export function indexFolders() {
  useIndex.setState({ dialog: true });
}
export function search(scope: VfsUri | null = null) {
  useIndex.setState({ scope });
  useUI.getState().show('locations');
}
export async function startIndex(
  uri: VfsUri,
  ignore: string[] = [],
  content = false,
  previous?: Identity,
) {
  const onProgress = new Channel<Source>();
  onProgress.onmessage = update;
  await invoke('index_trigger', {
    options: { uri, ignore, content, ...(previous ? { previous: identity(previous) } : {}) },
    onProgress,
  });
}
