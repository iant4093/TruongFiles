import { afterEach, expect, it, vi } from 'vitest';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import type { Channel } from '@tauri-apps/api/core';
import { mockCommands, resetTauriMock } from './tauriMock';
import { useActions, fileShortcut, showProperties } from '../src/store/fileActions';
import { defaults, type FileEntry } from '../src/lib/files';
import { type Table, useBrowser } from '../src/store/browser';
import { FileDialogs, NameField } from '../src/components/modals/FileDialogs';
import { fileMenu } from '../src/components/browser/fileMenu';

const folder = { scheme: 'local', path: 'C:\\photos' } as const;
function item(name: string, size: number | null = null): FileEntry {
  return {
    name,
    size,
    uri: { ...folder, path: folder.path + '\\' + name },
    is_dir: size === null,
    hidden: false,
    readonly: false,
    online_only: false,
    is_symlink: false,
    is_archive: false,
    modified_ms: 1001,
    mime_hint: null,
  };
}
function listing(items: FileEntry[]): Table {
  return {
    items,
    uri: folder,
    count: items.length,
    selection: {
      names: new Set(items.map((f) => f.name)),
      active: items[0].name,
      anchor: items[0].name,
    },
    display: defaults,
    refresh: vi.fn(),
    setSelection: vi.fn(),
    change: vi.fn(),
    focus: vi.fn(),
  };
}
afterEach(async () => {
  await resetTauriMock();
  useActions.setState(useActions.getInitialState(), true);
  useBrowser.setState(useBrowser.getInitialState(), true);
});

it('opens selection properties with Alt+Enter and only counts folder descendants on request', async () => {
  const calls = mockCommands({
    storage_measure: () => ({ entries: 4, folders: 1, bytes: 2000, skipped: 0 }),
  });
  const t = listing([item('small.txt', 20), item('big.txt', 80), item('albums')]);
  expect(
    fileShortcut(new KeyboardEvent('keydown', { altKey: true, key: 'Enter' }), 'left', t, false),
  ).toBe(true);
  render(<FileDialogs />);
  expect(screen.getByText('2 files · 1 folder')).toBeTruthy();
  expect(screen.getByText('100 B (100 bytes)')).toBeTruthy();
  expect(screen.getByText('big.txt')).toBeTruthy();
  expect(calls).toHaveLength(0);
  fireEvent.click(screen.getByRole('button', { name: 'Count folder contents' }));
  await screen.findByText('3 files · 1 folder');
  expect(screen.getByText('2.1 KB (2,100 bytes)')).toBeTruthy();
  expect(calls).toContainEqual([
    'storage_measure',
    expect.objectContaining({ folders: [t.items[2].uri] }),
  ]);
  expect(screen.queryByText('Calculate SHA-256')).toBeNull();
});

it('supports the Properties context menu for a group, keeps links out of the scan and ignores late results', async () => {
  const finish: ((value: unknown) => void)[] = [];
  const calls = mockCommands({
    storage_measure: () => new Promise((resolve) => finish.push(resolve)),
    storage_cancel: () => {},
  });
  const t = listing([
    item('albums'),
    { ...item('linked'), is_symlink: true },
    { ...item('online'), online_only: true },
  ]);
  useBrowser.setState({ left: t });
  const directory = document.createElement('div');
  directory.dataset.directory = 'yes';
  const row = directory.appendChild(document.createElement('div'));
  row.dataset.file = '0';
  const action = fileMenu(row, 'left')?.find((menu) => menu.label === 'Properties');
  expect(action).toBeTruthy();
  action?.run?.();
  render(<FileDialogs />);
  expect(screen.getByText(/2 folders excluded/)).toBeTruthy();
  fireEvent.click(screen.getByText('Count folder contents'));
  await waitFor(() => expect(finish).toHaveLength(1));
  const args = calls[0][1] as { folders: unknown[]; request: number; onProgress: Channel<unknown> };
  expect(args.folders).toEqual([t.items[0].uri]);
  act(() => args.onProgress.onmessage({ entries: 1, bytes: 432, skipped: 0, folders: 0 }));
  expect(screen.getByText(/Counting… 1 item · 432 B/)).toBeTruthy();
  fireEvent.click(screen.getByText('Stop'));
  expect(calls).toContainEqual(['storage_cancel', { request: args.request }]);
  fireEvent.click(screen.getByText('Count folder contents'));
  await act(async () => finish[0]({ entries: 9, bytes: 4000, folders: 2, skipped: 0 }));
  expect(screen.getByText('Stop')).toBeTruthy();
  fireEvent.click(screen.getByText('Close'));
  expect(calls.filter(([cmd]) => cmd === 'storage_cancel')).toHaveLength(2);
  await act(async () => finish[1]({ entries: 13, bytes: 8056, folders: 2, skipped: 0 }));
  expect(screen.queryByRole('dialog')).toBeNull();
});

it('clearly marks incomplete totals, permits retries and does not browse an archive to count it', async () => {
  let attempts = 0;
  const calls = mockCommands({
    storage_measure: () => {
      if (++attempts === 1) throw new Error('Unavailable folder');
      return { entries: 1, folders: 0, bytes: 70, skipped: 2 };
    },
  });
  showProperties([item('folder')], folder);
  render(<FileDialogs />);
  fireEvent.click(screen.getByText('Count folder contents'));
  await screen.findByText('Unavailable folder');
  fireEvent.click(screen.getByText('Count folder contents'));
  await screen.findByText('Known size');
  expect(screen.getByText(/2 items skipped/)).toBeTruthy();
  act(() =>
    showProperties(
      [{ ...item('docs'), uri: { scheme: 'archive', outer: folder, inner_path: 'docs' } }],
      folder,
    ),
  );
  expect(screen.queryByText('Count folder contents')).toBeNull();
  expect(calls).toHaveLength(2);
});

it('selects only the stem of a compound archive on F2 and the whole name of a dotted folder', () => {
  for (const f of [item('photo.TAR.GZ', 1), item('album.22')]) {
    const view = render(
      <NameField
        request={{ kind: 'rename', initial: f.name, file: f, table: listing([f]), side: 'left' }}
      />,
    );
    const input = screen.getByLabelText('Rename') as HTMLInputElement;
    expect(input.selectionStart).toBe(0);
    expect(input.selectionEnd).toBe(f.is_dir ? f.name.length : 5);
    view.unmount();
  }
});
