import { useLayoutEffect, useRef, type ReactNode } from 'react';
import { X } from 'lucide-react';

type Props = {
  title: string;
  close: () => void;
  children: ReactNode;
  className?: string;
  busy?: boolean;
  actions?: ReactNode;
};
export function Panel({ title, close, children, className = '', busy, actions }: Props) {
  const panel = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const last = document.activeElement;
    const el = panel.current;
    if (el && !el.contains(last)) (el.querySelector<HTMLElement>('[data-initial]') ?? el).focus();
    return () => {
      if (last instanceof HTMLElement && last.isConnected) last.focus({ preventScroll: true });
    };
  }, []);
  useLayoutEffect(() => {
    const handle = (e: KeyboardEvent) => {
      if (e.defaultPrevented || e.isComposing || (e.key !== 'Tab' && e.key !== 'Escape')) return;
      const root = panel.current;
      if (!root) return;
      if (!(e.target instanceof Node && root.contains(e.target))) {
        // The focused button can disappear or become disabled during a scan.
        // WebView2 then sends Escape and Tab to the document body.
        if (e.target !== document.body && e.target !== document) return;
        const dialogs = document.querySelectorAll('[role="dialog"],[role="alertdialog"]');
        if (dialogs[dialogs.length - 1] !== root || document.querySelector('[role="menu"]')) return;
      }
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        if (!busy) close();
        return;
      }
      const laidOut = root.getClientRects().length > 0;
      const targets = Array.from(
        root.querySelectorAll<HTMLElement>(
          'button,input,select,textarea,a[href],audio[controls],video[controls],[contenteditable="true"],[tabindex]',
        ),
      ).filter(
        (item) =>
          !item.matches(':disabled,[tabindex="-1"],input[type="hidden"]') &&
          !item.closest('[hidden],[inert],[aria-hidden="true"]') &&
          (!laidOut || item.getClientRects().length > 0) &&
          window.getComputedStyle(item).visibility !== 'hidden',
      );
      const start = targets[0],
        end = targets.at(-1);
      const here = document.activeElement;
      if (!start || !end) {
        e.preventDefault();
        root.focus();
      } else if (
        !root.contains(here) ||
        here === root ||
        (e.shiftKey ? here === start : here === end)
      ) {
        e.preventDefault();
        (e.shiftKey ? end : start).focus();
      }
    };
    document.addEventListener('keydown', handle);
    return () => document.removeEventListener('keydown', handle);
  }, [busy, close]);
  return (
    <div
      className="modal-backdrop panel-backdrop"
      onMouseDown={(e) => {
        if (!busy && e.target === e.currentTarget) close();
      }}
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-label={title}
        tabIndex={-1}
        className={`file-panel ${className}`}
        ref={panel}
      >
        <header>
          <h2>{title}</h2>
          <button
            type="button"
            className="icon-button"
            aria-label="Close dialog"
            onClick={close}
            disabled={busy}
          >
            <X size={17} />
          </button>
        </header>
        <div className="panel-content">{children}</div>
        {actions && <footer>{actions}</footer>}
      </div>
    </div>
  );
}
