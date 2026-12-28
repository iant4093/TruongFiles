import { currentEditor, useEditors } from '../../store/editorStore';
import { lazy, Suspense, useState, useEffect } from 'react';
import { ArrowLeftRight, ChevronDown, PanelBottom, SquareTerminal } from 'lucide-react';
import { current, paneAt, useWorkspace } from '../../store/panesStore';
import { locationName, modifier } from '../../lib/vfsUri';
import { ResizeHandle } from '../ResizeHandle';
import { Transfers } from '../jobs/Transfers';
import { finished, useJobs } from '../../store/jobsStore';

const TerminalTabs = lazy(() => import('../terminal/TerminalTabs'));
const tools = [
  { id: 'transfers', label: 'Transfers', Icon: ArrowLeftRight, key: modifier + 'J' },
  {
    id: 'terminal',
    label: 'Terminal',
    Icon: SquareTerminal,
    key: 'Ctrl+' + String.fromCharCode(96),
  },
] as const;

export function ToolDrawer() {
  const s = useWorkspace();
  const terminal = !s.settings && s.drawer === 'terminal';
  const [loaded, setLoaded] = useState(terminal);
  useEffect(() => {
    if (terminal) setLoaded(true);
  }, [terminal]);
  const count = useJobs((s) => s.items.filter((a) => !finished(a)).length);
  const p = paneAt(s, s.focused);
  const textTabs = useEditors((e) => e.tabs.filter((t) => t.side === s.focused).length);
  const tabCount = p.tabs.length + textTabs;
  const editor = useEditors((e) => currentEditor(s.focused, e)?.name);
  const name = editor ?? locationName(current(p).uri, s.places);
  return (
    <>
      <section
        hidden={!s.drawer || s.settings}
        className="tool-drawer"
        aria-label={s.drawer === 'transfers' ? 'Transfer queue' : 'Terminal drawer'}
        style={{ height: `var(--moving-drawer, ${s.drawerHeight}px)` }}
      >
        <ResizeHandle
          axis="y"
          label="Drawer height"
          value={s.drawerHeight}
          min={110}
          max={550}
          reset={200}
          onChange={(drawerHeight) => s.patch({ drawerHeight })}
        />
        <div className="drawer-header">
          <strong>{s.drawer === 'transfers' ? 'Transfers' : 'Terminal'}</strong>
          <button
            type="button"
            className="icon-button"
            title="Close panel (Esc)"
            aria-label="Close panel"
            onClick={() => s.patch({ drawer: null })}
          >
            <ChevronDown size={16} />
          </button>
        </div>
        {s.drawer === 'transfers' && <Transfers />}
        {(loaded || terminal) && (
          <Suspense fallback={<div className="drawer-empty">Opening terminal…</div>}>
            <TerminalTabs visible={terminal} />
          </Suspense>
        )}
      </section>
      <footer hidden={s.settings} className="workspace-status">
        <span className="tw:truncate">{name}</span>
        <span className="status-divider" />
        <span className="tab-count">
          {tabCount} {tabCount === 1 ? 'tab' : 'tabs'}
        </span>
        <div className="status-tools">
          {tools.map(({ id, label, Icon, key }) => (
            <button
              type="button"
              className="button button-quiet"
              key={id}
              aria-expanded={s.drawer === id}
              title={`${label} (${key})`}
              onClick={() => s.toggleDrawer(id)}
            >
              <Icon size={14} strokeWidth={1.7} />
              {label}
              {id === 'transfers' && count > 0 ? ` (${count})` : ''}
            </button>
          ))}
          <button
            type="button"
            className="icon-button"
            aria-label="Toggle panel"
            title="Toggle panel"
            onClick={() => s.toggleDrawer(s.drawer ?? 'transfers')}
          >
            <PanelBottom size={14} />
          </button>
        </div>
      </footer>
    </>
  );
}
