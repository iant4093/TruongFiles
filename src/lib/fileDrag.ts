import { useEffect, useRef, type MouseEvent } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { getCurrentWebview } from '@tauri-apps/api/webview';
import { native, describeError } from './ipc';
import { parseAddress, type VfsUri } from './vfsUri';
import { type FileEntry } from './files';
import { type Table, selected, useBrowser, pick } from '../store/browser';
import { useWorkspace } from '../store/panesStore';
import { pasteFiles, localLike } from '../store/fileActions';
import { toast } from '../store/feedback';

export function useDragSelection(table: Table) {
  const start = useRef<{ x: number; y: number; index: number; multiple: boolean } | null>(null);
  return {
    down(e: MouseEvent, index: number, file: FileEntry) {
      start.current = null;
      if (e.button !== 0) return false;
      const multiple =
        table.selection.names.size > 1 &&
        table.selection.names.has(file.name) &&
        !e.ctrlKey &&
        !e.metaKey &&
        !e.shiftKey;
      start.current = { x: e.clientX, y: e.clientY, index, multiple };
      return multiple;
    },
    up() {
      const pending = start.current;
      start.current = null;
      if (pending?.multiple) table.setSelection(pick(table.items, table.selection, pending.index));
    },
    move(e: MouseEvent) {
      const point = start.current;
      if (!point || !(e.buttons & 1) || Math.hypot(e.clientX - point.x, e.clientY - point.y) < 6)
        return;
      start.current = null;
      const files = selected(table);
      const sources = files.map((f) => f.uri);
      if (!sources.length) return;
      if (!sources.every(localLike)) {
        virtualDrag(
          sources,
          e,
          files.some((file) => !!file.encrypted),
        );
        return;
      }
      void invoke('system_drag', { sources }).catch((err) =>
        toast.error(describeError(err), 'Could not start drag'),
      );
    },
  };
}

// Virtual entries do not have an OS file path. Keep their drag inside this
// window and hand the same typed URIs to the normal conflict/transfer flow.
function virtualDrag(sources: VfsUri[], first: MouseEvent, encrypted: boolean) {
  const badge = document.createElement('div');
  badge.className = 'virtual-drag';
  document.body.appendChild(badge);
  let marked: HTMLElement | undefined;
  function clear() {
    marked?.removeAttribute('data-drop');
    marked = undefined;
  }
  function cancel() {
    clear();
    badge.remove();
    window.removeEventListener('mousemove', over, true);
    window.removeEventListener('mouseup', drop, true);
    window.removeEventListener('blur', cancel);
    window.removeEventListener('keydown', key, true);
  }
  function key(e: KeyboardEvent) {
    if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      cancel();
    }
  }
  function over(e: globalThis.MouseEvent) {
    if (!(e.buttons & 1)) {
      cancel();
      return;
    }
    clear();
    const target = dropTarget(e.clientX, e.clientY, 1);
    if (target) {
      marked = target.node;
      marked.dataset.drop = 'true';
    }
    badge.style.transform = `translate(${Math.min(e.clientX + 13, window.innerWidth - 142)}px,${Math.min(e.clientY + 12, window.innerHeight - 36)}px)`;
    const verb = sources[0].scheme === 'archive' ? 'Extract' : 'Copy';
    badge.textContent = verb + ' ' + sources.length + (sources.length === 1 ? ' item' : ' items');
    badge.classList.toggle('valid', Boolean(target));
  }
  function drop(e: globalThis.MouseEvent) {
    const target = dropTarget(e.clientX, e.clientY, 1);
    cancel();
    if (target) void pasteFiles(target.uri, { sources, mode: 'copy', encrypted });
  }
  window.addEventListener('mousemove', over, true);
  window.addEventListener('mouseup', drop, true);
  window.addEventListener('blur', cancel);
  window.addEventListener('keydown', key, true);
  over(first.nativeEvent);
}

function dropTarget(x: number, y: number, scale = window.devicePixelRatio) {
  if (document.querySelector('[role="dialog"],[role="alertdialog"]')) return;
  const element = document.elementFromPoint(x / scale, y / scale);
  const tab = element?.closest<HTMLElement>('[data-tab]');
  if (tab) {
    const side =
      tab.closest<HTMLElement>('[data-tab-strip]')?.dataset.tabStrip === 'right' ? 'right' : 'left';
    const pane = useWorkspace.getState()[side];
    const uri = pane?.tabs.find((t) => t.id === Number(tab.dataset.tab))?.uri;
    if (uri && uri.scheme !== 'place' && uri.scheme !== 'archive') return { node: tab, uri };
    return;
  }
  const path = element?.closest<HTMLElement>('[data-location]');
  if (path?.dataset.location) {
    const uri = parseAddress(path.dataset.location, useWorkspace.getState().places);
    if (uri && uri.scheme !== 'place' && uri.scheme !== 'archive') return { node: path, uri };
  }
  const folder = element?.closest<HTMLElement>('[data-directory]');
  if (!folder) return;
  const table = useBrowser.getState()[folder.dataset.directory === 'right' ? 'right' : 'left'];
  if (!table || table.uri.scheme === 'archive') return;
  const node = element?.closest<HTMLElement>('[data-file]');
  const row = node && table.items[Number(node.dataset.file)];
  if (node && row?.is_dir) return { node, uri: row.uri };
  return { node: folder, uri: table.uri };
}

export function useFileDrops() {
  useEffect(() => {
    if (!native()) return;
    let highlight: HTMLElement | undefined;
    const reset = () => {
      highlight?.removeAttribute('data-drop');
      highlight = undefined;
    };
    let shift = false;
    const leave = () => {
      shift = false;
      reset();
    };
    const modifiers = (e: KeyboardEvent) => {
      shift = e.shiftKey;
    };
    window.addEventListener('blur', leave);
    window.addEventListener('keydown', modifiers);
    window.addEventListener('keyup', modifiers);
    const stop = getCurrentWebview()
      .onDragDropEvent(({ payload }) => {
        if (payload.type === 'leave') return leave();
        reset();
        const move = shift;
        if (payload.type === 'drop') shift = false;
        const target = dropTarget(payload.position.x, payload.position.y);
        if (!target) return;
        if (payload.type !== 'drop') {
          highlight = target.node;
          highlight.dataset.drop = 'true';
          return;
        }
        const sources: VfsUri[] = payload.paths.map((path) => ({ scheme: 'local', path }));
        void pasteFiles(target.uri, { sources, mode: move ? 'move' : 'copy' });
      })
      .catch(() => () => {});
    return () => {
      reset();
      window.removeEventListener('blur', leave);
      window.removeEventListener('keydown', modifiers);
      window.removeEventListener('keyup', modifiers);
      void stop.then((fn) => fn());
    };
  }, []);
}
