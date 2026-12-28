import { create } from 'zustand';
import type { FileEntry } from '../lib/files';
import type { VfsUri } from '../lib/vfsUri';
import { formats, suffix, type Target } from '../lib/media';
import type { Policy } from './fileActions';
import { enqueue } from './jobsStore';
import { toast } from './feedback';

type Plan = { files: FileEntry[]; folder: VfsUri; target: Target; options: Target[] };
export const useConvert = create<{ plan: Plan | null }>(() => ({ plan: null }));
export const closeConvert = () => useConvert.setState({ plan: null });
export function conversionRequest(
  files: FileEntry[],
  dest: VfsUri,
  target: Target,
  quality = 85,
  edge: number | null = null,
  stem: string | null = null,
  conflict: Policy = 'auto_rename',
) {
  return {
    sources: files.map((f) => f.uri),
    dest,
    target_format: target,
    quality,
    max_dimension: edge,
    name: stem === null ? null : stem.trim() + '.' + suffix(target),
    conflict,
  };
}
export type Conversion = ReturnType<typeof conversionRequest>;
export async function queueConvert(plan: Conversion, reviewed: string[] = []) {
  const accepted = await enqueue('job_convert', { request: { ...plan, reviewed } }, (a) => {
    if (a.status === 'done') toast.success(a.detail || 'Conversion complete.');
  });
  return accepted != null;
}
export function convertTo(files: FileEntry[], folder: VfsUri, target?: Target) {
  const options = formats(files);
  const initial = target ?? options[0];
  if (!options.includes(initial)) return;
  if (target === 'discord') {
    void queueConvert(conversionRequest(files, folder, target));
    return;
  }
  useConvert.setState({ plan: { files, folder, target: initial, options } });
}
