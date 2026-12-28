import { Channel, invoke } from '@tauri-apps/api/core';
import { create } from 'zustand';
import type { Side } from './panesStore';
import { useWorkspace } from './panesStore';
import { useBrowser } from './browser';
import { activateEditor } from './editorStore';
import type { VfsUri } from '../lib/vfsUri';
import { describeError } from '../lib/ipc';
import type { FileEntry } from '../lib/files';

export type Totals = { bytes: number; files: number; folders: number };
export type Usage = Totals & {
  name: string;
  uri: VfsUri;
  is_dir: boolean;
  modified_ms?: number | null;
};
export type Breakdown = {
  rows: Usage[];
  totals: Totals;
  indexed_ms: number | null;
  skipped: number;
};
type Progress = { bytes: number; entries: number; skipped: number };
type Request = { side: Side; path: VfsUri[]; fresh: boolean; id: number };
type Dialog = {
  request: Request | null;
  data: Breakdown | null;
  progress: Progress | null;
  error: string;
};
export const useStorage = create<Dialog>(() => ({
  request: null,
  data: null,
  progress: null,
  error: '',
}));
let sequence = Date.now() * 1000;
export const nextStorageId = () => ++sequence;
function start(side: Side, path: VfsUri[], fresh: boolean) {
  const previous = useStorage.getState().request;
  if (previous) void invoke('storage_cancel', { request: previous.id }).catch(() => {});
  const id = nextStorageId();
  useStorage.setState({
    request: { side, path, fresh, id },
    progress: null,
    data: null,
    error: '',
  });
  const onProgress = new Channel<Progress>();
  const live = () => useStorage.getState().request?.id === id;
  onProgress.onmessage = (progress) => {
    if (live()) useStorage.setState({ progress });
  };
  void invoke<Breakdown>('storage_analyze', {
    uri: path[path.length - 1],
    request: id,
    fresh,
    onProgress,
  })
    .then((data) => {
      if (live()) useStorage.setState({ data });
    })
    .catch((e) => {
      if (live()) useStorage.setState({ error: describeError(e) });
    });
}
export function analyzeStorage(side: Side, uri: VfsUri) {
  start(side, [uri], false);
}
export function freshStorage() {
  const { request } = useStorage.getState();
  if (request) start(request.side, request.path, true);
}
export function drillStorage(item: Usage) {
  const { request } = useStorage.getState();
  if (!request) return;
  if (!item.is_dir) {
    revealStorage(item);
    return;
  }
  start(request.side, [...request.path, item.uri], request.fresh);
}
export function storageLevel(i: number) {
  const { request } = useStorage.getState();
  if (request && i >= 0 && i < request.path.length - 1)
    start(request.side, request.path.slice(0, i + 1), request.fresh);
}
export function closeStorage() {
  const last = useStorage.getState().request;
  useStorage.setState(useStorage.getInitialState());
  if (last) void invoke('storage_cancel', { request: last.id }).catch(() => {});
}
export function revealStorage(item?: Usage) {
  const { request } = useStorage.getState();
  if (!request) return;
  const { side, path } = request;
  const uri = path[path.length - 1];
  closeStorage();
  activateEditor(side, null);
  if (item) useBrowser.setState({ reveal: { side, uri, name: item.name } });
  useWorkspace.getState().navigate(side, uri);
}
export function usageFile(item: Usage): FileEntry {
  return {
    name: item.name,
    uri: item.uri,
    is_dir: item.is_dir,
    is_archive: false,
    is_symlink: false,
    size: item.is_dir ? null : item.bytes,
    modified_ms: item.modified_ms ?? null,
    mime_hint: null,
    hidden: item.name.startsWith('.'),
    readonly: false,
    online_only: false,
  };
}
