import { readWithPassword } from './archiveAccess';
import { create } from 'zustand';
import { useEffect } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { getCurrentWindow } from '@tauri-apps/api/window';
import type { EditorState, Text } from '@codemirror/state';
import { useWorkspace, current, type Side } from './panesStore';
import { useBrowser } from './browser';
import { confirmAction, toast } from './feedback';
import { choosePath } from './search';
import { describeError, native } from '../lib/ipc';
import { HOME, same, locationName, onMac, type VfsUri } from '../lib/vfsUri';

type Source = {
  content: string;
  encoding: 'utf8' | 'utf8_bom' | 'utf16_le' | 'utf16_be';
  eol: 'lf' | 'crlf' | 'cr';
  mixed: boolean;
  size: number;
  version: string;
};
type Backing = {
  state: EditorState | null;
  initial: string;
  baseline: Text | null;
  scroll: number;
};
export interface BufferTab {
  id: number;
  side: Side;
  uri: VfsUri | null;
  name: string;
  model: Backing;
  eol: Source['eol'];
  encoding: Source['encoding'];
  original: { eol: Source['eol']; encoding: Source['encoding'] };
  mixed: boolean;
  version: string | null;
  size: number;
  dirty: boolean;
  saving: boolean;
  reloading: boolean;
  external: boolean;
  language: string;
  wrap: boolean;
  compare: { name: string; content: string } | null;
}

type Editors = { tabs: BufferTab[]; left: number | null; right: number | null };
export const useEditors = create<Editors>(() => ({ tabs: [], left: null, right: null }));
const get = useEditors.getState;
let serial = 0;
let untitled = 0;

export function currentEditor(side: Side, state = get()) {
  return state.tabs.find((t) => t.id === state[side]);
}

export function languageFor(name: string) {
  const ext = name.toLowerCase().split('.').pop() ?? '';
  return (
    (
      {
        js: 'JavaScript',
        mjs: 'JavaScript',
        cjs: 'JavaScript',
        jsx: 'JavaScript',
        ts: 'TypeScript',
        tsx: 'TypeScript',
        py: 'Python',
        pyw: 'Python',
        rs: 'Rust',
        json: 'JSON',
        jsonc: 'JSON',
        html: 'HTML',
        htm: 'HTML',
        xml: 'XML',
        svg: 'XML',
        css: 'CSS',
        cpp: 'C++',
        cc: 'C++',
        h: 'C++',
        c: 'C++',
        hpp: 'C++',
        yml: 'YAML',
        yaml: 'YAML',
        md: 'Markdown',
        mdx: 'Markdown',
        sql: 'SQL',
      } as Record<string, string>
    )[ext] ?? 'Plain text'
  );
}

export function activateEditor(side: Side, id: number | null) {
  useEditors.setState({ [side]: id });
  useWorkspace.getState().focus(side);
}
export function patchEditor(id: number, patch: Partial<BufferTab>) {
  useEditors.setState((s) => ({ tabs: s.tabs.map((t) => (t.id === id ? { ...t, ...patch } : t)) }));
}

export function isDirty(t: BufferTab) {
  const { state, baseline } = t.model;
  return (
    t.eol !== t.original.eol ||
    t.encoding !== t.original.encoding ||
    Boolean(state && baseline && !state.doc.eq(baseline))
  );
}

function insert(side: Side, name: string, uri: VfsUri | null, doc?: Source, active = true) {
  const eol = doc?.eol ?? (onMac ? 'lf' : 'crlf');
  const encoding = doc?.encoding ?? 'utf8';
  const tab: BufferTab = {
    id: ++serial,
    name,
    side,
    uri,
    model: { state: null, initial: doc?.content ?? '', baseline: null, scroll: 0 },
    eol,
    encoding,
    original: { eol, encoding },
    mixed: doc?.mixed ?? false,
    version: doc?.version ?? null,
    size: doc?.size ?? 0,
    language: languageFor(name),
    dirty: false,
    saving: false,
    reloading: false,
    external: false,
    wrap: false,
    compare: null,
  };
  useEditors.setState((s) => ({ tabs: [...s.tabs, tab], ...(active && { [side]: tab.id }) }));
  if (active) useWorkspace.getState().focus(side);
  return tab;
}
export function scratch(side: Side) {
  return insert(side, 'Untitled ' + ++untitled + '.txt', null);
}
function title(uri: VfsUri) {
  return locationName(uri, useWorkspace.getState().places);
}
async function readText(uri: VfsUri) {
  return readWithPassword(uri, async (password) => {
    try {
      return await invoke<Source>('editor_read', { uri, allowLarge: false, password });
    } catch (e) {
      if (e && typeof e === 'object' && 'code' in e && e.code === 'large_file') {
        if (await confirmAction('Open this large file?', 'Open', describeError(e), 'primary'))
          return await invoke<Source>('editor_read', { uri, allowLarge: true, password });
        return null;
      }
      throw e;
    }
  });
}
// Reads from a share or a cloud account can finish long after a later click.
// Preserve the original pane when it moves and never steal focus from another tab.
const lastOpen = new WeakMap<object, symbol>();
const lastComparison = new WeakMap<Backing, symbol>();
export async function editFile(side: Side, uri: VfsUri) {
  const workspace = useWorkspace.getState();
  const pane = workspace[side];
  if (!pane) return;
  const origin = current(pane);
  const token = Symbol();
  lastOpen.set(origin, token);
  const selected = get()[side];
  const opened = (where: Side) =>
    get().tabs.find((t) => t.side === where && t.uri && same(t.uri, uri));
  const tab = opened(side);
  if (tab) {
    activateEditor(side, tab.id);
    return;
  }
  try {
    const doc = await readText(uri);
    if (!doc) return;
    const latest = useWorkspace.getState();
    const owner = (['left', 'right'] as const).find((key) =>
      latest[key]?.tabs.some((t) => t.id === origin.id),
    );
    if (!owner) return;
    const active =
      current(latest[owner]!) === origin &&
      lastOpen.get(origin) === token &&
      get()[owner] === selected &&
      (owner === side ? workspace.focused === latest.focused : latest.focused === owner) &&
      (owner === 'left' || latest.split) &&
      !latest.settings;
    const again = opened(owner);
    if (!again) insert(owner, title(uri), uri, doc, active);
    else if (active) activateEditor(owner, again.id);
  } catch (e) {
    toast.error(describeError(e), 'Could not open file');
  }
}
export async function compareSelection(side: Side, a: VfsUri, b: VfsUri) {
  await editFile(side, a);
  const first = currentEditor(side);
  if (first?.uri && same(first.uri, a)) await compareFile(first, b);
}
export async function compareFile(tab: BufferTab, uri?: VfsUri) {
  const token = Symbol();
  lastComparison.set(tab.model, token);
  const relevant = () =>
    lastComparison.get(tab.model) === token &&
    get().tabs.some(
      (t) => t.id === tab.id && t.model === tab.model && !t.reloading && t.version === tab.version,
    );
  try {
    const file = uri ?? (await choosePath(false));
    if (!file || !relevant()) return;
    const doc = await readText(file);
    if (doc && relevant()) {
      const name = title(file) + (tab.uri && same(file, tab.uri) ? ' · saved version' : '');
      patchEditor(tab.id, { compare: { name, content: doc.content } });
    }
  } catch (e) {
    if (relevant()) toast.error(describeError(e), 'Could not compare files');
  }
}
export async function reloadEditor(id: number) {
  const tab = get().tabs.find((t) => t.id === id);
  if (!tab?.uri || tab.saving || tab.reloading) return;
  const snapshot = tab.model.state?.doc;
  const initial = tab.model.initial;
  lastComparison.delete(tab.model);
  patchEditor(id, { reloading: true });
  try {
    if (
      tab.dirty &&
      !(await confirmAction(
        'Discard edits to “' + tab.name + '”?',
        'Discard and reload',
        'The latest saved version will replace this tab. Save a copy first to keep your edits.',
      ))
    )
      return;
    const doc = await readText(tab.uri);
    const latest = get().tabs.find((t) => t.id === id);
    if (!latest || !doc) return;
    if (
      latest.model !== tab.model ||
      snapshot !== latest.model.state?.doc ||
      initial !== latest.model.initial ||
      latest.encoding !== tab.encoding ||
      latest.eol !== tab.eol
    ) {
      toast.info('The tab changed while reloading. Your edits were kept.');
      return;
    }
    const { content, version, size, mixed, eol, encoding } = doc;
    patchEditor(id, {
      model: { state: null, initial: content, baseline: null, scroll: tab.model.scroll },
      original: { eol, encoding },
      eol,
      encoding,
      version,
      size,
      mixed,
      compare: null,
      dirty: false,
      external: false,
    });
  } catch (e) {
    toast.error(describeError(e), 'Could not reload ' + tab.name);
  } finally {
    patchEditor(id, { reloading: false });
  }
}
export async function saveEditor(id: number, saveAs = false): Promise<boolean> {
  const tab = get().tabs.find((t) => t.id === id);
  if (!tab || tab.saving || tab.reloading) return false;
  patchEditor(id, { saving: true });
  let sameDocument = false;
  try {
    let { uri, version } = tab;
    if (!uri || saveAs || uri.scheme === 'archive') {
      const target = await invoke<{ uri: VfsUri; version: string | null } | null>(
        'editor_save_as',
        { name: tab.name },
      );
      if (!target) return false;
      uri = target.uri;
      if (
        (!tab.uri || !same(tab.uri, uri)) &&
        get().tabs.some((other) => other.id !== id && other.uri && same(other.uri, target.uri))
      ) {
        toast.info('That file is open in another tab. Close it or choose a different name.');
        return false;
      }
      version = tab.uri && same(tab.uri, uri) ? tab.version : target.version;
      if (
        version &&
        (!tab.uri || !same(tab.uri, uri)) &&
        !(await confirmAction(
          'Replace “' + title(uri) + '”?',
          'Replace',
          'The existing file will be replaced with the current editor contents.',
        ))
      )
        return false;
    }
    const { model, eol, encoding } = tab;
    if (
      tab.mixed &&
      !(await confirmAction(
        'Normalize line endings?',
        'Save',
        'This file uses mixed line endings. Saving will convert all lines to ' +
          eol.toUpperCase() +
          '.',
        'primary',
      ))
    )
      return false;
    const snapshot = model.state?.doc;
    const request = { uri, version, encoding, eol, content: snapshot?.toString() ?? model.initial };
    sameDocument = !!tab.uri && same(tab.uri, uri);
    const result = await invoke<{ version: string; size: number }>('editor_write', { request });
    const latest = get().tabs.find((t) => t.id === id);
    if (!latest) return true;
    model.baseline = snapshot ?? model.baseline;
    const name = title(uri);
    const original = { eol, encoding };
    patchEditor(id, {
      ...result,
      uri,
      name,
      original,
      dirty: isDirty({ ...latest, original }),
      mixed: false,
      external: false,
      language: latest.language === 'Plain text' ? languageFor(name) : latest.language,
    });
    useBrowser.getState().refresh();
    return true;
  } catch (e) {
    if (sameDocument && e && typeof e === 'object' && 'code' in e && e.code === 'conflict') {
      patchEditor(id, { external: true });
      if (currentEditor(tab.side)?.id === id || useClosing.getState().request) return false;
    }
    toast.error(describeError(e), 'Could not save ' + tab.name);
    return false;
  } finally {
    patchEditor(id, { saving: false });
  }
}
type CloseRequest = { ids: number[]; window: boolean };
export const useClosing = create<{ request: CloseRequest | null }>(() => ({ request: null }));
// A pane always owns at least one file view for navigation and shell CWD.
// Closing its last folder should not close the window while text tabs remain.
export function closeFileTab(side: Side, id: number) {
  const s = useWorkspace.getState();
  const pane = s[side];
  const available =
    currentEditor(side) ??
    get()
      .tabs.filter((t) => t.side === side)
      .at(-1);
  if (pane?.tabs.length === 1 && pane.selected === id && available) {
    s.navigate(side, HOME);
    activateEditor(side, available.id);
    return;
  }
  s.close(side, id);
}
export function closeEditor(id: number) {
  const tab = get().tabs.find((t) => t.id === id);
  if (!tab || tab.saving) return;
  if (tab.dirty) useClosing.setState({ request: { ids: [id], window: false } });
  else removeTab(tab);
}
function removeTab(tab: BufferTab) {
  const { id } = tab;
  useEditors.setState((s) => {
    const tabs = s.tabs.filter((t) => t.id !== id);
    const next =
      s[tab.side] === id
        ? (tabs.filter((t) => t.side === tab.side).at(-1)?.id ?? null)
        : s[tab.side];
    return { tabs, [tab.side]: next };
  });
}

async function closeWindow() {
  await invoke('editor_dirty', { dirty: false });
  await getCurrentWindow().close();
}
export async function finishClosing(discard: boolean) {
  const { request } = useClosing.getState();
  if (!request) return;
  const tabs = get().tabs.filter((t) => request.ids.includes(t.id));
  if (tabs.some((t) => t.saving || (!discard && t.dirty))) return;
  for (const tab of tabs) if (!request.window || tab.dirty) removeTab(tab);
  useClosing.setState({ request: null });
  if (request.window && !get().tabs.some((t) => t.dirty || t.saving)) {
    try {
      await closeWindow();
    } catch (e) {
      toast.error(describeError(e));
    }
  }
}

export function useEditorEvents() {
  useEffect(() => {
    const unsub = useWorkspace.subscribe((s, prev) => {
      const editors = get();
      if (prev.split && !s.split && !s.right) {
        useEditors.setState({
          left: s.left === prev.right ? editors.right : editors.left,
          right: null,
          tabs: editors.tabs.map((t) => ({ ...t, side: 'left' })),
        });
        return;
      }
      if (prev.split && !s.split && s.left === prev.right) {
        useEditors.setState({
          left: editors.right,
          right: editors.left,
          tabs: editors.tabs.map((t) => ({ ...t, side: t.side === 'left' ? 'right' : 'left' })),
        });
        return;
      }
      for (const side of ['left', 'right'] as const) {
        const before = prev[side],
          after = s[side];
        if (editors[side] && before && after && current(before) !== current(after))
          useEditors.setState({ [side]: null });
      }
    });
    if (!native()) return unsub;
    let any = false,
      asking = false;
    const sync = () => {
      const dirty = get().tabs.some((t) => t.dirty || t.saving);
      if (dirty !== any) {
        any = dirty;
        void invoke('editor_dirty', { dirty }).catch(() => {
          any = !dirty;
        });
      }
    };
    sync();
    const stop = useEditors.subscribe(sync);
    const close = listen('editor:request-close', async () => {
      if (asking) return;
      if (get().tabs.some((t) => t.saving)) {
        toast.info('Wait for your file to finish saving.');
        return;
      }
      asking = true;
      try {
        const ids = get()
          .tabs.filter((t) => t.dirty)
          .map((t) => t.id);
        if (ids.length) useClosing.setState({ request: { ids, window: true } });
        else await closeWindow();
      } catch (e) {
        toast.error(describeError(e));
      } finally {
        asking = false;
      }
    });
    return () => {
      unsub();
      stop();
      void close.then((f) => f());
    };
  }, []);
}
