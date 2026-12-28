import { afterEach, it, expect } from 'vitest';
import { act, render, screen, fireEvent } from '@testing-library/react';
import type { Channel } from '@tauri-apps/api/core';
import { selectBox, stepView } from '../src/lib/marquee';
import { FileTable } from '../src/components/browser/FileTable';
import type { FileEntry } from '../src/lib/files';
import { cleared, useBrowser } from '../src/store/browser';
import { useWorkspace } from '../src/store/panesStore';
import { useShortcuts } from '../src/lib/shortcuts';
import { mockCommands, resetTauriMock } from './tauriMock';
const folder = { scheme: 'local', path: 'C:\\draw' } as const;
const entry = (name: string): FileEntry => ({
  name,
  uri: { ...folder, path: folder.path + '\\' + name },
  is_dir: false,
  is_archive: false,
  is_symlink: false,
  size: 3,
  modified_ms: 0,
  hidden: false,
  readonly: false,
  online_only: false,
  mime_hint: null,
});
afterEach(async () => {
  await resetTauriMock();
  useWorkspace.setState(useWorkspace.getInitialState(), true);
});
it('selects across virtual rows, clips the last row, and toggles against the starting selection', () => {
  const entries = Array.from({ length: 3002 }, (_, i) => entry(String(i)));
  const region = { top: 9990, bottom: 10100, left: 110, right: 440 };
  const group = selectBox(entries, cleared(), 3, 10, 300, region);
  expect([...group.names]).toEqual(['2998', '2999', '3001']);
  expect(group.active).toBe('3001');
  expect(selectBox(entries, group, 3, 10, 300, region)).toEqual(cleared());
  expect(
    selectBox(entries, cleared(), 3, 10, 300, { ...region, top: 11000, bottom: 11100 }),
  ).toEqual(cleared());
});
it('clamps zoom and handles ordinary keyboard selection after changing layouts', async () => {
  expect(stepView('extra', true)).toBe('extra');
  expect(stepView('details', false)).toBe('details');
  expect(stepView('gallery', false)).toBe('medium');
  let batch: Channel<FileEntry[]> | undefined;
  mockCommands({
    vfs_list_dir: ({ onBatch }) => {
      batch = onBatch as Channel<FileEntry[]>;
      return { count: 3, skipped: 0, watching: false };
    },
  });
  function Browser() {
    useShortcuts();
    return <FileTable uri={folder} side="left" tabId={553} />;
  }
  render(<Browser />);
  await act(async () => {
    batch?.onmessage([entry('apple'), entry('art'), entry('blue')]);
  });
  const table = screen.getByRole('listbox');
  fireEvent.keyDown(table, { key: 'a' });
  expect(useBrowser.getState().left?.selection.active).toBe('apple');
  fireEvent.keyDown(table, { key: 'a' });
  expect(useBrowser.getState().left?.selection.active).toBe('art');
  fireEvent.keyDown(table, { key: '!', code: 'Digit1', ctrlKey: true, shiftKey: true });
  expect(useBrowser.getState().left?.display.view).toBe('extra');
  fireEvent.wheel(table, { ctrlKey: true, deltaY: 100 });
  expect(useBrowser.getState().left?.display.view).toBe('large');
  fireEvent.keyDown(table, { key: '#', code: '', ctrlKey: true, shiftKey: true });
  expect(useBrowser.getState().left?.display.view).toBe('medium');
  fireEvent.keyDown(document, { key: '%', code: 'Digit5', ctrlKey: true, shiftKey: true });
  expect(useBrowser.getState().left?.display.view).toBe('list');
  fireEvent.keyDown(table, { key: 'h', ctrlKey: true });
  expect(useBrowser.getState().left?.display.hidden).toBe(true);
});
