import { useEffect, useRef } from 'react';
import { X } from 'lucide-react';
import { bindings } from '../../lib/shortcuts';
import { useUI } from '../../store/uiStore';
import { FindLocation } from '../search/Find';
export function WorkspaceDialog() {
  const { show, overlay } = useUI();
  const panel = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const oldFocus = document.activeElement;
    panel.current?.querySelector<HTMLElement>('input,button')?.focus();
    return () => {
      if (oldFocus instanceof HTMLElement) oldFocus.focus();
    };
  }, []);
  const isSearch = overlay === 'locations';
  return (
    <div
      className="modal-backdrop files-backdrop"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget) show(null);
      }}
    >
      <div
        className="workspace-dialog"
        role="dialog"
        aria-modal="true"
        aria-label={isSearch ? 'Find location' : 'Keyboard shortcuts'}
        ref={panel}
        onKeyDown={(e) => {
          if (e.key === 'Escape') {
            e.preventDefault();
            e.stopPropagation();
            show(null);
          }
          if (e.key !== 'Tab') return;
          const items = panel.current?.querySelectorAll<HTMLElement>(
            'input,button:not([disabled]):not([tabindex="-1"])',
          );
          if (!items?.length) return;
          const first = items[0],
            last = items[items.length - 1];
          if (document.activeElement === (e.shiftKey ? first : last)) {
            e.preventDefault();
            (e.shiftKey ? last : first).focus();
          }
        }}
      >
        {isSearch ? (
          <FindLocation />
        ) : (
          <>
            <div className="dialog-heading">
              <h2>Keyboard shortcuts</h2>
              <button
                type="button"
                aria-label="Close shortcuts"
                className="icon-button"
                onClick={() => show(null)}
              >
                <X size={16} />
              </button>
            </div>
            <div className="shortcut-list">
              {bindings.map(([name, key]) => (
                <div key={name} className="row-between">
                  <span>{name}</span>
                  <kbd>{key}</kbd>
                </div>
              ))}
            </div>
          </>
        )}
      </div>
    </div>
  );
}
