import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';
import type { Channel } from '@tauri-apps/api/core';
import { mockConvertFileSrc } from '@tauri-apps/api/mocks';
import { mockCommands, resetTauriMock } from './tauriMock';
import type { FileEntry } from '../src/lib/files';
import { FileTable } from '../src/components/browser/FileTable';
import { PreviewOverlay, PreviewPane } from '../src/components/preview/Preview';
import { fitPhoto, zoomAt } from '../src/components/preview/Picture';
import { Thumbnail, thumbnailCandidate } from '../src/components/preview/Thumbnail';
import { useFolderOptions } from '../src/store/folderOptions';
import { requestThumbnail } from '../src/components/preview/thumbnails';
import { usePreview, canEditText } from '../src/store/preview';
import { useBrowser } from '../src/store/browser';
import { useShortcuts } from '../src/lib/shortcuts';

const uri = { scheme: 'local', path: 'C:\\preview' } as const;
function file(name: string): FileEntry {
  return {
    name,
    uri: { scheme: 'local', path: uri.path + '\\' + name },
    size: 40,
    hidden: false,
    readonly: false,
    is_archive: false,
    is_symlink: false,
    is_dir: false,
    online_only: false,
    mime_hint: null,
    modified_ms: 40,
  };
}
function Root() {
  const overlay = usePreview((s) => s.current);
  useShortcuts();
  return (
    <>
      <FileTable uri={uri} side="left" tabId={77} />
      {overlay && <PreviewOverlay viewing={overlay} />}
    </>
  );
}
afterEach(async () => {
  vi.useRealTimers();
  await resetTauriMock();
  useFolderOptions.setState({ thumbnails: false });
  useFolderOptions.setState(useFolderOptions.getInitialState(), true);
  usePreview.setState(usePreview.getInitialState(), true);
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

it('rotates to fit, anchors zoom to the cursor, and resets pan at fit size', () => {
  const box = { width: 600, height: 400 },
    photo = { width: 1200, height: 600 };
  expect(fitPhoto(box, photo, 0)).toMatchObject({ width: 600, height: 300, fit: 0.5 });
  expect(fitPhoto(box, photo, 1)).toMatchObject({ width: 200, height: 400 });
  const zoom = zoomAt({ x: 0, y: 0, zoom: 1 }, 2, { x: -12, y: 15 });
  expect(zoom).toEqual({ x: 12, y: -15, zoom: 2 });
  expect(zoomAt(zoom, 0.5, { x: 80, y: 80 })).toEqual({ x: 0, y: 0, zoom: 1 });
});
it('opens with Space, isolates selection, skips unavailable files and releases preview URLs', async () => {
  let batch: Channel<FileEntry[]> | undefined;
  const calls = mockCommands({
    vfs_list_dir: ({ onBatch }) => {
      batch = onBatch as Channel<FileEntry[]>;
      return { count: 3, skipped: 0, watching: false };
    },
    preview_extract: ({ request }) => ({
      kind: 'image',
      token: 'token' + request,
      raw: true,
      length: 12,
    }),
    preview_cancel: () => null,
  });
  mockConvertFileSrc('windows');
  render(<Root />);
  await act(async () => {
    batch!.onmessage([file('1.CR3'), { ...file('2.jpg'), online_only: true }, file('3.png')]);
  });
  const list = screen.getByRole('listbox');
  list.focus();
  fireEvent.keyDown(list, { key: 'Home' });
  fireEvent.keyDown(list, { key: ' ' });
  const dialog = await screen.findByRole('dialog');
  const first = await screen.findByAltText('1.CR3');
  expect(first.getAttribute('src')).toContain('tfmedia.localhost');
  expect(screen.getByText('Embedded JPEG')).toBeTruthy();
  fireEvent.keyDown(dialog, { key: 'ArrowRight' });
  await screen.findByAltText('3.png');
  expect(useBrowser.getState().left?.selection.active).toBe('3.png');
  expect(screen.getByLabelText('Next file').hasAttribute('disabled')).toBe(true);
  fireEvent.keyDown(dialog, { key: ' ' });
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
  expect(calls.filter(([k]) => k === 'preview_cancel')).toHaveLength(2);
  expect(document.activeElement).toBe(list);
  fireEvent.keyDown(list, { key: 'p', altKey: true });
  expect(screen.getByRole('complementary', { name: 'Preview pane' })).toBeTruthy();
  fireEvent.click(screen.getByLabelText('Close preview pane'));
  expect(screen.queryByRole('complementary')).toBeNull();
});
it('does not extract archive files or spend cloud bandwidth in the dock', async () => {
  const calls = mockCommands({});
  const f: FileEntry = {
    ...file('note.pdf'),
    uri: { scheme: 'cloud', remote: 'Demo', path: 'note.pdf' },
  };
  render(<PreviewPane side="left" file={f} />);
  expect(screen.getByRole('button', { name: 'Open preview' })).toBeTruthy();
  expect(calls.some(([k]) => k === 'preview_extract')).toBe(false);
  expect(thumbnailCandidate(f)).toBe(false);
  expect(
    thumbnailCandidate({ ...f, uri: { scheme: 'archive', inner_path: f.name, outer: uri } }),
  ).toBe(false);
  expect(thumbnailCandidate({ ...file('b.png'), online_only: true })).toBe(false);
});
it('reuses thumbnail bytes by revision and releases each object URL', async () => {
  const calls = mockCommands({ preview_thumbnail: () => new Uint8Array([82, 73, 70, 70]).buffer });
  const createObjectURL = vi.fn(() => 'blob:preview');
  const revokeObjectURL = vi.fn();
  vi.stubGlobal(
    'URL',
    class extends URL {
      static createObjectURL = createObjectURL;
      static revokeObjectURL = revokeObjectURL;
    },
  );
  const tile = (version: number) => (
    <Thumbnail file={{ ...file('cache.png'), modified_ms: version }} width={150}>
      Icon
    </Thumbnail>
  );
  const first = render(tile(1));
  await screen.findByAltText('');
  first.unmount();
  const next = render(tile(1));
  await screen.findByAltText('');
  expect(calls.filter(([c]) => c === 'preview_thumbnail')).toHaveLength(1);
  expect(calls).toContainEqual([
    'preview_thumbnail',
    expect.objectContaining({ version: [40, 1] }),
  ]);
  next.rerender(tile(2));
  await waitFor(() => expect(calls.filter(([c]) => c === 'preview_thumbnail')).toHaveLength(2));
  next.unmount();
  expect(revokeObjectURL).toHaveBeenCalledTimes(3);
});

it('shares thumbnail work across panes and keeps it alive until the final viewer leaves', async () => {
  vi.useFakeTimers();
  let finish!: (data: ArrayBuffer) => void;
  const calls = mockCommands({
    preview_thumbnail: () =>
      new Promise((resolve) => {
        finish = resolve;
      }),
    preview_cancel: () => null,
  });
  const show = vi.fn();
  const other = vi.fn();
  const left = requestThumbnail('/shared.png', [20, 1], 448, show);
  const right = requestThumbnail('/shared.png', [20, 1], 224, other);
  await vi.advanceTimersByTimeAsync(70);
  expect(calls.filter(([cmd]) => cmd === 'preview_thumbnail')).toHaveLength(1);
  left?.();
  expect(calls.some(([cmd]) => cmd === 'preview_cancel')).toBe(false);
  finish(new Uint8Array([137, 80, 78, 71]).buffer);
  await vi.advanceTimersByTimeAsync(0);
  expect(show).not.toHaveBeenCalled();
  expect(other).toHaveBeenCalledTimes(1);
  right?.();
  expect(calls.some(([cmd]) => cmd === 'preview_cancel')).toBe(false);
});

it('displays cached images during two blocked decodes and clears active work when disabled', async () => {
  vi.useFakeTimers();
  const ends: Array<(data: ArrayBuffer) => void> = [];
  const bytes = new Uint8Array([82, 73, 70, 70]).buffer;
  const calls = mockCommands({
    preview_thumbnail: ({ uri }) =>
      (uri as { path: string }).path === '/cache.png'
        ? bytes
        : new Promise((resolve) => {
            ends.push(resolve);
          }),
    preview_cancel: () => null,
  });
  const present = vi.fn();
  const warm = requestThumbnail('/cache.png', [21, 2], 448, present);
  await vi.advanceTimersByTimeAsync(70);
  warm?.();
  expect(present).toHaveBeenCalledTimes(1);
  for (let i = 0; i < 5; i++) requestThumbnail('/busy' + i + '.png', [21, 2], 224, present);
  await vi.advanceTimersByTimeAsync(70);
  expect(ends).toHaveLength(2);
  const hit = requestThumbnail('/cache.png', [21, 2], 224, present);
  await vi.advanceTimersByTimeAsync(0);
  expect(present).toHaveBeenCalledTimes(2);
  hit?.();
  useFolderOptions.setState({ thumbnails: false });
  expect(calls.filter(([cmd]) => cmd === 'preview_cancel')).toHaveLength(2);
  ends.forEach((done) => done(bytes));
  await vi.advanceTimersByTimeAsync(80);
  expect(present).toHaveBeenCalledTimes(2);
  expect(calls.filter(([cmd]) => cmd === 'preview_thumbnail')).toHaveLength(3);
  useFolderOptions.setState({ thumbnails: true });
  const again = requestThumbnail('/cache.png', [21, 2], 224, present);
  await vi.advanceTimersByTimeAsync(70);
  expect(calls.filter(([cmd]) => cmd === 'preview_thumbnail')).toHaveLength(4);
  again?.();
});

it('drops scrolled-away tiles and retries unsupported formats on a new revision or after a short delay', async () => {
  vi.useFakeTimers();
  const calls = mockCommands({
    preview_thumbnail: async () => {
      throw { code: 'unsupported' };
    },
  });
  const request = (rev = 1) => requestThumbnail('/image.heic', [20, rev], 224, vi.fn());
  const passing = request();
  passing?.();
  await vi.advanceTimersByTimeAsync(120);
  expect(calls).toHaveLength(0);
  request();
  await vi.advanceTimersByTimeAsync(70);
  request();
  await vi.advanceTimersByTimeAsync(70);
  expect(calls).toHaveLength(1);
  request(2);
  await vi.advanceTimersByTimeAsync(70);
  expect(calls).toHaveLength(2);
  await vi.advanceTimersByTimeAsync(30_000);
  request();
  await vi.advanceTimersByTimeAsync(70);
  expect(calls).toHaveLength(3);
});

it('keeps the same decoded image when a directory watcher refreshes unchanged file metadata', async () => {
  const calls = mockCommands({ preview_thumbnail: () => new Uint8Array([137, 80]).buffer });
  const createObjectURL = vi.fn(() => 'blob:stable');
  const revokeObjectURL = vi.fn();
  vi.stubGlobal(
    'URL',
    class extends URL {
      static createObjectURL = createObjectURL;
      static revokeObjectURL = revokeObjectURL;
    },
  );
  const renderTile = () => (
    <Thumbnail file={file('stable.png')} width={200}>
      Icon
    </Thumbnail>
  );
  const tile = render(renderTile());
  const original = await screen.findByAltText('');
  tile.rerender(renderTile());
  expect(screen.getByAltText('')).toBe(original);
  expect(revokeObjectURL).not.toHaveBeenCalled();
  tile.unmount();
  expect(revokeObjectURL).toHaveBeenCalledTimes(1);
  expect(createObjectURL).toHaveBeenCalledTimes(1);
  expect(calls.filter(([cmd]) => cmd === 'preview_thumbnail')).toHaveLength(1);
});

it('offers editing for text including TypeScript and extensionless files while hiding incompatible formats', () => {
  for (const name of ['example.TS', 'README', 'code.unknown', '.gitignore', 'data.csv'])
    expect(canEditText(file(name))).toBe(true);
  for (const name of ['photo.CR3', 'clip.mp4', 'data.parquet', 'report.pdf', 'art.PNG', 'song.wav'])
    expect(canEditText(file(name))).toBe(false);
  expect(canEditText({ ...file('test.txt'), online_only: true })).toBe(false);
});
