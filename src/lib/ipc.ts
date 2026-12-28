import { invoke } from '@tauri-apps/api/core';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { defaultPlaces, type Places } from './vfsUri';

export const native = () => typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;

interface Bootstrap {
  layout: string;
  places: Places;
  updates: boolean;
}

export async function bootstrap(): Promise<Bootstrap> {
  if (native()) return invoke<Bootstrap>('workspace_bootstrap');
  return {
    layout: sessionStorage.getItem('workspace') ?? '{}',
    places: defaultPlaces,
    updates: false,
  };
}

export async function saveWorkspace(layout: string) {
  if (native()) return invoke<void>('save_workspace', { layout });
  sessionStorage.setItem('workspace', layout);
}

export async function newWindow() {
  if (native()) return invoke<void>('new_window');
  window.open(window.location.pathname, '_blank', 'noopener');
}

export async function closeWindow() {
  if (native()) return getCurrentWindow().close();
  window.close();
}

export function setTitle(title: string) {
  document.title = title;
  if (native())
    void getCurrentWindow()
      .setTitle(title)
      .catch(() => {});
}

export const checkUpdate = async () => {
  const status = await invoke<{ available: boolean; version: string | null }>('check_update_feed');
  return status.available ? status.version : null;
};

export function describeError(err: unknown) {
  if (typeof err === 'object' && err && 'message' in err) return String(err.message);
  return String(err);
}
