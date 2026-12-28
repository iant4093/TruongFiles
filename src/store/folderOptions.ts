import { create } from 'zustand';
import { defaults, type Display, type View, type Sort } from '../lib/files';
import { getSetting, setSetting } from '../lib/appSettings';
import type { VfsUri } from '../lib/vfsUri';

export const views: readonly (readonly [View, string])[] = [
  ['details', 'Details'],
  ['list', 'List'],
  ['small', 'Small icons'],
  ['medium', 'Medium icons'],
  ['large', 'Large icons'],
  ['extra', 'Extra large icons'],
  ['gallery', 'Gallery'],
];
export const columns: readonly (readonly [Sort, string])[] = [
  ['name', 'Name'],
  ['modified_ms', 'Date modified'],
  ['type', 'Type'],
  ['size', 'Size'],
];

type SavedDisplay = Omit<Display, 'filter'>;
type FolderOptions = {
  view: View;
  thumbnails: boolean;
  remember: boolean;
  saved: [string, SavedDisplay][];
};
const initial: FolderOptions = { view: 'details', thumbnails: true, remember: true, saved: [] };
export const useFolderOptions = create<FolderOptions>(() => initial);
const isView = (v: unknown): v is View => views.some(([value]) => value === v);
const isSort = (v: unknown): v is Sort => columns.some(([value]) => value === v);

function readOptions(raw: unknown): FolderOptions {
  if (!raw || typeof raw !== 'object') return initial;
  const input = raw as Partial<FolderOptions>;
  const saved: FolderOptions['saved'] = [];
  if (input.remember !== false && Array.isArray(input.saved)) {
    for (const item of input.saved.slice(0, 40)) {
      if (!Array.isArray(item) || typeof item[0] !== 'string' || !item[1]) continue;
      const { view, sort, desc, hidden, foldersFirst } = item[1];
      if (
        isView(view) &&
        isSort(sort) &&
        typeof desc === 'boolean' &&
        typeof hidden === 'boolean' &&
        typeof foldersFirst === 'boolean'
      ) {
        saved.push([item[0], { view, sort, desc, hidden, foldersFirst }]);
      }
    }
  }
  return {
    view: isView(input.view) ? input.view : initial.view,
    thumbnails: input.thumbnails !== false,
    remember: input.remember !== false,
    saved,
  };
}

let channel: BroadcastChannel | undefined;
export function loadFolderOptions() {
  useFolderOptions.setState(readOptions(getSetting('browsing', null)));
  channel?.close();
  try {
    channel = new BroadcastChannel('truongfiles.browsing');
    channel.onmessage = (event) => useFolderOptions.setState(readOptions(event.data));
  } catch {
    // On older web views another window sees new options when it opens.
    channel = undefined;
  }
  return () => {
    channel?.close();
    channel = undefined;
  };
}

export function setFolderOptions(changes: Partial<FolderOptions>) {
  const next = { ...useFolderOptions.getState(), ...changes };
  if (!next.remember) next.saved = [];
  // The settings store accepts 16 KiB per value. Bound the paths as well as the count.
  const bytes = new TextEncoder();
  while (next.saved.length && bytes.encode(JSON.stringify(next)).length > 14 * 1024) {
    next.saved = next.saved.slice(0, -1);
  }
  useFolderOptions.setState(next);
  channel?.postMessage(next);
  setSetting('browsing', next, { now: true });
}

export function folderDisplay(uri: VfsUri): Display {
  const { view, saved } = useFolderOptions.getState();
  const key = JSON.stringify(uri);
  const stored = saved.find(([id]) => id === key)?.[1];
  return { ...defaults, view, ...stored, filter: '' };
}

export function rememberDisplay(
  uri: VfsUri,
  { view, sort, desc, hidden, foldersFirst }: SavedDisplay,
) {
  const options = useFolderOptions.getState();
  if (!options.remember) return;
  const id = JSON.stringify(uri);
  if (new TextEncoder().encode(id).length > 6000) return;
  const saved: FolderOptions['saved'] = [
    [id, { view, sort, desc, hidden, foldersFirst }],
    ...options.saved.filter(([key]) => key !== id).slice(0, 39),
  ];
  setFolderOptions({ saved });
}
