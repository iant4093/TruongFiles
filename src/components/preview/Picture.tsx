import { useLayoutEffect, useRef, useState, type ReactNode } from 'react';
import { Maximize, Minus, Plus, RotateCcw, RotateCw, Scan } from 'lucide-react';

type Point = { x: number; y: number };
type Size = { width: number; height: number };
type View = Point & { zoom: number };
const origin = { x: 0, y: 0, zoom: 1 };
const empty = { width: 0, height: 0 };
export function fitPhoto(box: Size, photo: Size, turn: number) {
  if (!photo.width || !photo.height || !box.width || !box.height) return null;
  const rotated = turn % 2 !== 0;
  const width = rotated ? photo.height : photo.width;
  const height = rotated ? photo.width : photo.height;
  const fit = Math.min(1, box.width / width, box.height / height);
  return { width: fit * width, height: fit * height, fit };
}
// Adapted from TruongPhoto's Lightbox. Anchor the photo to the pointer as
// it scales, then clamp the transformed bounds after rotation or pane resize.
export function zoomAt(view: View, next: number, pointer: Point): View {
  const zoom = Math.min(32, Math.max(1, next));
  if (zoom === 1) return origin;
  const ratio = zoom / view.zoom;
  return {
    zoom,
    x: view.x * ratio + pointer.x * (1 - ratio),
    y: view.y * ratio + pointer.y * (1 - ratio),
  };
}
function clamp(view: View, box: Size, photo: Size) {
  const axis = (pos: number, bound: number) => {
    const max = Math.max(0, bound / 2);
    return Math.min(max, Math.max(-max, pos));
  };
  return {
    ...view,
    x: axis(view.x, photo.width * view.zoom - box.width),
    y: axis(view.y, photo.height * view.zoom - box.height),
  };
}
export function Control({
  label,
  onClick,
  disabled = false,
  children,
}: {
  label: string;
  onClick: () => void;
  disabled?: boolean;
  children: ReactNode;
}) {
  return (
    <button
      type="button"
      className="icon-button"
      aria-label={label}
      title={label}
      disabled={disabled}
      onClick={onClick}
    >
      {children}
    </button>
  );
}
export function Picture({ url, name, modal }: { url: string; name: string; modal: boolean }) {
  const stage = useRef<HTMLDivElement>(null);
  const drag = useRef<(Point & { id: number }) | null>(null);
  const [size, setSize] = useState(empty);
  const [photo, setPhoto] = useState(empty);
  const [turn, setTurn] = useState(0);
  const [view, setView] = useState(origin);
  const [failed, setFailed] = useState(false);
  const shown = fitPhoto(size, photo, turn);
  const bounded = shown ? clamp(view, size, shown) : origin;
  const natural = shown ? 1 / shown.fit : 1;
  useLayoutEffect(() => {
    const node = stage.current;
    if (!node) return;
    const measure = () => setSize({ width: node.clientWidth, height: node.clientHeight });
    measure();
    const observer = typeof ResizeObserver !== 'undefined' ? new ResizeObserver(measure) : null;
    observer?.observe(node);
    return () => observer?.disconnect();
  }, []);
  function zoom(factor: number, point = origin) {
    if (shown) setView(clamp(zoomAt(bounded, bounded.zoom * factor, point), size, shown));
  }
  function rotate(step: number) {
    setTurn((t) => (t + step + 4) % 4);
    setView(origin);
  }
  function pointer(x: number, y: number) {
    const rect = stage.current!.getBoundingClientRect();
    return { x: x - rect.left - rect.width / 2, y: y - rect.top - rect.height / 2, zoom: 1 };
  }
  useLayoutEffect(() => {
    if (!modal) return;
    const listener = (e: KeyboardEvent) => {
      if (e.ctrlKey || e.altKey || e.metaKey || e.defaultPrevented) return;
      if (e.key === '+' || e.key === '=') zoom(1.4);
      else if (e.key === '-') zoom(1 / 1.4);
      else if (e.key === '0') setView(origin);
      else if (e.key === '1') setView({ ...origin, zoom: Math.min(32, natural) });
      else if (e.key.toLowerCase() === 'r') rotate(e.shiftKey ? -1 : 1);
      else return;
      e.preventDefault();
    };
    document.addEventListener('keydown', listener);
    return () => document.removeEventListener('keydown', listener);
  });
  return (
    <>
      <div
        ref={stage}
        className={`photo-stage${bounded.zoom > 1 ? ' can-pan' : ''}`}
        onWheel={(e) => {
          if (!modal && !e.ctrlKey) return;
          zoom(
            Math.exp(Math.max(-0.55, Math.min(0.55, -e.deltaY * 0.0025))),
            pointer(e.clientX, e.clientY),
          );
        }}
        onDoubleClick={(e) =>
          bounded.zoom > 1
            ? setView(origin)
            : zoom(Math.max(2, natural), pointer(e.clientX, e.clientY))
        }
        onPointerDown={(e) => {
          if (e.button !== 0 || bounded.zoom <= 1) return;
          e.currentTarget.setPointerCapture(e.pointerId);
          drag.current = { x: e.clientX - bounded.x, y: e.clientY - bounded.y, id: e.pointerId };
        }}
        onPointerMove={(e) => {
          if (!shown || drag.current?.id !== e.pointerId) return;
          setView(
            clamp(
              { zoom: bounded.zoom, x: e.clientX - drag.current.x, y: e.clientY - drag.current.y },
              size,
              shown,
            ),
          );
        }}
        onLostPointerCapture={() => {
          drag.current = null;
        }}
      >
        {failed ? (
          <p className="preview-message">This image could not be decoded.</p>
        ) : (
          <img
            src={url}
            alt={name}
            draggable={false}
            onError={() => setFailed(true)}
            onLoad={(e) =>
              setPhoto({
                width: e.currentTarget.naturalWidth,
                height: e.currentTarget.naturalHeight,
              })
            }
            style={
              shown
                ? {
                    width: photo.width * shown.fit,
                    height: photo.height * shown.fit,
                    transform: `translate(-50%, -50%) translate(${bounded.x}px, ${bounded.y}px) rotate(${turn * 90}deg) scale(${bounded.zoom})`,
                  }
                : { visibility: 'hidden' }
            }
          />
        )}
      </div>
      {shown && (
        <div className="preview-controls">
          <Control label="Zoom out" disabled={bounded.zoom <= 1} onClick={() => zoom(1 / 1.4)}>
            <Minus size={15} />
          </Control>
          <button
            className="preview-scale"
            title="Actual size"
            onClick={() => setView({ ...origin, zoom: Math.min(32, natural) })}
          >
            {Math.round(shown.fit * bounded.zoom * 100)}%
          </button>
          <Control label="Zoom in" disabled={bounded.zoom >= 32} onClick={() => zoom(1.4)}>
            <Plus size={15} />
          </Control>
          <Control label="Fit image" onClick={() => setView(origin)}>
            <Maximize size={15} />
          </Control>
          <Control label="Rotate left" onClick={() => rotate(-1)}>
            <RotateCcw size={15} />
          </Control>
          <Control label="Rotate right" onClick={() => rotate(1)}>
            <RotateCw size={15} />
          </Control>
          {modal && (
            <span className="preview-pixels">
              <Scan size={13} />
              {photo.width} × {photo.height}
            </span>
          )}
        </div>
      )}
    </>
  );
}
