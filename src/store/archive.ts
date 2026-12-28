import type { Policy } from './fileActions';
import { fileStem as base } from '../lib/ordering';
import { locationName } from '../lib/vfsUri';
import { create } from 'zustand';
import { type VfsUri, parentOf } from '../lib/vfsUri';
import { type FileEntry } from '../lib/files';
import { useWorkspace } from './panesStore';
import { enqueue } from './jobsStore';
import { toast } from './feedback';

type Plan = {
  kind: 'compress' | 'extract' | 'selection';
  files: Pick<FileEntry, 'uri' | 'name' | 'encrypted'>[];
  folder: VfsUri;
  name: string;
  format: string;
};
export const useArchive = create<{ plan: Plan | null }>(() => ({ plan: null }));
export { archivePassword, rememberPassword } from './archiveAccess';
export { base };
export function archiveName(name: string, format: string) {
  return name.toLowerCase().endsWith(format) ? name : name + format;
}
export function compress(files: FileEntry[], folder: VfsUri, format: string) {
  useArchive.setState({
    plan: {
      kind: 'compress',
      files,
      folder,
      name: files.length === 1 ? base(files[0].name) : 'Archive',
      format,
    },
  });
}
export function extractAll(uri: VfsUri) {
  if (uri.scheme !== 'archive') return;
  const places = useWorkspace.getState().places;
  const folder = parentOf(uri.outer, places);
  if (!folder || folder.scheme === 'place') return;
  extract({ uri: uri.outer, name: locationName(uri.outer, places) }, folder);
}
export function extract(file: Pick<FileEntry, 'uri' | 'name'>, folder: VfsUri, here = false) {
  useArchive.setState({
    plan: { kind: 'extract', files: [file], folder, name: here ? '' : base(file.name), format: '' },
  });
}
export function extractSelected(files: FileEntry[]) {
  const uri = files[0]?.uri;
  if (uri?.scheme !== 'archive') return;
  const folder = parentOf(uri.outer, useWorkspace.getState().places);
  if (!folder || folder.scheme === 'place') return;
  useArchive.setState({ plan: { kind: 'selection', files, folder, name: '', format: '' } });
}
export async function archiveSubmit(
  plan: Plan,
  dest: VfsUri,
  name: string,
  format: string,
  level: number,
  secret: string,
  conflict: Policy = 'auto_rename',
  reviewed: string[] = [],
) {
  const sources = plan.files.map((file) => file.uri);
  const password = secret || null;
  const request =
    plan.kind === 'compress'
      ? {
          action: 'compress',
          sources,
          dest,
          name: archiveName(name, format),
          ...(conflict === 'overwrite' ? { reviewed } : {}),
          level,
          password,
          conflict,
        }
      : { action: 'extract', source: sources[0], dest, folder: name || null, password, conflict };
  const accepted =
    plan.kind === 'selection'
      ? await enqueue('job_transfer', {
          request: { sources, dest, mode: 'copy', conflict, password },
        })
      : await enqueue('job_archive', { request }, (a) => {
          if (a.status === 'done') {
            const detail =
              a.detail || (plan.kind === 'extract' ? 'Archive extracted.' : 'Archive created.');
            if (detail.startsWith('Skipped')) toast.info(detail);
            else toast.success(detail);
          }
        });
  if (accepted != null && useArchive.getState().plan === plan) useArchive.setState({ plan: null });
  return accepted != null;
}
