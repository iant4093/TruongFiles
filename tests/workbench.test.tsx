import { afterEach, expect, it, vi } from 'vitest';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { rememberPassword } from '../src/store/archive';
import type { Progress } from '../src/store/jobsStore';
import type { Channel } from '@tauri-apps/api/core';
import { mockCommands, resetTauriMock } from './tauriMock';
import { ContextMenuHost } from '../src/components/ContextMenu';
import { FileDialogs } from '../src/components/modals/FileDialogs';
import { useActions } from '../src/store/fileActions';

afterEach(async () => {
  await resetTauriMock();
  useActions.setState(useActions.getInitialState(), true);
});

it('navigates grouped actions with the keyboard and keeps an overflowing menu open on scroll', () => {
  const choose = vi.fn();
  render(
    <ContextMenuHost
      appItems={() => [{ label: 'Compress to', children: [{ label: 'ZIP archive', run: choose }] }]}
    />,
  );
  fireEvent.contextMenu(document.body, { clientX: 15, clientY: 20 });
  const menu = screen.getByRole('menu');
  fireEvent.scroll(menu);
  fireEvent.keyDown(menu, { key: 'ArrowDown' });
  fireEvent.keyDown(menu, { key: 'ArrowRight' });
  expect(screen.getByRole('menuitem', { name: 'ZIP archive' })).toBeTruthy();
  fireEvent.keyDown(menu, { key: 'ArrowLeft' });
  expect(screen.getByRole('menuitem', { name: 'Compress to' })).toBeTruthy();
  fireEvent.keyDown(menu, { key: 'Enter' });
  fireEvent.keyDown(menu, { key: 'Enter' });
  expect(choose).toHaveBeenCalledOnce();
  expect(screen.queryByRole('menu')).toBeNull();
});
it('starts hashing on request and validates a pasted digest without modifying the file', async () => {
  const digest = 'ab'.repeat(32);
  const calls = mockCommands({ vfs_checksum: () => digest });
  useActions.setState({
    hashOnOpen: true,
    properties: {
      uri: { scheme: 'local', path: 'C:\\fixtures\\file' },
      name: 'file',
      size: 5,
      is_dir: false,
      hidden: false,
      readonly: true,
      modified_ms: null,
      online_only: false,
      is_archive: false,
      is_symlink: false,
      mime_hint: null,
    },
  });
  render(<FileDialogs />);
  await screen.findByText(digest);
  const field = screen.getByPlaceholderText('Paste a checksum');
  for (const [value, message] of [
    ['123', 'Enter 64 hexadecimal digits'],
    ['3'.repeat(64), 'Checksums do not match'],
    [' ' + digest.toUpperCase(), 'Checksums match'],
  ]) {
    fireEvent.change(field, { target: { value } });
    expect(screen.getByRole('status').textContent).toBe(message);
  }
  expect(calls.filter(([cmd]) => cmd === 'vfs_checksum')).toHaveLength(1);
  expect(calls.some(([cmd]) => cmd === 'vfs_mutate')).toBe(false);
});

it('forwards an unlocked archive password and cancels checksums even when the queue replies late', async () => {
  const uri = {
    scheme: 'archive' as const,
    outer: { scheme: 'local' as const, path: 'C:\\fixtures\\sample.zip' },
    inner_path: 'notes.md',
  };
  rememberPassword(uri, 'fixture');
  let send: Channel<Progress> | undefined;
  let finish!: (digest: string) => void;
  const calls = mockCommands({
    vfs_checksum: ({ onProgress }) => {
      send = onProgress as Channel<Progress>;
      return new Promise<string>((resolve) => {
        finish = resolve;
      });
    },
    job_cancel: () => undefined,
  });
  useActions.setState({
    hashOnOpen: true,
    properties: {
      uri,
      name: 'notes.md',
      size: 100,
      is_dir: false,
      hidden: false,
      readonly: true,
      modified_ms: null,
      online_only: false,
      is_archive: false,
      is_symlink: false,
      mime_hint: null,
    },
  });
  render(<FileDialogs />);
  await waitFor(() => expect(send).toBeDefined());
  expect(calls).toContainEqual([
    'vfs_checksum',
    expect.objectContaining({ uri, password: 'fixture' }),
  ]);
  fireEvent.click(screen.getByRole('button', { name: 'Close dialog' }));
  act(() => {
    send!.onmessage({ job_id: 150, bytes_done: 0, bytes_total: null });
    send!.onmessage({ job_id: 150, bytes_done: 10, bytes_total: 100 });
  });
  expect(calls.filter(([name]) => name === 'job_cancel')).toEqual([
    ['job_cancel', expect.objectContaining({ jobId: 150 })],
  ]);
  await act(async () => {
    finish('11'.repeat(32));
  });
  expect(screen.queryByRole('dialog')).toBeNull();
  rememberPassword(uri, '');
});
