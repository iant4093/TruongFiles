import { afterEach, expect, it, vi } from 'vitest';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { mockCommands, resetTauriMock } from './tauriMock';
import {
  analyzeStorage,
  closeStorage,
  drillStorage,
  useStorage,
  usageFile,
  type Usage,
  type Breakdown,
} from '../src/store/storage';
import { StorageView, storageMenu } from '../src/components/storage/StorageView';
import { useWorkspace } from '../src/store/panesStore';
import { useBrowser } from '../src/store/browser';
import { treemap } from '../src/lib/treemap';

const folder = { scheme: 'local', path: 'C:\\Data' } as const;
const item = (name: string, bytes: number, is_dir = false): Usage => ({
  name,
  bytes,
  is_dir,
  files: 1,
  folders: 0,
  uri: { ...folder, path: folder.path + '\\' + name },
});
const sample: Breakdown = {
  rows: [item('Photos', 75, true), item('notes.txt', 25)],
  totals: { bytes: 100, files: 2, folders: 1 },
  indexed_ms: 10000,
  skipped: 0,
};
afterEach(async () => {
  await resetTauriMock();
  vi.unstubAllGlobals();
  useStorage.setState(useStorage.getInitialState(), true);
  useWorkspace.setState(useWorkspace.getInitialState(), true);
  useBrowser.setState(useBrowser.getInitialState(), true);
});
it('keeps the selected version of storage results for removal review', () => {
  const file = { ...item('notes.txt', 25), modified_ms: 1700000000000 };
  expect(usageFile(file)).toMatchObject({ uri: file.uri, size: 25, modified_ms: file.modified_ms });
  const dir = { ...item('Photos', 75, true), modified_ms: 1711111111111 };
  expect(usageFile(dir)).toMatchObject({ uri: dir.uri, size: null, modified_ms: dir.modified_ms });
});
it('covers every positive byte once and groups the tail for very large folders', () => {
  const all = Array.from({ length: 800 }, (_, i) => item('file ' + i, 800 - i));
  const result = treemap([...all, item('zero', 0)], 850, 401);
  const total = all.reduce((v, a) => v + a.bytes, 0);
  expect(result).toHaveLength(144);
  expect(result.reduce((v, a) => v + a.bytes, 0)).toBe(total);
  for (const tile of result) {
    expect((tile.width * tile.height) / (850 * 401)).toBeCloseTo(tile.bytes / total, 10);
    expect(tile.x + tile.width).toBeLessThanOrEqual(850.00001);
    expect(tile.y + tile.height).toBeLessThanOrEqual(401.00001);
    expect(Math.min(tile.x, tile.y, tile.width, tile.height)).toBeGreaterThanOrEqual(0);
  }
  expect(treemap([item('zero', 0)], 20, 30)).toEqual([]);
});
it('uses one snapshot for the table, treemap and contextual reveal', async () => {
  vi.stubGlobal(
    'ResizeObserver',
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    },
  );
  const calls = mockCommands({ storage_analyze: () => sample, storage_cancel: () => null });
  analyzeStorage('left', folder);
  render(<StorageView />);
  await screen.findByLabelText('Largest items first');
  fireEvent.click(screen.getByLabelText('Treemap'));
  const notes = await screen.findByRole('button', { name: /notes.txt/ });
  expect(calls.filter(([cmd]) => cmd === 'storage_analyze')).toHaveLength(1);
  const reveal = storageMenu(notes)?.find((i) => i.label === 'Show in file pane');
  expect(reveal).toBeDefined();
  act(() => {
    void reveal?.run?.();
  });
  expect(useStorage.getState().request).toBeNull();
  expect(useBrowser.getState().reveal).toEqual({ side: 'left', uri: folder, name: 'notes.txt' });
});
it('drills into folders and ignores a late completion after navigating away', async () => {
  let resolve: (data: Breakdown) => void = () => {};
  const old = new Promise<Breakdown>((r) => {
    resolve = r;
  });
  const calls = mockCommands({
    storage_analyze: ({ uri }) => (uri === folder ? old : { ...sample, rows: [] }),
    storage_cancel: () => null,
  });
  analyzeStorage('left', folder);
  drillStorage(sample.rows[0]);
  await waitFor(() => expect(useStorage.getState().data?.rows).toEqual([]));
  resolve(sample);
  await old;
  expect(useStorage.getState().request?.path).toEqual([folder, sample.rows[0].uri]);
  expect(useStorage.getState().data?.rows).toEqual([]);
  expect(calls.some(([cmd]) => cmd === 'storage_cancel')).toBe(true);
  closeStorage();
});
it('loads provider quota independently and supports a fresh scan', async () => {
  const calls = mockCommands({
    storage_analyze: () => sample,
    storage_cancel: () => null,
    cloud_quota: () => ({ total: 1024, used: 800, free: 224 }),
  });
  analyzeStorage('left', { scheme: 'cloud', remote: 'Drive', path: '' });
  render(<StorageView />);
  expect(((await screen.findByLabelText('Used storage')) as HTMLMeterElement).value).toBe(800);
  fireEvent.click(screen.getByLabelText('Scan now'));
  await waitFor(() => expect(calls.filter(([cmd]) => cmd === 'storage_analyze')).toHaveLength(2));
  expect(calls.filter(([cmd]) => cmd === 'storage_analyze')[1][1]).toMatchObject({ fresh: true });
});
