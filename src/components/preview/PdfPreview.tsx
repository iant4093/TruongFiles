import { useEffect, useRef, useState } from 'react';
import { ChevronLeft, ChevronRight, Maximize, Minus, Plus } from 'lucide-react';
import {
  GlobalWorkerOptions,
  type PDFDocumentProxy,
  type RenderTask,
} from 'pdfjs-dist/legacy/build/pdf.mjs';
import worker from 'pdfjs-dist/legacy/build/pdf.worker.min.mjs?url';
import { Control } from './Picture';
import { openPdf } from '../../lib/pdfTransport';
GlobalWorkerOptions.workerSrc = worker;

const assets = import.meta.env.DEV ? '/node_modules/pdfjs-dist/' : '/pdf-assets/';
export default function PdfPreview({
  token,
  length,
  modal,
}: {
  token: string;
  length: number;
  modal: boolean;
}) {
  const [pdf, setPdf] = useState<PDFDocumentProxy | null>(null);
  const [page, setPage] = useState(1);
  const [zoom, setZoom] = useState(1);
  const [error, setError] = useState('');
  const [width, setWidth] = useState(0);
  const [unlock, setUnlock] = useState<((s: string) => void) | null>(null);
  const host = useRef<HTMLDivElement>(null);
  useEffect(() => {
    let live = true;
    const { task, stop } = openPdf(token, length, assets, (message) => {
      if (live) setError(message);
    });
    task.onPassword = (respond: (s: string) => void) => {
      if (live) setUnlock(() => respond);
    };
    void task.promise
      .then((doc) => {
        if (live) setPdf(doc);
      })
      .catch(() => {
        if (live) setError((reason) => reason || 'This PDF could not be opened.');
      });
    return () => {
      live = false;
      stop();
    };
  }, [length, token]);
  useEffect(() => {
    const el = host.current;
    if (!el) return;
    const measure = () => setWidth(el.clientWidth);
    measure();
    const observer = typeof ResizeObserver !== 'undefined' ? new ResizeObserver(measure) : null;
    observer?.observe(el);
    return () => observer?.disconnect();
  }, []);
  useEffect(() => {
    const el = host.current;
    if (!el || !pdf || width <= 0) return;
    let cancelled = false;
    let task: RenderTask | undefined;
    void pdf
      .getPage(page)
      .then(async (sheet) => {
        if (cancelled) return;
        const base = sheet.getViewport({ scale: 1 });
        const scale = Math.max(0.02, Math.min(1.5, (width - 32) / base.width)) * zoom;
        const display = sheet.getViewport({ scale });
        const density = Math.min(
          window.devicePixelRatio || 1.0,
          Math.sqrt(12_000_000 / (display.width * display.height)),
          8192 / Math.max(display.width, display.height),
        );
        const viewport = sheet.getViewport({ scale: scale * density });
        const canvas = document.createElement('canvas');
        canvas.width = Math.max(1, Math.floor(viewport.width));
        canvas.height = Math.max(1, Math.floor(viewport.height));
        canvas.style.width = display.width + 'px';
        canvas.style.height = display.height + 'px';
        canvas.setAttribute('aria-label', `PDF page ${page}`);
        task = sheet.render({ canvas, viewport });
        await task.promise;
        if (!cancelled) {
          el.replaceChildren(canvas);
          el.scrollTop = 0;
        }
        sheet.cleanup();
      })
      .catch(() => {
        if (!cancelled) setError('This page could not be displayed.');
      });
    return () => {
      cancelled = true;
      task?.cancel();
      el.replaceChildren();
    };
  }, [width, pdf, page, zoom]);
  useEffect(() => {
    if (!pdf || !modal) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.target instanceof HTMLInputElement || e.defaultPrevented) return;
      if (e.key === 'PageUp') setPage((p) => Math.max(1, p - 1));
      else if (e.key === 'PageDown') setPage((p) => Math.min(pdf.numPages, p + 1));
      else return;
      e.preventDefault();
    };
    document.addEventListener('keydown', onKey);
    return () => document.removeEventListener('keydown', onKey);
  }, [pdf, modal]);
  return (
    <>
      {error ? (
        <p className="preview-message" role="alert">
          {error}
        </p>
      ) : unlock ? (
        <form
          className="pdf-password"
          onSubmit={(e) => {
            e.preventDefault();
            const input = e.currentTarget.elements.namedItem('password') as HTMLInputElement;
            const password = input.value;
            input.value = '';
            setUnlock(null);
            unlock(password);
          }}
        >
          <label>
            PDF password
            <input type="password" name="password" autoComplete="new-password" required />
          </label>
          <button className="button button-primary" type="submit">
            Unlock PDF
          </button>
        </form>
      ) : (
        !pdf && <p className="preview-message">Opening PDF…</p>
      )}
      <div className="pdf-page" ref={host} hidden={!!error || !pdf} />
      {pdf && !error && (
        <div className="preview-controls pdf-controls">
          <Control label="Previous page" onClick={() => setPage((p) => p - 1)} disabled={page <= 1}>
            <ChevronLeft size={15} />
          </Control>
          <label>
            <input
              key={page}
              type="number"
              min={1}
              max={pdf.numPages}
              aria-label="Page number"
              defaultValue={page}
              onKeyDown={(e) => {
                if (e.key === 'Enter') e.currentTarget.blur();
              }}
              onBlur={(e) => {
                const value = e.target.valueAsNumber;
                if (Number.isInteger(value) && value >= 1 && value <= pdf.numPages) setPage(value);
                else e.target.value = String(page);
              }}
            />{' '}
            / {pdf.numPages}
          </label>
          <Control
            label="Next page"
            onClick={() => setPage((p) => p + 1)}
            disabled={page >= pdf.numPages}
          >
            <ChevronRight size={15} />
          </Control>
          <Control label="Zoom out" disabled={zoom <= 0.5} onClick={() => setZoom((z) => z - 0.25)}>
            <Minus size={15} />
          </Control>
          <Control label="Fit page width" onClick={() => setZoom(1)}>
            <Maximize size={15} />
          </Control>
          <Control label="Zoom in" disabled={zoom >= 4} onClick={() => setZoom((z) => z + 0.25)}>
            <Plus size={15} />
          </Control>
        </div>
      )}
    </>
  );
}
