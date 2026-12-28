// @vitest-environment node
import { expect, it } from 'vitest';
import { confirmVersion, manifest, platformAssets } from '../scripts/release.mjs';

it('keeps the updater artifact names and URLs in step with the shared workflow', () => {
  for (const [os, arch, key, name] of [
    ['win32', 'x64', 'windows-x86_64', 'TruongFiles-Windows-Setup.exe'],
    ['darwin', 'arm64', 'darwin-aarch64', 'TruongFiles-macOS.app.tar.gz'],
    ['darwin', 'x64', 'darwin-x86_64', 'TruongFiles-macOS.app.tar.gz'],
  ]) {
    const asset = platformAssets(os, arch, '0.1.17');
    expect(asset.key).toBe(key);
    expect(asset.name).toBe(name);
    expect(manifest(asset, '0.1.17', 'signed', 'Note', new Date(0))).toEqual({
      version: '0.1.17',
      notes: 'Note',
      pub_date: '1970-01-01T00:00:00.000Z',
      platforms: {
        [key]: {
          signature: 'signed',
          url: 'https://github.com/iant4093/TruongFiles/releases/download/v0.1.17/' + name,
        },
      },
    });
  }
  expect(() => platformAssets('win32', 'arm64', '1.0.0')).toThrow(/native/);
  expect(() => platformAssets('win32', 'x64', '')).toThrow(/version/);
});

it('accepts only a single version matching the package being uploaded', () => {
  const comment = 'timestamp:123\tfile:TruongFiles.exe';
  expect(() => confirmVersion(comment + '\tversion:1.2.3', '1.2.3')).not.toThrow();
  for (const extra of ['', '\tversion:1.2.2', '\tversion:1.2.3\tversion:1.2.3']) {
    expect(() => confirmVersion(comment + extra, '1.2.3')).toThrow(/version/);
  }
});
