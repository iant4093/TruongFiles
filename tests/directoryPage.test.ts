import { expect, it } from 'vitest';
import { unpackPage } from '../src/lib/directoryPage';
import type { VfsUri } from '../src/lib/vfsUri';

it('unpacks the native directory-page contract without normalizing provider paths or data', () => {
  const outer: VfsUri = { scheme: 'local', path: '/a.zip' };
  const pairs: [VfsUri, VfsUri][] = [
    [
      { scheme: 'local', path: 'C:\\Test\\' },
      { scheme: 'local', path: 'C:\\Test\\Ảnh 📷.zip' },
    ],
    [
      { scheme: 'local', path: '\\\\host\\share\\a\\' },
      { scheme: 'local', path: '\\\\host\\share\\a\\Ảnh 📷.zip' },
    ],
    [
      { scheme: 'local', path: '/tmp/' },
      { scheme: 'local', path: '/tmp/Ảnh 📷.zip' },
    ],
    [
      { scheme: 'cloud', remote: 'Drive', path: '' },
      { scheme: 'cloud', remote: 'Drive', path: 'Ảnh 📷.zip' },
    ],
    [
      { scheme: 'wsl', distro: 'Ubuntu', linux_path: '/home/' },
      { scheme: 'wsl', distro: 'Ubuntu', linux_path: '/home/Ảnh 📷.zip' },
    ],
    [
      { scheme: 'archive', outer, inner_path: 'photos/' },
      { scheme: 'archive', outer, inner_path: 'photos/Ảnh 📷.zip' },
    ],
  ];
  for (const [base, uri] of pairs) {
    const entries = unpackPage({
      base,
      rows: [
        ['Ảnh 📷.zip', 42, 4294967297, 1700000000000, 'application/zip'],
        ['Folder', 21, null, null, null],
      ],
    });
    expect(entries[0]).toEqual({
      uri,
      name: 'Ảnh 📷.zip',
      is_dir: false,
      is_archive: true,
      is_symlink: false,
      size: 4294967297,
      modified_ms: 1700000000000,
      mime_hint: 'application/zip',
      hidden: true,
      readonly: false,
      online_only: true,
    });
    expect(entries[1]).toMatchObject({
      name: 'Folder',
      is_dir: true,
      is_archive: false,
      is_symlink: true,
      size: null,
      modified_ms: null,
      mime_hint: null,
      hidden: false,
      readonly: true,
      online_only: false,
    });
    expect(unpackPage(entries)).toBe(entries);
  }
});
