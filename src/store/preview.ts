import { entryIndex, nameAt } from '../lib/selection';
import { create } from 'zustand';
import { useWorkspace, type Side } from './panesStore';
import { pick, cleared, type Table, useBrowser } from './browser';
import type { FileEntry } from '../lib/files';
import { same, type VfsUri } from '../lib/vfsUri';
import { extension } from '../lib/ordering';
import { audio, images, movies } from '../lib/media';

export type Viewing = { file: FileEntry; side: Side; folder: VfsUri | null };
type State = { current: Viewing | null };
export const usePreview = create<State>(() => ({
  current: null,
}));
export function canPreview(f: FileEntry) {
  return !f.is_dir && !f.is_symlink && !f.online_only && !f.is_archive;
}
export function mediaFile(f: FileEntry) {
  const ext = extension(f.name);
  return canPreview(f) && (images.has(ext) || movies.has(ext) || audio.has(ext) || ext === 'pdf');
}
// The backend still checks actual bytes. Keep unknown and extensionless
// text editable, including .ts files, which can also contain MPEG streams.
const binary = new Set([
  'pdf',
  'parquet',
  'doc',
  'docx',
  'xlsx',
  'xls',
  'ppt',
  'pptx',
  'exe',
  'msi',
  'dll',
  'dmg',
  'iso',
  'woff',
  'woff2',
  'ttf',
  'otf',
  'sqlite',
  'sqlite3',
]);
export function canEditText(f: FileEntry) {
  const ext = extension(f.name);
  return (
    canPreview(f) &&
    !binary.has(ext) &&
    !images.has(ext) &&
    !audio.has(ext) &&
    (!movies.has(ext) || ext === 'ts')
  );
}
export const docked = (side: Side, table: Table | null) =>
  useWorkspace.getState().previewDock[side] ?? table?.display.view === 'gallery';
export function togglePreviewPane(side: Side) {
  const next = !docked(side, useBrowser.getState()[side]);
  useWorkspace.setState((s) => ({ previewDock: { ...s.previewDock, [side]: next } }));
}
export function openPreview(side: Side, file: FileEntry) {
  if (!canPreview(file)) return;
  const folder = useBrowser.getState()[side]?.uri ?? null;
  usePreview.setState({ current: { file, side, folder } });
}
export const closePreview = () => usePreview.setState({ current: null });
export function adjacent(viewing: Viewing, table: Table | null, direction: 1 | -1) {
  if (!table || !viewing.folder || !same(viewing.folder, table.uri)) return null;
  const position = entryIndex(table.items, viewing.file.name);
  if (position === -1) return null;
  for (let i = position + direction; i >= 0 && i < table.items.length; i += direction) {
    if (
      canPreview(table.items[i]) &&
      (table.selection.names.size <= 1 || table.selection.names.has(table.items[i].name))
    )
      return i;
  }
  return null;
}
export function stepPreview(direction: 1 | -1) {
  const viewing = usePreview.getState().current;
  if (!viewing) return;
  const table = useBrowser.getState()[viewing.side];
  const i = adjacent(viewing, table, direction);
  if (!table || i === null) return;
  const file = table.items[i];
  if (table.selection.names.size <= 1) table.setSelection(pick(table.items, cleared(), i));
  else table.setSelection({ ...table.selection, active: nameAt(table.items, i) ?? file.name });
  table.scrollToItem?.(i);
  openPreview(viewing.side, file);
}
let request = Date.now() * 1000;
export function previewId() {
  return ++request;
}
