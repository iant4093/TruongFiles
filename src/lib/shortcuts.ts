import { shortcutView } from './marquee';
import { useLibrary } from '../store/library';
import { togglePreviewPane } from '../store/preview';
import {
  currentEditor,
  closeEditor,
  saveEditor,
  scratch,
  useEditors,
  activateEditor,
  closeFileTab,
} from '../store/editorStore';
import { search } from '../store/search';
import { useEffect } from 'react';
import { useWorkspace as store, current, paneAt, other } from '../store/panesStore';
import { useUI } from '../store/uiStore';
import { toast } from '../store/feedback';
import { describeError, newWindow } from './ipc';
import { modifier, onMac, parentOf } from './vfsUri';
import { useBrowser } from '../store/browser';
import { fileShortcut } from '../store/fileActions';

export const splitKey = modifier + (onMac ? '⇧E' : 'Shift+E');
export const bindings = [
  ['New window', modifier + 'N'],
  ['New scratch editor', modifier + 'Alt+N'],
  ['Save file', modifier + 'S'],
  ['New tab', modifier + 'T'],
  ['Close tab', modifier + 'W'],
  ['Reopen closed tab', modifier + (onMac ? '⇧T' : 'Shift+T')],
  ['Next / previous tab', 'Ctrl+Tab / Ctrl+Shift+Tab'],
  ['Navigate focused tab strip', '← / → / Home / End'],
  ['Go to tab / last tab', modifier + '1–8 / 9'],
  ['Move folder tab left / right', onMac ? '⌘⇧Page Up / Down' : 'Ctrl+Shift+Page Up / Down'],
  ['Edit address', onMac ? modifier + 'L' : 'Ctrl+L / Alt+D / F4'],
  ['Change icon size', modifier + 'wheel'],
  ['View size / list / details', onMac ? '⌘⇧1–6' : 'Ctrl+Shift+1–6'],
  ['Show hidden items', onMac ? '⌘⇧.' : 'Ctrl+H'],
  ['New folder', modifier + (onMac ? '⇧N' : 'Shift+N')],
  ['Rename or batch rename', 'F2'],
  ['Cut / Copy / Paste', modifier + 'X / C / V'],
  ['Cancel cut or clear selection', 'Esc'],
  ['Undo file operation', modifier + 'Z'],
  ['Quick preview', 'Space'],
  ['Previous / next preview', '← / →'],
  ['Zoom / fit / rotate photo', '+ / − / 0 / R'],
  ['Toggle preview pane', onMac ? '⌥P' : 'Alt+P'],
  ['Context menu', 'Shift+F10'],
  ['Move focus without selecting', 'Ctrl+↑ / ↓'],
  ['Toggle focused item', 'Ctrl+Space'],
  ['Properties', onMac ? '⌘I' : 'Alt+Enter'],
  ['Move to Trash', onMac ? '⌘⌫' : 'Delete'],
  ['Refresh folder', 'F5'],
  ['Search this folder', modifier + 'F'],
  ['Filter visible files', modifier + 'Shift+F'],
  ['Find location', modifier + 'K'],
  ['Back / Forward', onMac ? '⌘[ / ⌘]' : 'Alt+← / Alt+→'],
  ['Parent folder', onMac ? '⌘↑' : 'Alt+↑'],
  ['Split view', splitKey],
  ['Save workspace', onMac ? '⌘⇧D' : 'Ctrl+Shift+D'],
  ['Switch pane', 'F6'],
  ['Toggle sidebar', modifier + 'B'],
  ['Transfers', modifier + 'J'],
  ['Terminal', 'Ctrl+' + String.fromCharCode(96)],
  ['Settings', modifier + ','],
  ['Keyboard shortcuts', modifier + '/'],
];

export function openWindow() {
  void newWindow().catch((err) => toast.error(describeError(err), 'Could not open a window'));
}

function handle(event: KeyboardEvent) {
  if (
    event.isComposing ||
    document.querySelector(
      '[role="dialog"],[role="alertdialog"],[role="menu"],[role="listbox"]:not(.file-scroll):not(.address-suggestions)',
    )
  )
    return;
  const s = store.getState();
  const ui = useUI.getState();
  const key = event.key.toLowerCase();
  const mod = onMac ? event.metaKey : event.ctrlKey;
  const side = s.focused;
  const pane = paneAt(s, side);
  const active = current(pane);
  const run = (action: () => void) => {
    event.preventDefault();
    if (!event.repeat) action();
  };
  if (event.defaultPrevented) return;
  if (!s.settings && event.ctrlKey && event.code === 'Backquote')
    return run(() => s.toggleDrawer('terminal'));
  if (event.target instanceof Element && event.target.closest('.xterm')) return;
  if (!s.settings && mod && event.altKey && key === 'n') return run(() => scratch(side));
  const editor = currentEditor(side);
  if (!s.settings && editor && mod && !event.altKey) {
    if (key === 'w') return run(() => void closeEditor(editor.id));
    if (key === 's') return run(() => void saveEditor(editor.id, event.shiftKey));
    if (key === 'l') activateEditor(side, null);
    if (key === 'f' || key === 'k' || key === '/') return;
  }
  if (mod && !event.altKey && !event.shiftKey && key === 'n') return run(openWindow);
  if (mod && !event.altKey && key === ',') return run(() => s.patch({ settings: !s.settings }));
  if (key === 'escape' && s.settings) return run(() => s.patch({ settings: false }));
  if (s.settings) {
    if (mod && key === 'w') run(() => s.patch({ settings: false }));
    return;
  }
  if (
    !onMac &&
    ((event.altKey && !mod && key === 'd') || (!event.altKey && !mod && key === 'f4'))
  ) {
    return run(() => {
      if (editor) activateEditor(side, null);
      const input = document.querySelector<HTMLInputElement>('[data-address-input]');
      if (input) input.select();
      else ui.edit(side);
    });
  }
  if (mod && !event.altKey) {
    if (!event.shiftKey && /^[1-9]$/.test(key)) {
      const extra = useEditors.getState().tabs.filter((t) => t.side === side);
      const index = key === '9' ? pane.tabs.length + extra.length - 1 : Number(key) - 1;
      return run(() => {
        const folder = pane.tabs[index];
        const text = extra[index - pane.tabs.length];
        if (!folder && !text) return;
        ui.edit(null);
        if (folder) {
          activateEditor(side, null);
          s.select(side, folder.id);
        } else activateEditor(side, text.id);
      });
    }
    if (!editor && event.shiftKey && (key === 'pageup' || key === 'pagedown')) {
      return run(() => {
        const index = pane.tabs.indexOf(active);
        if (key === 'pageup' && index > 0)
          s.moveTab(side, active.id, side, pane.tabs[index - 1].id);
        if (key === 'pagedown' && index + 1 < pane.tabs.length)
          s.moveTab(side, active.id, side, pane.tabs[index + 2]?.id);
      });
    }
    if (key === 'd' && event.shiftKey) return run(() => useLibrary.setState({ dialog: 'save' }));
    if (key === 'l')
      return run(() => {
        const input = document.querySelector<HTMLInputElement>('[data-address-input]');
        if (input) input.select();
        else ui.edit(side);
      });
    if (key === 't')
      return run(() => {
        ui.edit(null);
        if (event.shiftKey) s.reopen();
        else s.open(side);
      });
    if (key === 'w')
      return run(() => {
        ui.edit(null);
        closeFileTab(side, active.id);
      });
    if (key === 'f' && event.shiftKey && useBrowser.getState()[side])
      return run(() => window.dispatchEvent(new CustomEvent('filter-folder', { detail: side })));
    if (key === 'k' || key === 'f')
      return run(() => search(key === 'f' && active.uri.scheme !== 'place' ? active.uri : null));
    if (key === '/') return run(() => ui.show('shortcuts'));
  }
  if (key === 'tab' && event.ctrlKey) {
    return run(() => {
      ui.edit(null);
      const extra = useEditors.getState().tabs.filter((t) => t.side === side);
      if (extra.length) {
        const total = pane.tabs.length + extra.length;
        const index = editor ? pane.tabs.length + extra.indexOf(editor) : pane.tabs.indexOf(active);
        const next = (index + (event.shiftKey ? -1 : 1) + total) % total;
        if (next < pane.tabs.length) {
          activateEditor(side, null);
          s.select(side, pane.tabs[next].id);
        } else activateEditor(side, extra[next - pane.tabs.length].id);
        return;
      }
      const i = pane.tabs.indexOf(active);
      s.select(
        side,
        pane.tabs[(i + (event.shiftKey ? -1 : 1) + pane.tabs.length) % pane.tabs.length].id,
      );
    });
  }
  if (key === 'f6' && s.split)
    return run(() => {
      ui.edit(null);
      const target = other(side);
      s.focus(target);
      const region = document.querySelector<HTMLElement>(`[data-pane="${target}"]`);
      const table = useBrowser.getState()[target];
      if (currentEditor(target))
        (
          region?.querySelector<HTMLElement>('.compare-titles button,.cm-content') ?? region
        )?.focus();
      else if (table) table.focus();
      else
        (
          region?.querySelector<HTMLElement>('[role="tab"][aria-selected="true"]') ?? region
        )?.focus();
    });
  if (
    event.target instanceof Element &&
    event.target.closest('input, textarea, select, [contenteditable="true"]')
  )
    return;
  if (mod && !event.altKey && event.shiftKey && key === 'e') return run(s.toggleSplit);
  const activeTable = useBrowser.getState()[side];
  if (activeTable && !editor && mod && event.shiftKey && !event.altKey) {
    const view = shortcutView(event);
    if (view) return run(() => activeTable.change({ view }));
  }
  if (
    activeTable &&
    !editor &&
    mod &&
    !event.altKey &&
    (onMac ? event.shiftKey && key === '.' : key === 'h')
  )
    return run(() => activeTable.change({ hidden: !activeTable.display.hidden }));
  if (!onMac && !editor && !event.altKey && !mod && key === 'backspace')
    return run(() => s.go(side, 'past'));
  if (activeTable && !editor && event.altKey && !mod && (key === 'p' || event.code === 'KeyP'))
    return run(() => togglePreviewPane(side));
  if (
    activeTable &&
    !editor &&
    !event.repeat &&
    !event.defaultPrevented &&
    fileShortcut(event, side, activeTable, mod)
  ) {
    event.preventDefault();
    return;
  }
  if (key === 'f5' || (mod && key === 'r'))
    return run(() => {
      const table = useBrowser.getState()[side];
      if (table) table.refresh();
      else void useBrowser.getState().load();
    });
  if (mod && !event.altKey && key === 'b') return run(() => s.patch({ sidebar: !s.sidebar }));
  if (mod && !event.altKey && key === 'j') return run(() => s.toggleDrawer('transfers'));
  if ((event.altKey && key === 'arrowleft') || (onMac && mod && key === '['))
    return run(() => s.go(side, 'past'));
  if ((event.altKey && key === 'arrowright') || (onMac && mod && key === ']'))
    return run(() => s.go(side, 'future'));
  if ((event.altKey || (onMac && mod)) && key === 'arrowup')
    return run(() => {
      const parent = parentOf(active.uri, s.places);
      if (parent) s.navigate(side, parent);
    });
  if (key === 'escape' && s.drawer) run(() => s.patch({ drawer: null }));
}

export function useShortcuts() {
  useEffect(() => {
    document.addEventListener('keydown', handle);
    return () => document.removeEventListener('keydown', handle);
  }, []);
}
