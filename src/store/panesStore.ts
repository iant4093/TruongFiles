import { create } from 'zustand';
import { closeWindow, describeError, saveWorkspace } from '../lib/ipc';
import {
  defaultPlaces,
  folders,
  HOME,
  isLocation,
  same,
  type Location,
  type Places,
} from '../lib/vfsUri';
import { toast } from './feedback';

export type Side = 'left' | 'right';
export type Section = 'favorites' | 'locations' | 'quick' | 'recent' | 'workspaces';
export type Drawer = 'transfers' | 'terminal';
export type Tab = { id: number; uri: Location; past: Location[]; future: Location[] };
export type Pane = { tabs: Tab[]; selected: number };
export type Layout = {
  left: Pane;
  right: Pane | null;
  focused: Side;
  split: boolean;
  ratio: number;
  sidebar: boolean;
  width: number;
  drawerHeight: number;
  previewDock: Record<Side, boolean | null>;
  recent: Location[];
  list: boolean;
  folded: Section[];
};
interface Workspace extends Layout {
  places: Places;
  updates: boolean;
  settings: boolean;
  drawer: Drawer | null;
  closed: Tab[];
  focus: (side: Side) => void;
  select: (side: Side, id: number) => void;
  open: (side: Side, uri?: Location) => void;
  close: (side: Side, id: number) => void;
  duplicate: (side: Side, id: number) => void;
  moveTab: (side: Side, id: number, target: Side, before?: number) => void;
  closeOthers: (side: Side, id: number) => void;
  reopen: () => void;
  navigate: (side: Side, uri: Location) => void;
  go: (side: Side, direction: 'past' | 'future') => void;
  toggleSplit: () => void;
  openBeside: (side: Side, uri: Location) => void;
  toggleDrawer: (drawer: Drawer) => void;
  toggleSection: (section: Section) => void;
  patch: (
    change: Partial<
      Pick<
        Workspace,
        'width' | 'sidebar' | 'drawerHeight' | 'ratio' | 'recent' | 'list' | 'settings' | 'drawer'
      >
    >,
  ) => void;
}
const LIMIT = 64;
let sequence = 0;
const tab = (uri: Location): Tab => ({ id: ++sequence, uri, past: [], future: [] });
function pane(uris: Location[] = [HOME], index = 0): Pane {
  const tabs = uris.map(tab);
  return { tabs, selected: tabs[index]?.id ?? tabs[0].id };
}
export const current = (pane: Pane) =>
  pane.tabs.find((t) => t.id === pane.selected) ?? pane.tabs[0];
export const paneAt = (layout: Layout, side: Side) =>
  (side === 'right' && layout.right) || layout.left;
export const other = (side: Side): Side => (side === 'left' ? 'right' : 'left');

function initial(): Layout {
  return {
    left: pane(),
    right: null,
    focused: 'left',
    split: false,
    ratio: 50,
    sidebar: true,
    width: 212,
    drawerHeight: 200,
    previewDock: { left: null, right: null },
    recent: [],
    list: false,
    folded: [],
  };
}
function visited(recent: Location[], uri: Location) {
  if (uri.scheme === 'place' && !Object.hasOwn(folders, uri.id)) return recent;
  return [uri, ...recent.filter((old) => !same(uri, old))].slice(0, 12);
}

function replaceTab(p: Pane, updated: Tab): Pane {
  return { ...p, tabs: p.tabs.map((t) => (t.id === updated.id ? updated : t)) };
}

export const useWorkspace = create<Workspace>((set, get) => {
  function put(side: Side, next: Pane, extra: Partial<Workspace> = {}) {
    const sideChange = side === 'left' ? { left: next } : { right: next, split: true };
    set({ ...sideChange, focused: side, settings: false, ...extra });
  }
  function add(side: Side, next: Tab, restore = false) {
    const p = get()[side];
    if (p && p.tabs.length >= LIMIT) {
      toast.info('Close a tab before opening another.');
      return;
    }
    put(
      side,
      { tabs: [...(p?.tabs ?? []), next], selected: next.id },
      {
        recent: visited(get().recent, next.uri),
        ...(restore && { closed: get().closed.slice(1) }),
      },
    );
  }
  return {
    ...initial(),
    places: defaultPlaces,
    updates: false,
    settings: false,
    drawer: null,
    closed: [],
    patch: (change) => set(change),
    focus: (side) => {
      if (get().focused !== side && (side === 'left' || get().split)) set({ focused: side });
    },
    select: (side, id) => {
      const p = get()[side];
      if (p?.tabs.some((t) => t.id === id)) put(side, { ...p, selected: id });
    },
    open: (side, uri = HOME) => add(side, tab(uri)),
    duplicate: (side, id) => {
      const p = get()[side];
      const original = p?.tabs.find((t) => t.id === id);
      if (!p || !original) return;
      if (p.tabs.length >= LIMIT) {
        toast.info('Close a tab before opening another.');
        return;
      }
      const next = { ...original, id: ++sequence };
      const tabs = p.tabs.slice();
      tabs.splice(tabs.indexOf(original) + 1, 0, next);
      put(side, { tabs, selected: next.id }, { recent: visited(get().recent, next.uri) });
    },
    moveTab: (side, id, target, before) => {
      const s = get();
      const source = s[side];
      const dest = s[target];
      const item = source?.tabs.find((t) => t.id === id);
      if (!source || !item || before === id) return;
      if (dest && target !== side && dest.tabs.length >= LIMIT) {
        toast.info('Close a tab in the other pane first.');
        return;
      }
      const rest = source.tabs.filter((t) => t.id !== id);
      const tabs = target === side ? rest : [...(dest?.tabs ?? [])];
      const index = before == null ? tabs.length : tabs.findIndex((t) => t.id === before);
      if (index < 0) return;
      tabs.splice(index, 0, item);
      const next = { tabs, selected: id };
      if (target === side) {
        put(side, next);
        return;
      }
      // A pane also owns its editor tabs and the terminal's working directory.
      // Moving the last folder leaves those intact and creates a Home tab.
      const previous = rest.length
        ? {
            tabs: rest,
            selected:
              source.selected === id
                ? rest[Math.min(source.tabs.indexOf(item), rest.length - 1)].id
                : source.selected,
          }
        : pane();
      put(target, next, { [side]: previous, split: true });
    },
    closeOthers: (side, id) => {
      const s = get();
      const p = s[side];
      const saved = p?.tabs.find((t) => t.id === id);
      if (!p || !saved) return;
      const closed = [...p.tabs.filter((t) => t.id !== id).reverse(), ...s.closed].slice(0, 16);
      put(side, { tabs: [saved], selected: id }, { closed });
    },
    close: (side, id) => {
      const s = get();
      const p = s[side];
      if (!p) return;
      const i = p.tabs.findIndex((t) => t.id === id);
      if (i < 0) return;
      const closed = [p.tabs[i], ...s.closed].slice(0, 16);
      if (p.tabs.length === 1) {
        if (!s.split) {
          void closeWindow().catch((e) => toast.error(describeError(e), 'Could not close window'));
          return;
        }
        set({
          left: paneAt(s, other(side)),
          right: null,
          split: false,
          focused: 'left',
          closed,
          previewDock: { left: s.previewDock[other(side)], right: null },
        });
        return;
      }
      const tabs = p.tabs.filter((t) => t.id !== id);
      const selected = p.selected === id ? (tabs[i] ?? tabs[i - 1]).id : p.selected;
      put(side, { tabs, selected }, { closed });
    },
    reopen: () => {
      const last = get().closed[0];
      if (last) add(get().focused, last, true);
    },
    navigate: (side, uri) => {
      const p = paneAt(get(), side);
      const t = current(p);
      if (same(t.uri, uri)) {
        set({ settings: false, focused: side });
        return;
      }
      const updated = { ...t, uri, past: [t.uri, ...t.past].slice(0, 64), future: [] };
      put(side, replaceTab(p, updated), { recent: visited(get().recent, uri) });
    },
    go: (side, direction) => {
      const p = paneAt(get(), side);
      const t = current(p);
      const [uri, ...rest] = t[direction];
      if (!uri) return;
      const inverse = direction === 'past' ? 'future' : 'past';
      put(side, replaceTab(p, { ...t, uri, [direction]: rest, [inverse]: [t.uri, ...t[inverse]] }));
    },
    toggleSplit: () => {
      const s = get();
      if (s.split) {
        // Keep the focused pane in view. The other pane stays intact until reopened.
        set({
          left: paneAt(s, s.focused),
          right: paneAt(s, other(s.focused)),
          previewDock: { left: s.previewDock[s.focused], right: s.previewDock[other(s.focused)] },
          focused: 'left',
          split: false,
        });
      } else {
        set({ right: s.right ?? pane([current(s.left).uri]), split: true, settings: false });
      }
    },
    openBeside: (side, uri) => {
      const target = other(side);
      if (!get()[target]) put(target, pane([uri]), { recent: visited(get().recent, uri) });
      else {
        set({ split: true });
        get().navigate(target, uri);
      }
    },
    toggleDrawer: (drawer) => set((s) => ({ drawer: s.drawer === drawer ? null : drawer })),
    toggleSection: (section) =>
      set((s) => ({
        folded: s.folded.includes(section)
          ? s.folded.filter((f) => f !== section)
          : [...s.folded, section],
      })),
  };
});

// Persist compact layouts only. Navigation stacks, closed tabs, search text and open
// dialogs live only as long as this webview. The native side owns the window identity.
export function snapshot(s: Layout) {
  const savePane = (p: Pane) => ({
    uris: p.tabs.map((t) => t.uri),
    index: p.tabs.findIndex((t) => t.id === p.selected),
  });
  return JSON.stringify({
    version: 1,
    left: savePane(s.left),
    right: s.right && savePane(s.right),
    split: s.split,
    focused: s.focused,
    ratio: s.ratio,
    sidebar: s.sidebar,
    width: s.width,
    drawerHeight: s.drawerHeight,
    previewDock: s.previewDock,
    recent: s.recent,
    list: s.list,
    folded: s.folded,
  });
}

function bounded(value: unknown, min: number, max: number, fallback: number) {
  return typeof value === 'number' && Number.isFinite(value)
    ? Math.min(max, Math.max(min, value))
    : fallback;
}

export function restore(json: string, places: Places): Layout {
  const blank = initial();
  try {
    const saved = JSON.parse(json);
    if (saved?.version !== 1) return blank;
    const valid = (uri: unknown): uri is Location => isLocation(uri, places);
    const read = (data: { uris?: unknown; index?: unknown } | null) => {
      if (!Array.isArray(data?.uris)) return null;
      const uris = data.uris.slice(0, LIMIT).filter(valid);
      return uris.length ? pane(uris, typeof data.index === 'number' ? data.index : 0) : null;
    };
    const right = read(saved.right);
    const split = right !== null && saved.split === true;
    return {
      left: read(saved.left) ?? blank.left,
      right,
      split,
      focused: split && saved.focused === 'right' ? 'right' : 'left',
      ratio: bounded(saved.ratio, 25, 75, 50),
      width: bounded(saved.width, 168, 340, blank.width),
      drawerHeight: bounded(saved.drawerHeight, 110, 550, blank.drawerHeight),
      previewDock: {
        left: typeof saved.previewDock?.left === 'boolean' ? saved.previewDock.left : null,
        right: typeof saved.previewDock?.right === 'boolean' ? saved.previewDock.right : null,
      },
      recent: Array.isArray(saved.recent) ? saved.recent.filter(valid).slice(0, 12) : [],
      sidebar: saved.sidebar !== false,
      list: saved.list === true,
      folded: Array.isArray(saved.folded)
        ? saved.folded.filter(
            (s: unknown) =>
              typeof s === 'string' &&
              ['favorites', 'locations', 'quick', 'recent', 'workspaces'].includes(s),
          )
        : [],
    };
  } catch {
    return blank;
  }
}

export function persistLayout() {
  let last = snapshot(useWorkspace.getState());
  return useWorkspace.subscribe((state) => {
    const json = snapshot(state);
    if (json === last) return;
    last = json;
    void saveWorkspace(json).catch((err) =>
      toast.error(describeError(err), 'Could not save the window layout'),
    );
  });
}
