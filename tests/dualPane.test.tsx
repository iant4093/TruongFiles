import { afterEach, expect, it } from 'vitest';
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import type { Channel } from '@tauri-apps/api/core';
import { emit } from '@tauri-apps/api/event';
import { App } from '../src/App';
import type { DirectoryPage } from '../src/lib/directoryPage';
import { installAppShell } from '../src/lib/appShell';
import { useWorkspace, snapshot, restore, current } from '../src/store/panesStore';
import { useBrowser } from '../src/store/browser';
import { useActions } from '../src/store/fileActions';
import { useJobs, type Activity } from '../src/store/jobsStore';
import { mockCommands, resetTauriMock } from './tauriMock';

afterEach(async () => {
  await resetTauriMock();
  useWorkspace.setState(useWorkspace.getInitialState(), true);
  useBrowser.setState(useBrowser.getInitialState(), true);
  useActions.setState(useActions.getInitialState(), true);
  useJobs.setState(useJobs.getInitialState(), true);
});

it('routes a keyboard move between restored panes, refreshes both, then confirms and reverses it', async () => {
  const local = (path: string) => ({ scheme: 'local' as const, path });
  const from = local('C:\\Fixture\\Inbox'),
    dest = local('C:\\Fixture\\Archive');
  const names = ['Ảnh 1.jpg', 'Ảnh 2.jpg', 'Ảnh 10.jpg'];
  const sources = names.map((name) => local(from.path + '\\' + name));
  let moved = false;
  let clip: unknown = null;
  const revision = { sequence: 13, revision: 'pending' };
  const calls = mockCommands({
    'plugin:window|set_title': () => null,
    vfs_list_dir: ({ uri, onBatch }) => {
      const base = (uri as typeof from).path;
      const files = (base === dest.path) === moved ? [...names].reverse() : [];
      if (files.length)
        (onBatch as Channel<DirectoryPage>).onmessage({
          base: local(base + '\\'),
          rows: files.map((name) => [name, 0, 135, 2200, null]),
        });
      return { count: files.length, watching: false, skipped: 0 };
    },
    system_clipboard_write: ({ data }) => {
      clip = { ...(data as object), ...revision };
      return revision;
    },
    system_clipboard_read: () => clip,
    system_clipboard_finish: () => {
      clip = null;
      return true;
    },
    transfer_conflicts: () => ({ collisions: 0, folders: 0, duplicates: 0 }),
    job_transfer: () => 91,
    vfs_undo_info: () => ({ id: 73, label: 'Move 3 items' }),
    vfs_undo: () => {
      moved = false;
    },
  });
  installAppShell({ appName: 'TruongFiles', workspace: true });
  const s = useWorkspace.getState();
  s.navigate('left', from);
  s.toggleSplit();
  s.navigate('right', dest);
  s.focus('left');
  const saved = snapshot(useWorkspace.getState());
  useWorkspace.setState(restore(saved, s.places));
  render(<App />);
  const left = within(screen.getByRole('region', { name: 'Left pane' })).getByRole('listbox');
  const right = within(screen.getByRole('region', { name: 'Right pane' })).getByRole('listbox');
  const visible = (side: 'left' | 'right') =>
    useBrowser.getState()[side]?.items.map((item) => item.name);
  await waitFor(() => expect(visible('left')).toEqual(names));
  expect(visible('right')).toEqual([]);
  act(() => {
    left.focus();
  });
  const press = (node: HTMLElement, key: string, ctrlKey = true) =>
    fireEvent.keyDown(node, { key, ctrlKey });
  press(left, 'a');
  press(left, 'x');
  await waitFor(() => expect(useActions.getState().cut.size).toBe(3));
  expect(clip).toEqual({ mode: 'move', sources, ...revision });
  press(left, 'F6', false);
  expect(document.activeElement).toBe(right);
  press(right, 'v');
  await waitFor(() =>
    expect(calls).toContainEqual([
      'job_transfer',
      expect.objectContaining({
        request: { sources, dest, conflict: 'skip', mode: 'move' },
      }),
    ]),
  );
  expect(calls.some(([cmd]) => cmd === 'system_clipboard_finish')).toBe(false);
  const done: Activity = {
    job_id: 91,
    status: 'done',
    revision: 2,
    bytes_done: 405,
    bytes_total: 405,
    pausable: true,
    eta_sec: 0,
    speed_bps: 0,
    label: 'Move',
    detail: '3 completed',
  };
  moved = true;
  await act(async () => {
    await emit('jobs:update', done);
  });
  await waitFor(() => expect(visible('right')).toEqual(names));
  expect(visible('left')).toEqual([]);
  expect(calls).toContainEqual(['system_clipboard_finish', revision]);
  expect(useActions.getState().cut.size).toBe(0);
  press(right, 'z');
  const confirm = await screen.findByRole('button', { name: 'Undo' });
  expect(calls.some(([cmd]) => cmd === 'vfs_undo')).toBe(false);
  fireEvent.click(confirm);
  await waitFor(() => expect(visible('left')).toEqual(names));
  expect(visible('right')).toEqual([]);
  expect(calls).toContainEqual(['vfs_undo', { id: 73, discard: false }]);
  expect(current(useWorkspace.getState().right!).uri).toEqual(dest);
  expect(calls.some(([cmd]) => cmd === 'system_open' || cmd === 'job_delete')).toBe(false);
});
