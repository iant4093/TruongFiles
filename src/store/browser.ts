import { entryIndex, nameAt, pickedItems } from '../lib/selection';
import { create } from 'zustand';
import { type Display, type FileEntry, type Volume, getVolumes } from '../lib/files';
import { type VfsUri, type Location } from '../lib/vfsUri';
import { describeError } from '../lib/ipc';
import type { Side } from './panesStore';

export type Selection = { names: Set<string>; anchor: string | null; active: string | null };
export const cleared = (): Selection => ({ names: new Set(), anchor: null, active: null });
export function pick(
  items: FileEntry[],
  previous: Selection,
  index: number,
  toggle = false,
  range = false,
): Selection {
  const name = nameAt(items, index);
  if (!name) return previous;
  const anchor = range ? entryIndex(items, previous.anchor) : -1;
  const names = toggle ? new Set(previous.names) : new Set<string>();
  if (anchor >= 0) {
    const small = Math.abs(anchor - index) < 256;
    for (let i = Math.min(anchor, index); i <= Math.max(anchor, index); i++)
      names.add(small ? nameAt(items, i)! : items[i].name);
  } else if (names.has(name)) names.delete(name);
  else names.add(name);
  return { names, active: name, anchor: anchor >= 0 ? previous.anchor : name };
}

export interface Table {
  uri: VfsUri;
  items: FileEntry[];
  selection: Selection;
  display: Display;
  count: number;
  refresh: () => void;
  revealOnRefresh?: (name: string) => void;
  setSelection: (selection: Selection) => void;
  scrollToItem?: (index: number) => void;
  change: (display: Partial<Display>) => void;
  focus: () => void;
}
export const selected = (t: Table) => pickedItems(t.items, t.selection.names);
interface Browser {
  reveal?: { side: Side; uri: Location; name: string } | null;
  left: Table | null;
  right: Table | null;
  volumes: Volume[];
  checking: boolean;
  error: string;
  load: () => Promise<void>;
  setTable: (side: Side, next: Table | null) => void;
  refresh: () => void;
}
export const useBrowser = create<Browser>((set, get) => ({
  left: null,
  right: null,
  volumes: [],
  checking: false,
  error: '',
  setTable: (side, next) => set(side === 'left' ? { left: next } : { right: next }),
  refresh: () => {
    get().left?.refresh();
    get().right?.refresh();
  },
  load: async () => {
    if (get().checking) return;
    set({ checking: true, error: '' });
    try {
      set({ volumes: (await getVolumes()) ?? [] });
    } catch (e) {
      set({ error: describeError(e) });
    } finally {
      set({ checking: false });
    }
  },
}));
