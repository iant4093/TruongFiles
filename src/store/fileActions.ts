import { batchRename } from './batchRename';
import { archivePassword, askPassword } from './archiveAccess';
import { create } from 'zustand';
import { useEffect } from 'react';
import { listen } from '@tauri-apps/api/event';
import { invoke } from '@tauri-apps/api/core';
import { type FileEntry } from '../lib/files';
import { type Side, useWorkspace } from './panesStore';
import { address, onMac, same, type VfsUri } from '../lib/vfsUri';
import { describeError } from '../lib/ipc';
import { copyText } from '../lib/clipboard';
import { toast, confirmAction } from './feedback';
import { useBrowser, selected, type Table } from './browser';
import { enqueue } from './jobsStore';

export type Policy = 'skip' | 'auto_rename' | 'overwrite';
type ClipId = { sequence: number; revision?: string };
export type FileClip = {
  sources: VfsUri[];
  mode: 'copy' | 'move';
  encrypted?: boolean;
} & Partial<ClipId>;
export type ConflictItem = [
  kind: 'file' | 'folder' | 'link' | 'online' | 'archive' | 'read_only',
  size: number | null,
  modified: number | null,
];
export type ConflictRow = [
  name: string,
  incoming: ConflictItem | null,
  existing: ConflictItem | null,
];
export type Conflicts = {
  collisions: number;
  folders: number;
  duplicates: number;
  reviewed?: string[];
  details?: ConflictRow[];
};
type Paste = FileClip & Conflicts & { dest: VfsUri };
let nameSerial = 0;
export type Naming = {
  id?: number;
  kind: 'rename' | 'create' | 'mkdir';
  table: Table;
  side: Side;
  file?: FileEntry;
  initial: string;
};
interface ActionState {
  naming: Naming | null;
  paste: Paste | null;
  checking: VfsUri | null;
  properties: FileEntry | { files: FileEntry[]; folder: VfsUri } | null;
  hashOnOpen: boolean;
  cut: Set<string>;
  cutId: ClipId | null;
}
export const useActions = create<ActionState>(() => ({
  naming: null,
  paste: null,
  checking: null,
  properties: null,
  hashOnOpen: false,
  cut: new Set(),
  cutId: null,
}));
let clipRequest = 0;
function showCut(id: ClipId | null, sources: VfsUri[] = []) {
  ++clipRequest;
  useActions.setState({ cut: new Set(sources.map(asPath)), cutId: id });
}
const clearCut = () => showCut(null);

async function finishCut({ sequence, revision }: ClipId) {
  const cleared = await invoke<boolean>('system_clipboard_finish', {
    sequence,
    ...(revision && { revision }),
  });
  const current = useActions.getState().cutId;
  if (cleared && current?.sequence === sequence && current.revision === revision) clearCut();
}
export function cancelCut() {
  const id = useActions.getState().cutId;
  if (!id?.revision) return false;
  void finishCut(id).catch((e) => toast.error(describeError(e), 'Could not cancel cut'));
  return true;
}
const places = () => useWorkspace.getState().places;
export const asPath = (uri: VfsUri) => address(uri, places());
export const localLike = (uri: VfsUri) => uri.scheme === 'local' || uri.scheme === 'wsl';

export function useCutSelection() {
  useEffect(() => {
    let closed = false;
    function update() {
      const request = ++clipRequest;
      void invoke<(ClipId & FileClip) | null>('clipboard_cut')
        .then((data) => {
          if (closed || request !== clipRequest) return;
          if (data) showCut({ sequence: data.sequence, revision: data.revision }, data.sources);
          else clearCut();
        })
        .catch(() => {});
    }
    const stop = listen('clipboard:changed', update).catch(() => () => {});
    update();
    window.addEventListener('focus', update);
    return () => {
      closed = true;
      void stop.then((f) => f());
      window.removeEventListener('focus', update);
    };
  }, []);
}

export function startName(side: Side, table: Table, kind: Naming['kind'], file?: FileEntry) {
  if (table.uri.scheme === 'archive') return;
  if (kind === 'rename' && !file) return;
  const base = kind === 'mkdir' ? 'New folder' : 'New text document';
  const suffix = kind === 'mkdir' ? '' : '.txt';
  let initial = base + suffix;
  if (file) initial = file.name;
  else {
    const used = new Set(table.items.map((i) => i.name.toLowerCase()));
    for (let n = 2; used.has(initial.toLowerCase()); n++) initial = `${base} (${n})${suffix}`;
  }
  useActions.setState({ naming: { id: ++nameSerial, side, table, kind, file, initial } });
}
export async function applyName(n: Naming, name: string) {
  const { kind, file, table, side } = n;
  const op =
    kind === 'rename' ? { kind, name, source: file?.uri } : { kind, folder: table.uri, name };
  const item = await invoke<FileEntry>('vfs_mutate', { op });
  // A network rename can finish after another input has taken its place.
  const active = useActions.getState().naming;
  const ownsInput = active === n || (!active && n.id == null);
  if (active === n) useActions.setState({ naming: null });
  const browser = useBrowser.getState();
  const current = browser[side];
  if (ownsInput && current && same(table.uri, current.uri)) {
    current.setSelection({ names: new Set([item.name]), active: item.name, anchor: item.name });
    current.revealOnRefresh?.(item.name);
    if (useWorkspace.getState().focused === side && !document.querySelector('[aria-modal="true"]'))
      current.focus();
  }
  for (const pane of [browser.left, browser.right]) {
    if (pane && same(table.uri, pane.uri)) pane.refresh();
  }
}

export async function copyPaths(files: FileEntry[], relative = false) {
  const text = files.map((file) => (relative ? file.name : asPath(file.uri))).join('\n');
  if (!(await copyText(text))) toast.error('Could not copy the path.');
  else clearCut();
}

export async function clip(files: FileEntry[], cut: boolean) {
  if (!files.length) return;
  if (cut && files.some((file) => file.uri.scheme === 'archive')) {
    toast.info('Use Copy to extract archive entries.');
    return;
  }
  const sources = files.map((f) => f.uri);
  const data: FileClip = {
    sources,
    mode: cut ? 'move' : 'copy',
    ...(files.some((file) => file.encrypted) && { encrypted: true }),
  };
  try {
    const request = ++clipRequest;
    const id = await invoke<ClipId>('system_clipboard_write', { data });
    if (request === clipRequest) showCut(cut ? id : null, cut ? sources : []);
  } catch (e) {
    toast.error(describeError(e), 'Could not place files on the clipboard');
  }
}

// A clipboard read and a remote preflight can both finish after Escape.
// Retire the request before handing it to the job queue. Once queued, the
// normal job controls own cancellation.
let checkSerial = Date.now() * 1000;
export const nextConflictCheck = () => ++checkSerial;
let pendingPaste: { request: number; started: boolean } | null = null;

export function cancelPasteCheck() {
  const pending = pendingPaste;
  if (!pending) return false;
  pendingPaste = null;
  useActions.setState({ checking: null });
  if (pending.started)
    void invoke('transfer_cancel_check', { request: pending.request }).catch(() => {});
  return true;
}

export async function pasteFiles(dest: VfsUri, input?: FileClip) {
  if (dest.scheme === 'archive') {
    toast.info('Archives open read-only. Paste into a regular folder.');
    return;
  }
  if (pendingPaste || useActions.getState().paste) return;
  const pending = { request: nextConflictCheck(), started: false };
  pendingPaste = pending;
  const delay = setTimeout(() => {
    if (pendingPaste === pending) useActions.setState({ checking: dest });
  }, 350);
  function retire() {
    clearTimeout(delay);
    if (pendingPaste === pending) {
      pendingPaste = null;
      if (useActions.getState().checking) useActions.setState({ checking: null });
    }
  }
  try {
    const request = clipRequest;
    const data = input ?? (await invoke<FileClip | null>('system_clipboard_read'));
    if (pendingPaste !== pending) return;
    if (!data?.sources.length) {
      if (!input && request === clipRequest) clearCut();
      toast.info('Copy or cut some files first.');
      return;
    }
    pending.started = true;
    const conflicts = await invoke<Conflicts>('transfer_conflicts', {
      sources: data.sources,
      dest,
      request: pending.request,
    });
    if (pendingPaste !== pending) return;
    const paste = { ...data, ...conflicts, dest };
    retire();
    if (!paste.collisions) await transfer(paste, 'skip');
    else useActions.setState({ paste });
  } catch (e) {
    if (pendingPaste === pending) toast.error(describeError(e), 'Could not paste');
  } finally {
    retire();
  }
}

export async function transfer(paste: Paste, conflict: Policy) {
  const { sources, dest, mode, sequence } = paste;
  useActions.setState({ paste: null });
  const archive = sources[0]?.scheme === 'archive' ? sources[0] : null;
  let password = archive && archivePassword(archive);
  if (archive && paste.encrypted && !password) {
    password = await askPassword(archive);
    if (!password) return;
  }
  await enqueue(
    'job_transfer',
    {
      request: {
        sources,
        dest,
        mode,
        conflict,
        ...(conflict === 'overwrite' && paste.reviewed && { reviewed: paste.reviewed }),
        ...(archive && { password }),
      },
    },
    (result) => {
      if (result.status === 'done' && result.detail.includes('skipped')) toast.info(result.detail);
      if (mode === 'move' && result.status === 'done' && sequence != null) {
        void finishCut({ sequence, revision: paste.revision }).catch(() => {});
      }
    },
  );
}

export async function removeFiles(files: FileEntry[], permanent = false) {
  if (!files.length) return;
  if (files.some((file) => file.uri.scheme === 'archive')) return;
  // Freeze what was selected before waiting for confirmation. A refresh
  // can replace a file under the same name while the dialog is open.
  const sources = files.map((f) => f.uri);
  const reviewed = files.map((f) => [f.is_dir, f.is_symlink, f.size, f.modified_ms] as const);
  const example = sources.slice(0, 3).map(asPath);
  if (sources.length > example.length)
    example.push(`and ${(sources.length - example.length).toLocaleString()} more`);
  const label =
    files.length === 1 ? `“${files[0].name}”` : `${files.length.toLocaleString()} items`;
  const prompt = permanent ? `Permanently delete ${label}?` : `Move ${label} to the Trash?`;
  const warning = permanent
    ? (files.some((f) => f.is_dir && !f.is_symlink)
        ? 'This also removes everything inside the selected folders. '
        : '') + 'This action can’t be undone.'
    : sources[0].scheme === 'cloud'
      ? 'The provider’s recovery policy applies. Servers without a recycle bin use a .TruongFiles-Trash folder.'
      : 'Items go to the system Trash or Recycle Bin. Items that can’t be recycled stay in place.';
  if (
    !(await confirmAction(
      prompt,
      permanent ? 'Delete permanently' : 'Move to Trash',
      `${warning}\n\n${example.join('\n')}`,
    ))
  )
    return;
  await enqueue('job_delete', {
    sources,
    reviewed,
    permanent,
    confirmed: permanent,
  });
}
export async function undo() {
  try {
    const entry = await invoke<{ id: number; label: string } | null>('vfs_undo_info');
    if (!entry) {
      toast.info('No reversible file operations.');
      return;
    }
    if (!(await confirmAction('Undo file operation?', 'Undo', entry.label, 'primary'))) return;
    try {
      await invoke('vfs_undo', { id: entry.id, discard: false });
      useBrowser.getState().refresh();
      toast.success('Operation undone.');
    } catch (e) {
      if (
        await confirmAction(
          'Couldn’t undo this operation',
          'Dismiss history entry',
          describeError(e) +
            ' Dismiss this entry to reach earlier operations. Files won’t be modified.',
          'primary',
        )
      )
        await invoke('vfs_undo', { id: entry.id, discard: true });
    }
  } catch (e) {
    toast.error(describeError(e), 'Could not undo');
  }
}

export function showProperties(files: FileEntry[], folder: VfsUri) {
  if (!files.length) return;
  useActions.setState({
    properties: files.length === 1 ? files[0] : { files, folder },
    hashOnOpen: false,
  });
}

export function fileShortcut(e: KeyboardEvent, side: Side, table: Table, mod: boolean) {
  const key = e.key.toLowerCase();
  if (e.altKey && key !== 'enter') return false;
  const chosen = () => selected(table);
  const one = () => (table.selection.names.size === 1 ? chosen()[0] : undefined);
  if (mod && key === 'x') void clip(chosen(), true);
  else if (mod && key === 'c' && e.shiftKey) void copyPaths(chosen());
  else if (mod && key === 'c') void clip(chosen(), false);
  else if (mod && key === 'v') void pasteFiles(table.uri);
  else if (mod && key === 'z') void undo();
  else if (mod && key === 'n' && e.shiftKey) startName(side, table, 'mkdir');
  else if (key === 'f2' && table.selection.names.size > 1) batchRename(chosen());
  else if (key === 'f2') startName(side, table, 'rename', one());
  else if (key === 'delete' || (e.metaKey && key === 'backspace'))
    void removeFiles(chosen(), e.shiftKey);
  else if (
    ((e.altKey && key === 'enter') || (onMac && mod && key === 'i')) &&
    table.selection.names.size
  )
    showProperties(chosen(), table.uri);
  else return false;
  return true;
}
