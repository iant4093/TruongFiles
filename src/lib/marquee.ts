import { nameAt } from './selection';
import { useLayoutEffect, useRef, type MouseEvent } from 'react';
import { cleared, type Selection, type Table } from '../store/browser';
import type { FileEntry, View } from './files';

export const viewSteps: View[] = ['details', 'list', 'small', 'medium', 'large', 'extra'];
// Some Windows input methods provide a shifted symbol with no physical code.
export function shortcutView({ code, key }: Pick<KeyboardEvent, 'key' | 'code'>) {
  const match = /^(?:Digit|Numpad)([1-6])$/.exec(code);
  const n = match
    ? Number(match[1])
    : /^[1-6]$/.test(key)
      ? Number(key)
      : ['!', '@', '#', '$', '%', '^'].indexOf(key) + 1;
  return n ? viewSteps[6 - n] : undefined;
}
export function stepView(view: View, larger: boolean) {
  const current = view === 'gallery' ? 4 : viewSteps.indexOf(view);
  return viewSteps[Math.max(0, Math.min(viewSteps.length - 1, current + (larger ? 1 : -1)))];
}
type Rect = { left: number; right: number; top: number; bottom: number };
export function selectBox(
  items: FileEntry[],
  base: Selection,
  columns: number,
  rowHeight: number,
  width: number,
  rect: Rect,
) {
  const start = Math.max(0, Math.floor(rect.top / rowHeight));
  const last = Math.min(Math.ceil(items.length / columns) - 1, Math.floor(rect.bottom / rowHeight));
  const cell = width / columns;
  const firstCol = Math.max(0, Math.floor(rect.left / cell));
  const lastCol = Math.min(columns - 1, Math.floor(rect.right / cell));
  const names = new Set(base.names);
  let anchor = base.anchor;
  let active = base.active;
  for (let r = start; r <= last; r++) {
    for (let c = firstCol; c <= lastCol; c++) {
      const index = r * columns + c;
      const name = names.size < 256 ? nameAt(items, index) : items[index]?.name;
      if (!name) continue;
      if (names.delete(name)) continue;
      names.add(name);
      anchor ??= name;
      active = name;
    }
  }
  if (!names.size) return cleared();
  if (!active || !names.has(active)) active = names.values().next().value ?? null;
  if (!anchor || !names.has(anchor)) anchor = active;
  return { names, active, anchor };
}

// Calculate intersections from the virtual layout. Most selected rows may
// have no DOM node. The start point remains in content coordinates on scroll.
export function useMarquee(table: Table, columns: number, rowHeight: number) {
  const stop = useRef<(() => void) | null>(null);
  useLayoutEffect(
    () => () => {
      stop.current?.();
    },
    [table.items, columns, rowHeight],
  );
  return (e: MouseEvent<HTMLDivElement>) => {
    const owner = e.currentTarget;
    const origin = e.target;
    if (
      !(origin instanceof Element) ||
      origin.closest('[data-file],button,input,select,a,textarea')
    )
      return;
    if (e.button !== 0 && e.button !== 2) return;
    const bounds = owner.getBoundingClientRect();
    if (owner.clientWidth && e.clientX - bounds.left > owner.clientWidth) return;
    const base = e.ctrlKey || e.metaKey || e.shiftKey ? table.selection : cleared();
    const surface = owner.querySelector<HTMLElement>('[data-file-surface]');
    owner.focus({ preventScroll: true });
    if (e.button === 2 || !surface || !table.items.length) {
      table.setSelection(base);
      return;
    }
    e.preventDefault();
    stop.current?.();
    table.setSelection(base);
    const start = surface.getBoundingClientRect();
    const x = e.clientX - start.left;
    const y = e.clientY - start.top;
    let clientX = e.clientX;
    let clientY = e.clientY;
    const selection = document.createElement('div');
    selection.className = 'file-marquee';
    selection.setAttribute('aria-hidden', 'true');
    let frame = 0;
    let drawn = false;
    let previous = '';
    function end() {
      cancelAnimationFrame(frame);
      selection.remove();
      window.removeEventListener('mousemove', move, true);
      window.removeEventListener('mouseup', up, true);
      window.removeEventListener('blur', end);
      window.removeEventListener('keydown', key, true);
      stop.current = null;
    }
    function key(key: KeyboardEvent) {
      if (key.key === 'Escape') {
        key.stopPropagation();
        key.preventDefault();
        end();
        table.setSelection(table.selection);
      }
    }
    function update() {
      frame = 0;
      if (!surface || !owner.isConnected) {
        end();
        return;
      }
      const viewport = owner.getBoundingClientRect();
      const speed =
        clientY < viewport.top + 20
          ? Math.max(-32, (clientY - viewport.top - 20) * 0.45)
          : clientY > viewport.bottom - 20
            ? Math.min(32, (clientY - viewport.bottom + 20) * 0.45)
            : 0;
      const topBefore = owner.scrollTop;
      if (speed) owner.scrollTop += speed;
      const content = surface.getBoundingClientRect();
      const dx = clientX - content.left,
        dy = clientY - content.top;
      if (!drawn) {
        if (Math.hypot(dx - x, dy - y) < 4) return;
        drawn = true;
        surface.appendChild(selection);
      }
      const rect = {
        left: Math.min(x, dx),
        top: Math.min(y, dy),
        right: Math.max(x, dx),
        bottom: Math.max(y, dy),
      };
      const left = Math.max(0, rect.left);
      const top = Math.max(0, rect.top);
      selection.style.cssText = `left:${left}px;top:${top}px;width:${Math.max(0, Math.min(content.width, rect.right) - left)}px;height:${Math.max(0, Math.min(content.height, rect.bottom) - top)}px`;
      const cells = [
        Math.floor(rect.top / rowHeight),
        Math.floor(rect.bottom / rowHeight),
        Math.floor((rect.left * columns) / content.width),
        Math.floor((rect.right * columns) / content.width),
      ].join('/');
      if (cells !== previous && content.width > 0) {
        previous = cells;
        table.setSelection(selectBox(table.items, base, columns, rowHeight, content.width, rect));
      }
      if (owner.scrollTop !== topBefore) frame = requestAnimationFrame(update);
    }
    function up(event: globalThis.MouseEvent) {
      if (frame) {
        cancelAnimationFrame(frame);
        clientX = event.clientX;
        clientY = event.clientY;
        update();
      }
      end();
    }
    function move(event: globalThis.MouseEvent) {
      if (!(event.buttons & 1)) {
        end();
        return;
      }
      clientX = event.clientX;
      clientY = event.clientY;
      if (!frame) frame = requestAnimationFrame(update);
    }
    stop.current = end;
    window.addEventListener('mousemove', move, true);
    window.addEventListener('mouseup', up, true);
    window.addEventListener('blur', end);
    window.addEventListener('keydown', key, true);
  };
}
