import type { FileEntry } from './files';
import type { VfsUri } from './vfsUri';

// Paired with src-tauri/src/browser/page.rs. The base comes directly from the
// provider, including the trailing separator and any enclosing archive.
type Row = [
  name: string,
  flags: number,
  size: number | null,
  modified: number | null,
  mime: string | null,
];
export type DirectoryPage = FileEntry[] | { base: VfsUri; rows: Row[] };

function entryUri(base: VfsUri, name: string): VfsUri {
  switch (base.scheme) {
    case 'local':
      return { scheme: 'local', path: base.path + name };
    case 'cloud':
      return { scheme: 'cloud', remote: base.remote, path: base.path + name };
    case 'wsl':
      return { scheme: 'wsl', distro: base.distro, linux_path: base.linux_path + name };
    case 'archive':
      return { scheme: 'archive', outer: base.outer, inner_path: base.inner_path + name };
  }
}

export function unpackPage(page: DirectoryPage): FileEntry[] {
  if (Array.isArray(page)) return page;
  return page.rows.map(([name, flags, size, modified_ms, mime_hint]) => ({
    uri: entryUri(page.base, name),
    name,
    is_dir: !!(flags & 1),
    is_archive: !!(flags & 2),
    is_symlink: !!(flags & 4),
    size,
    modified_ms,
    mime_hint,
    hidden: !!(flags & 8),
    readonly: !!(flags & 16),
    online_only: !!(flags & 32),
    ...((flags & 64) !== 0 && { encrypted: true }),
  }));
}
