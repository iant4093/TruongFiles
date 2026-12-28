import { useLayoutEffect, useRef, type PointerEvent } from 'react';

interface Props {
  label: string;
  value: number;
  min: number;
  max: number;
  reset: number;
  onChange: (value: number) => void;
  axis?: 'x' | 'y';
  percent?: boolean;
}

/** Use pointer capture so resizing remains local to this window even outside the handle. */
export function ResizeHandle({
  label,
  value,
  min,
  max,
  reset,
  onChange,
  axis = 'x',
  percent = false,
}: Props) {
  const drag = useRef<AbortController | null>(null);
  const vertical = axis === 'x';
  const clamp = (n: number) => Math.max(min, Math.min(max, n));
  useLayoutEffect(() => () => drag.current?.abort(), [value, axis, percent]);
  function down(e: PointerEvent<HTMLDivElement>) {
    if (e.button !== 0 || e.isPrimary === false || drag.current) return;
    const grip = e.currentTarget;
    const parent = grip.parentElement!;
    const size = vertical ? parent.clientWidth : parent.clientHeight;
    const bounds = parent.getBoundingClientRect();
    const x = grip.getBoundingClientRect();
    const effective = vertical
      ? x.left + x.width / 2 - bounds.left
      : bounds.bottom - x.top - x.height / 2;
    const scale = percent && size ? 100 / size : 1;
    const origin = vertical ? e.clientX : -e.clientY;
    const { pointerId } = e;
    // Preview in the layout itself. Persist one change per drag, even for a
    // mouse sending hundreds of updates a second over two large file lists.
    const property = !vertical ? '--moving-drawer' : percent ? '--moving-split' : '--moving-nav';
    const controller = new AbortController();
    drag.current = controller;
    const options = { capture: true, signal: controller.signal };
    let next = value;
    let frame = 0;
    function paint() {
      frame = 0;
      parent.style.setProperty(property, next + (percent ? '%' : 'px'));
      grip.setAttribute('aria-valuenow', String(next));
    }
    function move(event: globalThis.PointerEvent) {
      if (event.pointerId !== pointerId) return;
      const delta = (vertical ? event.clientX : -event.clientY) - origin;
      const actual = delta === 0 ? value : clamp(Math.round((effective + delta) * scale));
      if (actual === next) return;
      next = actual;
      if (!frame) frame = requestAnimationFrame(paint);
    }
    function end(event: globalThis.PointerEvent) {
      if (event.pointerId !== pointerId) return;
      if (event.type === 'pointerup') move(event);
      controller.abort();
      if (event.type === 'pointerup' && next !== value) onChange(next);
    }
    controller.signal.addEventListener(
      'abort',
      () => {
        if (frame) cancelAnimationFrame(frame);
        drag.current = null;
        parent.style.removeProperty(property);
        grip.setAttribute('aria-valuenow', String(Math.round(value)));
        if (grip.hasPointerCapture?.(pointerId)) grip.releasePointerCapture(pointerId);
      },
      { once: true },
    );
    window.addEventListener('pointermove', move, options);
    window.addEventListener('pointerup', end, options);
    window.addEventListener('pointercancel', end, options);
    grip.addEventListener('lostpointercapture', end, options);
    window.addEventListener('blur', () => controller.abort(), options);
    window.addEventListener(
      'keydown',
      (event) => {
        if (event.key !== 'Escape') return;
        event.preventDefault();
        event.stopPropagation();
        controller.abort();
      },
      options,
    );
    grip.setPointerCapture?.(pointerId);
  }
  return (
    <div
      className={`file-grip grip-${axis}`}
      role="separator"
      tabIndex={0}
      aria-label={label}
      aria-orientation={vertical ? 'vertical' : 'horizontal'}
      aria-valuenow={Math.round(value)}
      aria-valuemin={min}
      aria-valuemax={max}
      onDoubleClick={() => onChange(reset)}
      onPointerDown={down}
      onKeyDown={(e) => {
        if (drag.current || e.ctrlKey || e.metaKey || e.altKey) return;
        const step = percent ? 2 : 12;
        const dec = vertical ? 'ArrowLeft' : 'ArrowDown';
        const inc = vertical ? 'ArrowRight' : 'ArrowUp';
        if (e.key === dec || e.key === inc) onChange(clamp(value + (e.key === dec ? -step : step)));
        else if (e.key === 'Home') onChange(min);
        else if (e.key === 'End') onChange(max);
        else if (e.key === 'Enter') onChange(reset);
        else return;
        e.preventDefault();
      }}
    />
  );
}
