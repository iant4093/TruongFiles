import { Panel } from '../src/components/modals/Panel';
import { afterEach, beforeEach, it, expect, vi } from 'vitest';
import { act, fireEvent, render, renderHook, screen, waitFor } from '@testing-library/react';
import { mockCommands, resetTauriMock } from './tauriMock';
import { FileDialogs } from '../src/components/modals/FileDialogs';
import {
  useActions,
  clip,
  pasteFiles,
  removeFiles,
  cancelCut,
  cancelPasteCheck,
  useCutSelection,
} from '../src/store/fileActions';
import { updateJob, useJobs, type Activity } from '../src/store/jobsStore';
import { useFeedback } from '../src/store/feedback';
import { FeedbackHost } from '../src/components/Feedback';
import { type FileEntry } from '../src/lib/files';
import { type VfsUri } from '../src/lib/vfsUri';

const dest: VfsUri = { scheme: 'local', path: 'C:\\test' };
const file: FileEntry = {
  uri: { scheme: 'local', path: 'D:\\other\\readme.md' },
  name: 'readme.md',
  size: 64,
  is_dir: false,
  is_archive: false,
  is_symlink: false,
  modified_ms: null,
  mime_hint: null,
  hidden: false,
  readonly: false,
  online_only: false,
};
const activity: Activity = {
  job_id: 81,
  label: 'Move',
  status: 'running',
  bytes_done: 6,
  bytes_total: 64,
  revision: 1,
  detail: '',
  speed_bps: 1,
  eta_sec: 0,
  pausable: true,
};

beforeEach(() => {
  useJobs.setState({ items: [] });
  useActions.setState(useActions.getInitialState(), true);
  useFeedback.setState(useFeedback.getInitialState(), true);
});
afterEach(async () => {
  vi.restoreAllMocks();
  await resetTauriMock();
});

it('waits for a conflict choice before a move and only clears the originating cut', async () => {
  const calls = mockCommands({
    system_clipboard_write: () => ({ sequence: 75, revision: 'first' }),
    system_clipboard_read: () => ({
      sources: [file.uri],
      mode: 'move',
      sequence: 75,
      revision: 'first',
    }),
    transfer_conflicts: () => ({ collisions: 1, folders: 0, reviewed: ['ignored'] }),
    job_transfer: () => 81,
    system_clipboard_finish: () => true,
  });
  render(<FileDialogs />);
  await act(async () => {
    await clip([file], true);
    await pasteFiles(dest);
  });
  expect(useActions.getState().cut.size).toBe(1);
  expect(calls.some(([cmd]) => cmd === 'job_transfer')).toBe(false);
  fireEvent.click(screen.getByRole('button', { name: 'Keep both' }));
  await waitFor(() =>
    expect(calls).toContainEqual([
      'job_transfer',
      expect.objectContaining({
        request: { dest, sources: [file.uri], mode: 'move', conflict: 'auto_rename' },
      }),
    ]),
  );
  act(() => {
    updateJob(activity);
  });
  expect(calls.some(([cmd]) => cmd === 'system_clipboard_finish')).toBe(false);
  act(() => {
    updateJob({ ...activity, status: 'done', revision: 2 });
    updateJob(activity);
  });
  expect(useJobs.getState().items[0].status).toBe('done');
  expect(calls).toContainEqual(['system_clipboard_finish', { sequence: 75, revision: 'first' }]);
  await waitFor(() => expect(useActions.getState().cut.size).toBe(0));
});
it('never offers folder replacement and cancel enqueues nothing', async () => {
  const calls = mockCommands({ transfer_conflicts: () => ({ collisions: 1, folders: 1 }) });
  render(<FileDialogs />);
  await act(async () => {
    await pasteFiles(dest, { mode: 'copy', sources: [file.uri] });
  });
  expect(screen.queryByText('Replace files')).toBeNull();
  fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
  expect(screen.queryByRole('dialog')).toBeNull();
  expect(calls.map(([cmd]) => cmd)).toEqual(['transfer_conflicts']);
});
it('requires confirmation before requesting permanent deletion', async () => {
  const calls = mockCommands({ job_delete: () => 27 });
  render(<FeedbackHost />);
  let result: Promise<void> | undefined;
  act(() => {
    result = removeFiles([file], true);
  });
  expect(calls.some(([cmd]) => cmd === 'job_delete')).toBe(false);
  fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
  await act(async () => {
    await result;
  });
  expect(calls.some(([cmd]) => cmd === 'job_delete')).toBe(false);
  act(() => {
    result = removeFiles([file], true);
  });
  fireEvent.click(screen.getByRole('button', { name: 'Delete permanently' }));
  await act(async () => {
    await result;
  });
  expect(calls).toContainEqual([
    'job_delete',
    expect.objectContaining({
      sources: [file.uri],
      reviewed: [[false, false, 64, null]],
      permanent: true,
      confirmed: true,
    }),
  ]);
});

it('shows a bounded removal preview and checks the original selection after a refresh', async () => {
  const calls = mockCommands({ job_delete: () => 71 });
  render(<FeedbackHost />);
  const selection = Array.from({ length: 5 }, (_, i) => ({
    ...file,
    name: `photo ${i}.jpg`,
    uri: { scheme: 'local' as const, path: `D:\\album\\photo ${i}.jpg` },
    size: i + 100,
    modified_ms: 1000999 + i,
  }));
  let task: Promise<void> | undefined;
  act(() => {
    task = removeFiles(selection);
  });
  const dialog = screen.getByRole('alertdialog');
  expect(dialog.textContent).toContain('D:\\album\\photo 0.jpg');
  expect(dialog.textContent).toContain('and 2 more');
  expect(dialog.textContent).not.toContain('photo 4.jpg');
  expect(screen.getByRole('button', { name: 'Cancel' })).toBe(document.activeElement);
  selection[0].size = 888;
  selection[0].modified_ms += 10;
  selection[0].is_dir = true;
  fireEvent.click(screen.getByRole('button', { name: 'Move to Trash' }));
  await act(async () => {
    await task;
  });
  expect(calls).toContainEqual([
    'job_delete',
    expect.objectContaining({
      sources: selection.map((f) => f.uri),
      reviewed: Array.from({ length: 5 }, (_, i) => [false, false, i + 100, 1000999 + i]),
      permanent: false,
      confirmed: false,
    }),
  ]);
});

it('blocks replacement when two incoming items have the same filename', async () => {
  const calls = mockCommands({
    transfer_conflicts: () => ({ collisions: 2, folders: 0, duplicates: 1 }),
    job_transfer: () => 91,
  });
  const sources: VfsUri[] = [file.uri, { scheme: 'local', path: 'D:\\another\\readme.md' }];
  render(<FileDialogs />);
  await act(async () => {
    await pasteFiles(dest, { mode: 'move', sources });
  });
  expect(screen.getByText(/Several incoming items/)).toBeTruthy();
  expect(screen.queryByText('Replace files')).toBeNull();
  expect(screen.getByRole('button', { name: 'Skip' })).toBeTruthy();
  fireEvent.click(screen.getByRole('button', { name: 'Keep both' }));
  await waitFor(() =>
    expect(calls).toContainEqual([
      'job_transfer',
      expect.objectContaining({
        request: { dest, sources, mode: 'move', conflict: 'auto_rename' },
      }),
    ]),
  );
});

it('keeps a second cloud cut even when the first move finishes at the same OS counter', async () => {
  const first: FileEntry = { ...file, uri: { scheme: 'cloud', remote: 'Drive', path: 'one' } };
  const second: FileEntry = { ...file, uri: { scheme: 'cloud', remote: 'Drive', path: 'two' } };
  const revisions = ['first', 'second'];
  const calls = mockCommands({
    system_clipboard_write: () => ({ sequence: 93, revision: revisions.shift() }),
    system_clipboard_read: () => ({
      sources: [first.uri],
      mode: 'move',
      sequence: 93,
      revision: 'first',
    }),
    transfer_conflicts: () => ({ collisions: 0, folders: 0, duplicates: 0 }),
    job_transfer: () => 81,
    system_clipboard_finish: ({ revision }) => revision === 'second',
  });
  await clip([first], true);
  await pasteFiles(dest);
  await clip([second], true);
  await act(async () => {
    updateJob({ ...activity, status: 'done', revision: 2 });
  });
  expect(calls).toContainEqual(['system_clipboard_finish', { sequence: 93, revision: 'first' }]);
  expect(useActions.getState().cutId).toEqual({ sequence: 93, revision: 'second' });
  expect(useActions.getState().cut.size).toBe(1);
  expect(cancelCut()).toBe(true);
  await waitFor(() => expect(useActions.getState().cutId).toBeNull());
  expect(calls).toContainEqual(['system_clipboard_finish', { sequence: 93, revision: 'second' }]);
  expect(cancelCut()).toBe(false);
});

it('ignores a delayed clipboard refresh after a new cut or copy', async () => {
  let release!: () => void;
  const pending = new Promise<null>((resolve) => {
    release = () => resolve(null);
  });
  mockCommands({
    clipboard_cut: () => pending,
    system_clipboard_write: () => ({ sequence: 8, revision: 'active' }),
  });
  renderHook(() => useCutSelection());
  await clip([file], true);
  await act(async () => {
    release();
    await pending;
  });
  expect(useActions.getState().cutId?.revision).toBe('active');
  await clip([file], false);
  expect(cancelCut()).toBe(false);
  expect(useActions.getState().cut.size).toBe(0);
});

it('does not cancel a later cut if clearing the previous cut returns late', async () => {
  let finish!: () => void;
  const delayed = new Promise<true>((resolve) => {
    finish = () => resolve(true);
  });
  let revision = 0;
  mockCommands({
    system_clipboard_write: () => ({ sequence: 8, revision: String(++revision) }),
    system_clipboard_finish: () => delayed,
  });
  await clip([file], true);
  expect(cancelCut()).toBe(true);
  await clip([file], true);
  await act(async () => {
    finish();
    await delayed;
  });
  expect(useActions.getState().cutId?.revision).toBe('2');
});

it('keeps keyboard navigation inside a dialog and ignores hidden and disabled controls', () => {
  const close = vi.fn();
  render(
    <Panel title="Fixture" close={close}>
      <button type="button">Available</button>
      <button type="button" disabled>
        Unavailable
      </button>
      <input type="file" hidden aria-label="File input" />
      <div hidden>
        <button type="button">Hidden action</button>
      </div>
    </Panel>,
  );
  const panel = screen.getByRole('dialog');
  const last = screen.getByText('Available');
  const first = screen.getByRole('button', { name: 'Close dialog' });
  expect(document.activeElement).toBe(panel);
  fireEvent.keyDown(panel, { key: 'Tab', shiftKey: true });
  expect(document.activeElement).toBe(last);
  fireEvent.keyDown(last, { key: 'Tab' });
  expect(document.activeElement).toBe(first);
  fireEvent.keyDown(first, { key: 'Tab', shiftKey: true });
  expect(document.activeElement).toBe(last);
  fireEvent.keyDown(last, { key: 'Escape', isComposing: true });
  expect(close).not.toHaveBeenCalled();
  fireEvent.keyDown(last, { key: 'Escape' });
  expect(close).toHaveBeenCalledOnce();
});

it('cancels a slow name check, ignores a duplicate paste and never queues stale work', async () => {
  let release!: () => void;
  const blocked = new Promise<{ collisions: number; folders: number; duplicates: number }>(
    (resolve) => {
      release = () => resolve({ collisions: 0, folders: 0, duplicates: 0 });
    },
  );
  let attempt = 0;
  const calls = mockCommands({
    transfer_conflicts: () =>
      ++attempt === 1 ? blocked : { collisions: 1, folders: 0, duplicates: 0 },
    transfer_cancel_check: () => null,
    job_transfer: () => 92,
  });
  const move = { sources: [file.uri], mode: 'move' as const };
  render(<FileDialogs />);
  const first = pasteFiles(dest, move);
  await pasteFiles(dest, move);
  const dialog = await screen.findByRole(
    'dialog',
    { name: 'Checking destination' },
    { timeout: 5000 },
  );
  expect(attempt).toBe(1);
  fireEvent.keyDown(dialog, { key: 'Escape' });
  expect(calls).toContainEqual(['transfer_cancel_check', { request: expect.any(Number) }]);
  expect(useActions.getState().checking).toBeNull();
  await act(async () => {
    await pasteFiles(dest, move);
    release();
    await first;
  });
  expect(attempt).toBe(2);
  expect(useActions.getState().paste?.collisions).toBe(1);
  expect(calls.some(([name]) => name === 'job_transfer')).toBe(false);
  expect(screen.getByRole('dialog', { name: 'Files already exist' })).toBeDefined();
});

it('allows Escape before clipboard data arrives without clearing the original cut', async () => {
  let release!: () => void;
  const clipboard = new Promise((resolve) => {
    release = () => resolve({ mode: 'move', sources: [file.uri] });
  });
  const calls = mockCommands({ system_clipboard_read: () => clipboard });
  const task = pasteFiles(dest);
  expect(cancelPasteCheck()).toBe(true);
  expect(cancelPasteCheck()).toBe(false);
  release();
  await task;
  expect(calls.map(([name]) => name)).toEqual(['system_clipboard_read']);
});

it('passes the reviewed versions only for an explicit replacement', async () => {
  const reviewed = ['54fad1df99dd1102'];
  const calls = mockCommands({
    transfer_conflicts: () => ({ collisions: 1, folders: 0, duplicates: 0, reviewed }),
    job_transfer: () => 187,
  });
  render(<FileDialogs />);
  await act(async () => {
    await pasteFiles(dest, { mode: 'copy', sources: [file.uri] });
  });
  fireEvent.click(screen.getByRole('button', { name: 'Replace files' }));
  await waitFor(() =>
    expect(calls).toContainEqual([
      'job_transfer',
      expect.objectContaining({
        request: { dest, sources: [file.uri], mode: 'copy', conflict: 'overwrite', reviewed },
      }),
    ]),
  );
});

it('shows conflicting sizes and versions and lets users find names without narrowing the action', async () => {
  const entries = ['report.md', 'canvas.webp', 'print.png', 'archive.zip', 'Ảnh 10.cr3'];
  const sources = entries.map((name) => ({ scheme: 'local' as const, path: `D:\\other\\${name}` }));
  const details = entries.map((name, index) => [
    name,
    ['file', 120 + index, 1701000000000],
    ['file', 260 + index, 1702000000000],
  ]);
  const calls = mockCommands({
    transfer_conflicts: () => ({
      collisions: 5,
      duplicates: 0,
      folders: 0,
      details,
      reviewed: entries.map((_, i) => String(i)),
    }),
    job_transfer: () => 188,
  });
  render(<FileDialogs />);
  await act(async () => {
    await pasteFiles(dest, { mode: 'copy', sources });
  });
  expect(screen.getByText('120 B')).toBeTruthy();
  expect(screen.getByText('260 B').parentElement?.textContent).toContain('Newer');
  expect(screen.queryByText('Ảnh 10.cr3')).toBeNull();
  fireEvent.click(screen.getByRole('button', { name: 'Next names' }));
  expect(screen.getByText('Ảnh 10.cr3')).toBeTruthy();
  const search = screen.getByRole('searchbox', { name: 'Find a conflicting name' });
  fireEvent.change(search, { target: { value: 'missing' } });
  await screen.findByText('No matches');
  fireEvent.change(search, { target: { value: 'anh' } });
  expect(await screen.findByText('Ảnh 10.cr3')).toBeTruthy();
  expect(screen.getByText('Choices apply to all 5 conflicts.')).toBeTruthy();
  fireEvent.click(screen.getByRole('button', { name: 'Skip' }));
  await waitFor(() =>
    expect(calls).toContainEqual([
      'job_transfer',
      expect.objectContaining({ request: { sources, mode: 'copy', dest, conflict: 'skip' } }),
    ]),
  );
});

it('explains why a read-only destination cannot be replaced', async () => {
  mockCommands({
    transfer_conflicts: () => ({
      collisions: 1,
      folders: 1,
      duplicates: 0,
      details: [['readme.md', ['file', 64, 1], ['read_only', 32, 1]]],
    }),
  });
  await pasteFiles(dest, { sources: [file.uri], mode: 'copy' });
  render(<FileDialogs />);
  expect(screen.getByText('Read-only')).toBeTruthy();
  expect(screen.queryByRole('button', { name: 'Replace files' })).toBeNull();
  expect(screen.getByRole('button', { name: 'Keep both' })).toBeTruthy();
});

it('keeps Tab and Escape in the top dialog after the focused scan control disappears', () => {
  const first = vi.fn();
  const last = vi.fn();
  const dialogs = (scanning: boolean, busy = false) => (
    <>
      <Panel title="Underlying folder" close={first}>
        Folder
      </Panel>
      <Panel title="Storage" close={last} busy={busy}>
        {scanning ? (
          <button type="button">Stop scan</button>
        ) : (
          <button type="button" key="done">
            Recalculate
          </button>
        )}
      </Panel>
    </>
  );
  const view = render(dialogs(true));
  screen.getByText('Stop scan').focus();
  view.rerender(dialogs(false));
  expect(document.activeElement).toBe(document.body);
  fireEvent.keyDown(document.body, { key: 'Tab', shiftKey: true });
  expect(document.activeElement).toBe(screen.getByText('Recalculate'));
  screen.getByText('Recalculate').blur();
  view.rerender(dialogs(false, true));
  fireEvent.keyDown(document.body, { key: 'Escape' });
  expect(last).not.toHaveBeenCalled();
  view.rerender(dialogs(false));
  fireEvent.keyDown(document.body, { key: 'Escape' });
  expect(last).toHaveBeenCalledOnce();
  expect(first).not.toHaveBeenCalled();
});
