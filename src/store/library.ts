import { create } from 'zustand';
import { useEffect } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { describeError, native } from '../lib/ipc';
import { locationName, same, type VfsUri } from '../lib/vfsUri';
import { useWorkspace } from './panesStore';
import { toast } from './feedback';

export type Favorite = { id: number; label: string; uri: VfsUri };
type Saved = { name: string; layout: string; id: number };
type Library = { favorites: Favorite[]; workspaces: Saved[] };
type Edit =
  | { kind: 'save'; name: string; layout: string }
  | { kind: 'forget' | 'unpin'; id: number }
  | { kind: 'pin'; uri: VfsUri; label: string }
  | { kind: 'label'; id: number; label: string }
  | { kind: 'reorder'; id: number; before: number | null };
type State = Library & { dialog: 'save' | Favorite | null };
export const useLibrary = create<State>(() => ({ favorites: [], workspaces: [], dialog: null }));
let serial = 0;
export async function loadLibrary() {
  const nonce = ++serial;
  const data = await invoke<Library>('library_load');
  if (nonce === serial) useLibrary.setState(data);
}
export function useLibraryEvents() {
  useEffect(() => {
    if (!native()) return;
    const load = () =>
      void loadLibrary().catch((e) => toast.error(describeError(e), 'Could not load favorites'));
    const stop = listen('library:changed', load).catch(() => () => {});
    load();
    return () => {
      serial++;
      void stop.then((f) => f());
    };
  }, []);
}
export async function saveLibrary(change: Edit) {
  await invoke('library_edit', { change });
  await loadLibrary();
}
export const editLibrary = (change: Edit) =>
  saveLibrary(change).catch((e) => {
    toast.error(describeError(e));
  });
export const favorite = (uri: VfsUri) =>
  useLibrary.getState().favorites.find((f) => same(f.uri, uri));
export function togglePin(uri: VfsUri) {
  const found = favorite(uri);
  return editLibrary(
    found
      ? { kind: 'unpin', id: found.id }
      : { kind: 'pin', uri, label: locationName(uri, useWorkspace.getState().places) },
  );
}
