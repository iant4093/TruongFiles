import { startTabDrag } from '../../lib/tabDrag';
import { lazy, Suspense, useLayoutEffect, useRef, type KeyboardEvent } from 'react';
import { FilePenLine, SquarePen } from 'lucide-react';
import {
  useEditors,
  currentEditor,
  activateEditor,
  closeEditor,
  closeFileTab as close,
  scratch,
} from '../../store/editorStore';
import { Connections } from './Connections';
import { Columns2, PanelLeftOpen, Plus, X, AppWindow } from 'lucide-react';
import { current, paneAt, useWorkspace, type Side, type Pane } from '../../store/panesStore';
import { address, locationName, modifier, onMac } from '../../lib/vfsUri';
import { openWindow, splitKey } from '../../lib/shortcuts';
import { native } from '../../lib/ipc';
import { isWindowsPlatform, WindowsCaptionButtons } from '../WindowControls';
import { locationIcon } from './Locations';
import { Home } from './Home';
import { AddressBar } from './AddressBar';
import { FileTable } from './FileTable';
import { Volumes } from './Volumes';

const Editor = lazy(() => import('../editor/Editor'));

function Tabs({ side, pane }: { side: Side; pane: Pane }) {
  const places = useWorkspace((s) => s.places);
  const { open, select } = useWorkspace.getState();
  const list = useRef<HTMLDivElement>(null);
  const editorId = useEditors((s) => s[side]);
  const editors = useEditors((s) => s.tabs).filter((t) => t.side === side);
  const returning = useRef(false);
  useLayoutEffect(() => {
    const track = list.current;
    const selected = track?.querySelector<HTMLElement>('[aria-selected=true]');
    selected?.scrollIntoView?.({ inline: 'nearest', block: 'nearest' });
    if (
      track?.contains(document.activeElement) ||
      (returning.current && document.activeElement === document.body)
    )
      selected?.focus({ preventScroll: true });
    returning.current = false;
  }, [pane.selected, pane.tabs.length, editorId, editors.length]);
  function enterPanel() {
    const content = document
      .getElementById(`panel-${side}`)
      ?.querySelector<HTMLElement>(
        '.file-scroll, .cm-content, .home-page button, .compare-titles button',
      );
    content?.focus();
    return !!content;
  }
  function navigateTabs(e: KeyboardEvent<HTMLDivElement>) {
    const target = e.target;
    if (!(target instanceof HTMLElement) || e.nativeEvent.isComposing || e.defaultPrevented) return;
    const group = target.closest('.browser-tab');
    if (!group) return;
    const command = onMac ? e.metaKey : e.ctrlKey;
    if (
      e.key === 'Delete' ||
      (command && e.key.toLowerCase() === 'w' && !e.altKey && !e.shiftKey)
    ) {
      e.preventDefault();
      const close = group.querySelector<HTMLButtonElement>('.tab-x');
      if (
        !close ||
        close.disabled ||
        close.hidden ||
        e.repeat ||
        (e.key === 'Delete' && (e.metaKey || e.ctrlKey || e.altKey || e.shiftKey))
      )
        return;
      returning.current = true;
      close.click();
      return;
    }
    if (e.altKey || e.ctrlKey || e.metaKey || e.shiftKey || !target.matches('[role="tab"]')) return;
    if ((e.key === 'Enter' || e.key === ' ') && target.getAttribute('aria-selected') === 'true') {
      if (enterPanel()) e.preventDefault();
      return;
    }
    if (!['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(e.key)) return;
    e.preventDefault();
    const buttons = Array.from(e.currentTarget.querySelectorAll<HTMLButtonElement>('[role="tab"]'));
    const n = buttons.length;
    const at = buttons.findIndex((button) => button === target);
    if (at < 0) return;
    const next =
      e.key === 'Home'
        ? 0
        : e.key === 'End'
          ? n - 1
          : (at + (e.key === 'ArrowRight' ? 1 : -1) + n) % n;
    buttons[next].focus({ preventScroll: true });
    if (at !== next) buttons[next].click();
  }
  return (
    <div className="tabs-strip" data-tab-strip={side} data-tauri-drag-region>
      <div
        ref={list}
        className="tab-track"
        role="tablist"
        onKeyDown={navigateTabs}
        aria-label={side === 'left' ? 'Left tabs' : 'Right tabs'}
        onWheel={(e) => {
          if (Math.abs(e.deltaY) > Math.abs(e.deltaX)) e.currentTarget.scrollLeft += e.deltaY;
        }}
      >
        {pane.tabs.map(({ id, uri }) => {
          const Icon = locationIcon(uri, places);
          const name = locationName(uri, places);
          const selected = pane.selected === id && editorId === null;
          const homeBase =
            pane.tabs.length === 1 &&
            uri.scheme === 'place' &&
            uri.id === 'home' &&
            editors.length > 0;
          return (
            <div
              className={`browser-tab${selected ? ' selected' : ''}`}
              key={id}
              data-tab={id}
              onAuxClick={(e) => {
                if (e.button === 1) close(side, id);
              }}
            >
              <button
                type="button"
                className="tab-main"
                role="tab"
                id={`tab-${id}`}
                aria-selected={selected}
                aria-controls={`panel-${side}`}
                tabIndex={selected ? 0 : -1}
                title={address(uri, places)}
                onPointerDown={(e) => startTabDrag(e, side, id)}
                onClick={() => {
                  activateEditor(side, null);
                  select(side, id);
                }}
              >
                <Icon size={15} strokeWidth={1.7} />
                <span className="tw:truncate">{name}</span>
              </button>
              <button
                type="button"
                className="tab-x icon-button"
                hidden={homeBase}
                tabIndex={-1}
                aria-label={`Close ${name} tab`}
                title={`Close tab (${modifier}W)`}
                onClick={() => close(side, id)}
              >
                <X size={13} />
              </button>
            </div>
          );
        })}
        {editors.map((t) => (
          <div
            className={`browser-tab${editorId === t.id ? ' selected' : ''}`}
            key={'editor-' + t.id}
            onAuxClick={(e) => {
              if (e.button === 1) void closeEditor(t.id);
            }}
          >
            <button
              type="button"
              className="tab-main"
              role="tab"
              id={`editor-${t.id}`}
              aria-selected={editorId === t.id}
              tabIndex={editorId === t.id ? 0 : -1}
              aria-controls={`panel-${side}`}
              title={t.uri ? address(t.uri, places) : t.name}
              onClick={(e) => {
                // Keyboard navigation stays on the tab until Enter or Space.
                // A pointer click should put the caret back in the document.
                if (e.detail > 0) {
                  const focused = document.activeElement;
                  if (focused instanceof HTMLElement && focused.matches('.tab-main'))
                    focused.blur();
                  if (editorId === t.id) enterPanel();
                }
                activateEditor(side, t.id);
              }}
            >
              <FilePenLine size={15} />
              <span className="tw:truncate">
                {t.dirty ? '● ' : ''}
                {t.name}
              </span>
            </button>
            <button
              className="tab-x icon-button"
              aria-label={`Close ${t.name} tab`}
              type="button"
              tabIndex={-1}
              title={`Close tab (${modifier}W)`}
              disabled={t.saving}
              onClick={() => void closeEditor(t.id)}
            >
              <X size={13} />
            </button>
          </div>
        ))}
      </div>
      <button
        type="button"
        className="icon-button tab-add"
        title={`New tab (${modifier}T)`}
        aria-label="New tab"
        onClick={() => open(side)}
      >
        <Plus size={17} />
      </button>
      <button
        type="button"
        className="icon-button tab-add"
        title="New scratch editor"
        aria-label="New scratch editor"
        onClick={() => scratch(side)}
      >
        <SquarePen size={15} />
      </button>
    </div>
  );
}

export function BrowserPane({ side }: { side: Side }) {
  const s = useWorkspace();
  const pane = paneAt(s, side);
  const tab = current(pane);
  const editor = useEditors((e) => currentEditor(side, e));
  const end = !s.split || side === 'right';
  const home = tab.uri.scheme === 'place' && tab.uri.id === 'home';
  const focusPane = (e: React.SyntheticEvent) => {
    if (
      e.target instanceof Element &&
      !e.target.closest('.titlebar-actions,.caption-buttons,.sidebar-reveal')
    ) {
      s.focus(side);
    }
  };
  return (
    <section
      aria-label={side === 'left' ? 'Left pane' : 'Right pane'}
      data-pane={side}
      tabIndex={-1}
      className={`browser-pane${s.focused === side ? ' focused' : ''}`}
      onFocusCapture={focusPane}
      onPointerDownCapture={focusPane}
    >
      <header className="file-titlebar" data-tauri-drag-region>
        {side === 'left' && !s.sidebar && (
          <button
            type="button"
            className="icon-button sidebar-reveal"
            aria-label="Show sidebar"
            title={`Show sidebar (${modifier}B)`}
            onClick={() => s.patch({ sidebar: true })}
          >
            <PanelLeftOpen size={16} />
          </button>
        )}
        <Tabs side={side} pane={pane} />
        {end && (
          <>
            <div className="titlebar-actions">
              <button
                type="button"
                className="icon-button new-window"
                onClick={openWindow}
                title={`New window (${modifier}N)`}
                aria-label="New window"
              >
                <AppWindow size={16} />
              </button>
              <button
                type="button"
                className="icon-button split-toggle"
                title={`${s.split ? 'Exit split view' : 'Split view'} (${splitKey})`}
                aria-label="Split view"
                aria-pressed={s.split}
                onClick={s.toggleSplit}
              >
                <Columns2 size={16} />
              </button>
            </div>
            {native() && isWindowsPlatform() && <WindowsCaptionButtons />}
          </>
        )}
      </header>
      {editor ? (
        <div
          className="editor-area"
          id={`panel-${side}`}
          role="tabpanel"
          aria-labelledby={`editor-${editor.id}`}
        >
          <Suspense fallback={<div className="files-empty">Opening editor…</div>}>
            <Editor key={editor.id} tab={editor} />
          </Suspense>
        </div>
      ) : (
        <>
          <AddressBar tab={tab} side={side} />
          <div
            className="pane-content"
            id={`panel-${side}`}
            role="tabpanel"
            aria-labelledby={`tab-${tab.id}`}
            key={tab.id + '-' + address(tab.uri, s.places)}
          >
            {home ? (
              <Home side={side} />
            ) : tab.uri.scheme !== 'place' ? (
              <FileTable uri={tab.uri} side={side} tabId={tab.id} />
            ) : tab.uri.id === 'computer' ? (
              <Volumes side={side} />
            ) : (
              <Connections uri={tab.uri} side={side} />
            )}
          </div>
        </>
      )}
    </section>
  );
}
