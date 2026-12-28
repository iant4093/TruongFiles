import { type DirectoryPage, unpackPage } from './directoryPage';
import { mediaFile, openPreview } from '../store/preview';
import { downloadFiles } from '../store/cloud';
import { editFile } from '../store/editorStore';
import { passwordRequired, rejectPassword } from '../store/archiveAccess';
import { archivePassword, extractSelected } from '../store/archive';
import { Channel, invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { confirmAction, toast } from '../store/feedback';
import { describeError, native } from './ipc';
import { type VfsUri } from './vfsUri';
import { type Side, useWorkspace } from '../store/panesStore';

export interface FileEntry {
  uri: VfsUri;
  name: string;
  is_dir: boolean;
  is_archive: boolean;
  is_symlink: boolean;
  size: number | null;
  modified_ms: number | null;
  mime_hint: string | null;
  hidden: boolean;
  readonly: boolean;
  online_only: boolean;
  encrypted?: boolean;
}
export type Volume = { name: string; uri: VfsUri; total: number; free: number; removable: boolean };
export type Listing = { count: number; skipped: number; ambiguous?: number; watching: boolean };
export type Sort = 'name' | 'size' | 'modified_ms' | 'type';
export type View = 'details' | 'list' | 'small' | 'medium' | 'large' | 'extra' | 'gallery';
export interface Display {
  sort: Sort;
  desc: boolean;
  view: View;
  hidden: boolean;
  filter: string;
  foldersFirst: boolean;
}
export const defaults: Display = {
  sort: 'name',
  desc: false,
  view: 'details',
  hidden: false,
  filter: '',
  foldersFirst: true,
};
export { extension, fileType, sortFiles } from './ordering';
export const getVolumes = () => invoke<Volume[]>('system_volumes');
export const stat = (uri: VfsUri) =>
  invoke<FileEntry>('vfs_stat', {
    uri,
    ...(uri.scheme === 'archive' ? { password: archivePassword(uri) } : {}),
  });
let nonce = Date.now() * 1000;
export function listFiles(
  side: Side,
  uri: VfsUri,
  receive: (all: FileEntry[], info?: Listing) => void,
  fail: (error: string, locked?: boolean) => void,
  changed: () => void,
) {
  if (!native()) {
    fail('Open the desktop app to browse files.');
    return () => {};
  }
  const request = ++nonce;
  let cancelled = false;
  const entries: FileEntry[] = [];
  const onBatch = new Channel<DirectoryPage>();
  const stop = listen<number>('vfs:dir_changed', (event) => {
    if (!cancelled && event.payload === request) changed();
  }).catch(() => () => {});
  let report: Listing | undefined;
  let settled = false;
  // A command can resolve before the last large IPC batch is deserialized.
  const finish = () => {
    if (!cancelled && !settled && report && report.count === entries.length) {
      settled = true;
      receive(entries, report);
    }
  };
  onBatch.onmessage = (page) => {
    if (cancelled || settled) return;
    const items = unpackPage(page);
    if (entries.length === 0) receive(items);
    entries.push(...items);
    finish();
  };
  const password = uri.scheme === 'archive' ? archivePassword(uri) : null;
  void invoke<Listing>('vfs_list_dir', {
    uri,
    side,
    request,
    onBatch,
    password,
  })
    .then((info) => {
      report = info;
      finish();
    })
    .catch((e) => {
      settled = true;
      if (cancelled) return;
      if (uri.scheme === 'archive' && passwordRequired(e)) {
        rejectPassword(uri, password);
        fail(describeError(e), true);
      } else fail(describeError(e));
    });
  return () => {
    cancelled = true;
    void stop.then((f) => f());
    void invoke('vfs_unwatch', { side, request }).catch(() => {});
  };
}

export async function openDefault(uri: VfsUri, name: string) {
  try {
    await invoke('system_open', { uri, confirmed: false });
  } catch (e) {
    if (e && typeof e === 'object' && 'code' in e && e.code === 'permission_denied') {
      if (await confirmAction(`Open “${name}”?`, 'Open', describeError(e), 'primary')) {
        try {
          await invoke('system_open', { uri, confirmed: true });
        } catch (err) {
          toast.error(describeError(err), 'Could not open file');
        }
      }
    } else toast.error(describeError(e), 'Could not open file');
  }
}
export function openEntry(side: Side, item: FileEntry, newTab = false) {
  const s = useWorkspace.getState();
  if (item.is_dir) {
    if (newTab) s.open(side, item.uri);
    else s.navigate(side, item.uri);
    return;
  }
  if ((item.uri.scheme === 'cloud' || item.uri.scheme === 'archive') && mediaFile(item)) {
    openPreview(side, item);
    return;
  }
  if (item.uri.scheme === 'archive') {
    extractSelected([item]);
    return;
  }
  if (item.uri.scheme === 'cloud') {
    if (
      item.mime_hint?.startsWith('text/') ||
      /\.(txt|md|ini|toml|json|csv|log|ts|js|tsx|jsx|yaml|yml|py|html|xml|css|rs|sql|sh|ps1|conf)$/i.test(
        item.name,
      )
    )
      void editFile(side, item.uri);
    else void downloadFiles([item.uri]);
    return;
  }
  if (item.is_archive) {
    const archive: VfsUri = { scheme: 'archive', outer: item.uri, inner_path: '' };
    if (newTab) s.open(side, archive);
    else s.navigate(side, archive);
    return;
  }
  void openDefault(item.uri, item.name);
}
