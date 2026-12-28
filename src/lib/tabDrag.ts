import type { PointerEvent as ReactPointerEvent } from 'react';
import { type Side, useWorkspace } from '../store/panesStore';

function insertion(x: number, y: number, scroll: boolean) {
  const strip = document.elementFromPoint(x, y)?.closest<HTMLElement>('[data-tab-strip]');
  const side = strip?.dataset.tabStrip;
  const track = strip?.querySelector<HTMLElement>('.tab-track');
  if (!track || (side !== 'left' && side !== 'right')) return;
  if (scroll && track.scrollWidth > track.clientWidth) {
    const bounds = track.getBoundingClientRect();
    if (x < bounds.left + 18) track.scrollLeft -= 14;
    else if (x > bounds.right - 18) track.scrollLeft += 14;
  }
  const tabs = Array.from(track.querySelectorAll<HTMLElement>('[data-tab]'));
  const next = tabs.find((tab) => {
    const rect = tab.getBoundingClientRect();
    return x < rect.left + rect.width / 2;
  });
  const mark = next ?? tabs.at(-1);
  if (!mark) return;
  return {
    side: side as Side,
    before: next ? Number(next.dataset.tab) : undefined,
    mark,
  };
}

// Tauri handles native file drops. Keep folder tab reordering inside the workspace
// so it never advertises a filesystem drag to the operating system.
export function startTabDrag(event: ReactPointerEvent<HTMLButtonElement>, side: Side, id: number) {
  if (event.button !== 0 || event.isPrimary === false) return;
  const source = event.currentTarget;
  const { clientX: startX, clientY: startY, pointerId } = event;
  const controller = new AbortController();
  const options = { capture: true, signal: controller.signal };
  let dragging = false;
  let marker: HTMLElement | undefined;
  function unmark() {
    marker?.removeAttribute('data-insert');
    marker = undefined;
  }
  function reset() {
    unmark();
    source.removeAttribute('data-tab-dragging');
    controller.abort();
  }
  function move(e: PointerEvent) {
    if (e.pointerId !== pointerId) return;
    if (!(e.buttons & 1) || !source.isConnected) return reset();
    if (!dragging && Math.hypot(e.clientX - startX, e.clientY - startY) < 6) return;
    if (!dragging) {
      dragging = true;
      source.setPointerCapture?.(pointerId);
      source.dataset.tabDragging = 'true';
    }
    e.preventDefault();
    unmark();
    const entry = insertion(e.clientX, e.clientY, true);
    if (entry) {
      marker = entry.mark;
      marker.dataset.insert = entry.before == null ? 'after' : 'before';
    }
  }
  function release(e: PointerEvent) {
    if (e.pointerId !== pointerId) return;
    reset();
    if (!dragging) return;
    e.preventDefault();
    // Some WebViews dispatch a click on the captured button right after pointerup.
    const suppress = (click: MouseEvent) => {
      click.preventDefault();
      click.stopPropagation();
    };
    window.addEventListener('click', suppress, { capture: true, once: true });
    window.setTimeout(() => window.removeEventListener('click', suppress, true), 0);
    const entry = insertion(e.clientX, e.clientY, false);
    if (!entry || !source.isConnected) return;
    useWorkspace.getState().moveTab(side, id, entry.side, entry.before);
    requestAnimationFrame(() => document.getElementById(`tab-${id}`)?.focus());
  }
  window.addEventListener('pointermove', move, options);
  window.addEventListener('pointerup', release, options);
  window.addEventListener('pointercancel', reset, options);
  window.addEventListener('blur', reset, options);
  window.addEventListener(
    'keydown',
    (e) => {
      if (e.key !== 'Escape') return;
      e.preventDefault();
      e.stopPropagation();
      reset();
    },
    options,
  );
}
