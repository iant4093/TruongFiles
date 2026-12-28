import { afterEach, expect, it, vi } from 'vitest';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { mockConvertFileSrc } from '@tauri-apps/api/mocks';
import { mockCommands, resetTauriMock } from './tauriMock';
import { ArchivePasswordDialog } from '../src/components/modals/ArchivePasswordDialog';
import { ArchiveDialog } from '../src/components/modals/ArchiveDialog';
import { PreviewOverlay } from '../src/components/preview/Preview';
import { FileDialogs } from '../src/components/modals/FileDialogs';
import { unpackPage } from '../src/lib/directoryPage';
import {
  archivePassword,
  rememberPassword,
  readWithPassword,
  useArchiveAccess,
  rejectPassword,
} from '../src/store/archiveAccess';
import { compress, extractSelected, useArchive } from '../src/store/archive';
import { pasteFiles, useActions } from '../src/store/fileActions';
import { usePreview } from '../src/store/preview';

const folder = { scheme: 'local', path: 'C:\\fixture' } as const;
const outer = { scheme: 'local', path: 'C:\\fixture\\personal.zip' } as const;
const uri = { scheme: 'archive', outer, inner_path: '' } as const;
const [file] = unpackPage({ base: uri, rows: [['photo.png', 80, 25, null, null]] });
const denied = { code: 'password_required', message: 'Enter an archive password.' };
afterEach(async () => {
  vi.useRealTimers();
  await resetTauriMock();
  useArchiveAccess.getState().challenge?.complete(null);
  rememberPassword(uri, '');
  useArchive.setState({ plan: null });
  useActions.setState(useActions.getInitialState(), true);
  usePreview.setState(usePreview.getInitialState(), true);
});

function unlock(value: string) {
  fireEvent.change(screen.getByLabelText('Archive password'), { target: { value } });
  fireEvent.click(screen.getByRole('button', { name: 'Unlock' }));
}

it('refreshes expiry only on use and rejects an expired value even if timers were suspended', () => {
  vi.useFakeTimers();
  rememberPassword(uri, 'sample');
  vi.advanceTimersByTime(14 * 60_000);
  expect(archivePassword(file.uri)).toBe('sample');
  vi.advanceTimersByTime(14 * 60_000);
  expect(useArchiveAccess.getState().available.size).toBe(1);
  vi.advanceTimersByTime(60_000);
  expect(useArchiveAccess.getState().available.size).toBe(0);
  rememberPassword(outer, 'sample');
  vi.setSystemTime(Date.now() + 16 * 60_000);
  expect(archivePassword(uri)).toBeNull();
  expect(vi.getTimerCount()).toBe(0);
});

it('evicts only the least recently used value and ignores a late password rejection', () => {
  const files = Array.from({ length: 13 }, (_, i) => ({ ...outer, path: outer.path + i }));
  try {
    for (const f of files.slice(0, 12)) rememberPassword(f, 'test');
    expect(archivePassword(files[0])).toBe('test');
    rememberPassword(files[12], 'new');
    rejectPassword(files[12], 'test');
    expect(archivePassword(files[1])).toBeNull();
    expect(archivePassword(files[12])).toBe('new');
    expect(useArchiveAccess.getState().available.size).toBe(12);
  } finally {
    for (const f of files) rememberPassword(f, '');
  }
});

it('prompts only for an archive password error and cancels a waiting reader when unmounted', async () => {
  const controller = new AbortController();
  const read = vi.fn(async () => {
    throw denied;
  });
  const pending = readWithPassword(uri, read, controller.signal);
  await waitFor(() => expect(useArchiveAccess.getState().challenge).toBeTruthy());
  controller.abort();
  expect(await pending).toBeNull();
  expect(useArchiveAccess.getState().challenge).toBeNull();
  expect(read).toHaveBeenCalledTimes(1);
  await expect(
    readWithPassword(uri, async () => {
      throw new Error('bad format');
    }),
  ).rejects.toThrow('bad format');
  await expect(readWithPassword(outer, read)).rejects.toBe(denied);
  expect(useArchiveAccess.getState().challenge).toBeNull();
});

it('never reinstates a password if the user forgets it during an outstanding read', async () => {
  rememberPassword(uri, 'first');
  let finish!: (s: string) => void;
  const read = readWithPassword(
    uri,
    () =>
      new Promise<string>((resolve) => {
        finish = resolve;
      }),
  );
  rememberPassword(uri, '');
  finish('success');
  expect(await read).toBe('success');
  expect(archivePassword(uri)).toBeNull();
});

it('retries preview with a fresh prompt and remembers only a successful read', async () => {
  const calls = mockCommands({
    preview_extract: async ({ password }) => {
      if (password !== 'accepted') throw denied;
      return { kind: 'image', token: 'fixture', length: 25 };
    },
    preview_cancel: () => null,
  });
  mockConvertFileSrc('windows');
  render(
    <>
      <PreviewOverlay viewing={{ file, folder: uri, side: 'left' }} />
      <ArchivePasswordDialog />
    </>,
  );
  const field = await screen.findByLabelText('Archive password');
  expect(document.activeElement).toBe(field);
  expect(screen.getByText('personal.zip')).toBeTruthy();
  unlock('wrong');
  await screen.findByText(/didn’t work/);
  expect((screen.getByLabelText('Archive password') as HTMLInputElement).value).toBe('');
  expect(archivePassword(outer)).toBeNull();
  unlock('accepted');
  await screen.findByAltText('photo.png');
  expect(calls.filter(([cmd]) => cmd === 'preview_extract')).toHaveLength(3);
  expect(archivePassword(outer)).toBe('accepted');
  expect(JSON.stringify(useArchiveAccess.getState())).not.toContain('accepted');
  expect(screen.queryByLabelText('Archive password')).toBeNull();
});

it('retries a checksum with an independent progress channel and forgets rejected saved credentials', async () => {
  rememberPassword(uri, 'previous');
  const channels = new Set();
  mockCommands({
    vfs_checksum: async ({ onProgress, password }) => {
      channels.add(onProgress);
      if (password !== 'changed') throw denied;
      return 'computed hash';
    },
  });
  useActions.setState({ properties: file, hashOnOpen: true });
  render(
    <>
      <FileDialogs />
      <ArchivePasswordDialog />
    </>,
  );
  await screen.findByText(/didn’t work/);
  expect(archivePassword(outer)).toBeNull();
  unlock('changed');
  await screen.findByText('computed hash');
  expect(channels.size).toBe(2);
  expect(archivePassword(outer)).toBe('changed');
});

it('requires a password before a protected drag or paste, and cancelling never submits the job', async () => {
  expect(file.encrypted).toBe(true);
  const data = { sources: [file.uri], mode: 'copy', encrypted: true } as const;
  const calls = mockCommands({
    transfer_conflicts: () => ({ collisions: 0, folders: 0, duplicates: 0 }),
    job_transfer: () => 1236,
  });
  render(<ArchivePasswordDialog />);
  const paste = () => pasteFiles(folder, { ...data, sources: [...data.sources] });
  let work!: Promise<void>;
  await act(async () => {
    work = paste();
  });
  fireEvent.keyDown(await screen.findByLabelText('Archive password'), { key: 'Escape' });
  await work;
  expect(calls.some(([cmd]) => cmd === 'job_transfer')).toBe(false);
  await act(async () => {
    work = paste();
  });
  await screen.findByLabelText('Archive password');
  unlock('entered');
  await work;
  expect(calls).toContainEqual([
    'job_transfer',
    expect.objectContaining({ request: expect.objectContaining({ password: 'entered' }) }),
  ]);
  expect(archivePassword(uri)).toBeNull();
});

it('does not copy remembered passwords into an extraction field and handles expiry mid-dialog', async () => {
  vi.useFakeTimers();
  rememberPassword(uri, 'not-prefilled');
  extractSelected([file]);
  render(<ArchiveDialog />);
  expect(screen.queryByLabelText('Archive password')).toBeNull();
  expect(screen.queryByDisplayValue('not-prefilled')).toBeNull();
  act(() => vi.advanceTimersByTime(15 * 60_000));
  expect((screen.getByLabelText('Archive password') as HTMLInputElement).value).toBe('');
  expect(screen.getByRole('button', { name: 'Extract' }).hasAttribute('disabled')).toBe(true);
});

it('requires confirmation before creating a protected archive and guards format changes', async () => {
  const calls = mockCommands({ job_archive: () => 1237 });
  compress([{ ...file, uri: outer, encrypted: false }], folder, '.zip');
  render(<ArchiveDialog />);
  const submit = screen.getByRole('button', { name: 'Compress' });
  fireEvent.change(screen.getByLabelText('Archive password'), { target: { value: 'p1' } });
  expect(screen.getByRole('option', { name: '.tar' }).hasAttribute('disabled')).toBe(true);
  expect(submit.hasAttribute('disabled')).toBe(true);
  fireEvent.change(screen.getByLabelText('Confirm archive password'), { target: { value: 'p2' } });
  expect(screen.getByRole('alert').textContent).toContain('match');
  expect(submit.hasAttribute('disabled')).toBe(true);
  fireEvent.change(screen.getByLabelText('Confirm archive password'), { target: { value: 'p1' } });
  fireEvent.click(submit);
  await waitFor(() => expect(useArchive.getState().plan).toBeNull());
  expect(calls).toContainEqual([
    'job_archive',
    expect.objectContaining({ request: expect.objectContaining({ password: 'p1' }) }),
  ]);
});
