import { create } from 'zustand';
import type { FileEntry } from '../lib/files';
import { toast } from './feedback';

export type Counter = { start: number; width: number; first: boolean; separator: string };
export type RenameRule = {
  find: string;
  replace: string;
  prefix: string;
  suffix: string;
  regex: boolean;
  match_case: boolean;
  include_extension: boolean;
  counter: Counter | null;
  case: 'keep' | 'upper' | 'lower';
};
export const initialRule: RenameRule = {
  find: '',
  replace: '',
  regex: false,
  match_case: false,
  prefix: '',
  suffix: '',
  counter: null,
  case: 'keep',
  include_extension: false,
};
export type RenamePlan = {
  revision: string;
  rows: { from: string; to: string; issue: string | null }[];
  changed: number;
  conflicts: number;
};
export const useBatch = create<{ files: FileEntry[] | null }>(() => ({ files: null }));
export const canRenameMany = (items: FileEntry[]) =>
  items.length >= 2 &&
  items.length <= 10000 &&
  items.every(
    (f) => !f.is_symlink && !f.online_only && (f.uri.scheme === 'local' || f.uri.scheme === 'wsl'),
  );
export function batchRename(files: FileEntry[]) {
  if (canRenameMany(files)) useBatch.setState({ files });
  else toast.info('Select 2 to 10,000 local items. Links and online-only files are excluded.');
}
export const closeBatch = () => useBatch.setState({ files: null });
