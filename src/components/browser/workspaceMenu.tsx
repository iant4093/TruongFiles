import { folderMenu } from './folderMenu';
import { analyzeStorage } from '../../store/storage';
import { storageMenu } from '../storage/StorageView';
import { ChartPie } from 'lucide-react';
import { closeFileTab } from '../../store/editorStore';
import { editorMenu } from '../../lib/editorMenu';
import { Pin, PinOff, ArrowUp, ArrowDown, PenLine } from 'lucide-react';
import { favorite, editLibrary, togglePin, useLibrary } from '../../store/library';
import {
  AppWindow,
  ArrowRightLeft,
  Columns2,
  Copy,
  CopyPlus,
  Plus,
  RotateCcw,
  X,
  Settings,
  XSquare,
} from 'lucide-react';
import { editableTarget, type ContextMenuItem } from '../ContextMenu';
import { copyText } from '../../lib/clipboard';
import { address, parseAddress } from '../../lib/vfsUri';
import { openWindow } from '../../lib/shortcuts';
import { other, useWorkspace } from '../../store/panesStore';
import { toast } from '../../store/feedback';
import { fileMenu } from './fileMenu';

export function workspaceMenu(target: EventTarget | null): ContextMenuItem[] {
  if (target instanceof Element && !editableTarget(target)) {
    const usage = storageMenu(target);
    if (usage) return usage;
    const menu = editorMenu(target);
    if (menu) return menu;
    if (target.closest('.editor-area,.terminal-area')) return [];
  }
  if (
    !(target instanceof Element) ||
    editableTarget(target) ||
    target.closest('[role="dialog"]') ||
    window.getSelection()?.toString()
  )
    return [];
  const s = useWorkspace.getState();
  if (s.settings) return [];
  const side =
    target.closest('[data-pane]')?.getAttribute('data-pane') === 'right'
      ? 'right'
      : target.closest('[data-pane]')
        ? 'left'
        : s.focused;
  const choices = fileMenu(target, side);
  if (choices) return choices;
  const id = Number(target.closest('[data-tab]')?.getAttribute('data-tab'));
  const tab = s[side]?.tabs.find((t) => t.id === id);
  const value = target.closest('[data-location]')?.getAttribute('data-location');
  const uri = tab?.uri ?? (value && parseAddress(value, s.places));
  const items: ContextMenuItem[] = [];
  if (uri) {
    items.push({
      label: tab ? 'Duplicate tab' : 'Open in new tab',
      icon: <CopyPlus size={15} />,
      run: () => (tab ? s.duplicate(side, id) : s.open(side, uri)),
    });
    items.push({
      label: 'Open in other pane',
      icon: <Columns2 size={15} />,
      run: () => s.openBeside(side, uri),
    });
    if (tab)
      items.push({
        label: 'Move tab to other pane',
        icon: <ArrowRightLeft size={15} />,
        run: () => s.moveTab(side, id, other(side)),
      });
    if (uri.scheme !== 'place') {
      if (uri.scheme !== 'archive')
        items.push({
          label: 'Analyze storage',
          icon: <ChartPie size={15} />,
          run: () => analyzeStorage(side, uri),
        });
      items.push(...folderMenu(side, uri));
      const pin = favorite(uri);
      items.push({
        label: pin ? 'Unpin from Favorites' : 'Pin to Favorites',
        icon: pin ? <PinOff size={15} /> : <Pin size={15} />,
        run: () => togglePin(uri),
      });
      if (pin) {
        const list = useLibrary.getState().favorites;
        const index = list.indexOf(pin);
        items.push({
          label: 'Rename favorite',
          icon: <PenLine size={15} />,
          run: () => useLibrary.setState({ dialog: pin }),
        });
        if (index > 0)
          items.push({
            label: 'Move up',
            icon: <ArrowUp size={15} />,
            run: () => editLibrary({ kind: 'reorder', id: pin.id, before: list[index - 1].id }),
          });
        if (index < list.length - 1)
          items.push({
            label: 'Move down',
            icon: <ArrowDown size={15} />,
            run: () =>
              editLibrary({ kind: 'reorder', id: pin.id, before: list[index + 2]?.id ?? null }),
          });
      }
      items.push({
        label: 'Copy path',
        icon: <Copy size={15} />,
        run: async () => {
          if (!(await copyText(address(uri, s.places)))) toast.error('Could not copy the path.');
        },
      });
    }
    if (tab && (s[side]?.tabs.length ?? 0) > 1)
      items.push({
        label: 'Close other folder tabs',
        icon: <XSquare size={15} />,
        run: () => s.closeOthers(side, id),
      });
    if (tab)
      items.push({ label: 'Close tab', icon: <X size={15} />, run: () => closeFileTab(side, id) });
  } else {
    items.push({ label: 'New tab', icon: <Plus size={15} />, run: () => s.open(side) });
    items.push({ label: 'New window', icon: <AppWindow size={15} />, run: openWindow });
    items.push({
      label: s.split ? 'Exit split view' : 'Split view',
      icon: <Columns2 size={15} />,
      run: s.toggleSplit,
    });
    items.push({
      label: 'Settings',
      icon: <Settings size={15} />,
      run: () => s.patch({ settings: true }),
    });
  }
  if (s.closed.length)
    items.push({ label: 'Reopen closed tab', icon: <RotateCcw size={15} />, run: s.reopen });
  return items;
}
