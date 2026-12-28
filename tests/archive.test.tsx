import { extractAll } from '../src/store/archive';
import { useDragSelection } from '../src/lib/fileDrag';
import { defaults } from '../src/lib/files';
import { afterEach, expect, it } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { mockCommands, resetTauriMock } from './tauriMock';
import {
  archivePassword,
  base,
  compress,
  extract,
  rememberPassword,
  useArchive,
} from '../src/store/archive';
import { openEntry } from '../src/lib/files';
import { useWorkspace, current } from '../src/store/panesStore';
import { ArchiveDialog } from '../src/components/modals/ArchiveDialog';

const folder = { scheme: 'local', path: 'C:\\fixture' } as const;
const uri = { scheme: 'local', path: 'C:\\fixture\\t.tar.gz' } as const;
const entry = {
  uri,
  name: 't.tar.gz',
  is_dir: false,
  is_archive: true,
  is_symlink: false,
  readonly: false,
  online_only: false,
  hidden: false,
  modified_ms: null,
  size: 2,
  mime_hint: null,
};
afterEach(async () => {
  await resetTauriMock();
  useWorkspace.setState(useWorkspace.getInitialState(), true);
  useArchive.setState({ plan: null });
  rememberPassword(uri, '');
});
it('opens archives as folders and scopes a transient password to a single source', () => {
  const calls = mockCommands({});
  openEntry('left', entry);
  expect(current(useWorkspace.getState().left).uri).toEqual({
    scheme: 'archive',
    outer: uri,
    inner_path: '',
  });
  rememberPassword(uri, 'fixture-password');
  expect(archivePassword({ scheme: 'archive', outer: uri, inner_path: 'sub' })).toBe(
    'fixture-password',
  );
  expect(archivePassword(folder)).toBeNull();
  expect(JSON.stringify(useWorkspace.getState())).not.toContain('fixture-password');
  expect(calls.some(([cmd]) => cmd === 'system_open')).toBe(false);
});
it('offers a safe destination for multipart names and extraction here', () => {
  expect(base('backup.7z.001')).toBe('backup');
  expect(base('new.tar.xz')).toBe('new');
  expect(base('📦.Final.TAR.GZ')).toBe('📦.Final');
  expect(base('.env')).toBe('.env');
  extract(entry, folder, true);
  expect(useArchive.getState().plan?.name).toBe('');
});
it('submits the selected format and keeps colliding names', async () => {
  const calls = mockCommands({ job_archive: () => 941 });
  compress([entry], folder, '.zip');
  render(<ArchiveDialog />);
  fireEvent.change(screen.getByLabelText('Format'), { target: { value: '.7z' } });
  fireEvent.click(screen.getByRole('button', { name: 'Compress' }));
  await waitFor(() => expect(useArchive.getState().plan).toBeNull());
  expect(calls).toContainEqual([
    'job_archive',
    expect.objectContaining({
      request: {
        action: 'compress',
        sources: [uri],
        dest: folder,
        name: 't.7z',
        level: 5,
        password: null,
        conflict: 'auto_rename',
      },
    }),
  ]);
});

it('extracts by dragging between panes without asking the OS to drag a virtual path', async () => {
  const calls = mockCommands({
    transfer_conflicts: () => ({ collisions: 0, folders: 0 }),
    job_transfer: () => 140,
  });
  const file = {
    ...entry,
    uri: { scheme: 'archive', outer: uri, inner_path: 'data.txt' } as const,
    name: 'data.txt',
    is_archive: false,
  };
  const selection = { names: new Set(['data.txt']), anchor: 'data.txt', active: 'data.txt' };
  function Source() {
    const drag = useDragSelection({
      uri: { ...file.uri, inner_path: '' },
      display: defaults,
      selection,
      items: [file],
      count: 1,
      focus: () => {},
      setSelection: () => {},
      refresh: () => {},
      change: () => {},
    });
    return (
      <div onMouseDown={(e) => drag.down(e, 0, file)} onMouseMove={drag.move}>
        source
      </div>
    );
  }
  render(
    <>
      <Source />
      <div data-location="C:\Output">destination</div>
    </>,
  );
  const dest = screen.getByText('destination');
  const source = screen.getByText('source');
  const original = document.elementFromPoint;
  document.elementFromPoint = () => dest;
  try {
    fireEvent.mouseDown(source, { button: 0, buttons: 1, clientX: 3, clientY: 1 });
    fireEvent.mouseMove(source, { buttons: 1, clientX: 180, clientY: 95 });
    expect(dest.dataset.drop).toBe('true');
    fireEvent.mouseUp(dest, { clientX: 180, clientY: 95 });
    await waitFor(() =>
      expect(calls).toContainEqual([
        'job_transfer',
        expect.objectContaining({
          request: expect.objectContaining({
            mode: 'copy',
            sources: [file.uri],
            dest: { scheme: 'local', path: 'C:\\Output' },
          }),
        }),
      ]),
    );
    expect(calls.some(([cmd]) => cmd === 'system_drag')).toBe(false);
    expect(dest.dataset.drop).toBeUndefined();
  } finally {
    document.elementFromPoint = original;
  }
});

it('targets the outer archive folder even when extracting from a nested folder', () => {
  extractAll({ scheme: 'archive', outer: uri, inner_path: 'inner/another' });
  expect(useArchive.getState().plan).toEqual({
    kind: 'extract',
    folder,
    files: [{ uri, name: 't.tar.gz' }],
    name: 't',
    format: '',
  });
});

it('checks an archive name without sending its password to the review', async () => {
  const calls = mockCommands({
    archive_conflicts: () => ({
      collisions: 1,
      duplicates: 0,
      folders: 0,
      details: [['t.zip', null, ['file', 42, 1234]]],
      reviewed: ['existing-archive'],
    }),
    job_archive: () => 942,
  });
  compress([entry], folder, '.zip');
  render(<ArchiveDialog />);
  for (const field of ['Archive password', 'Confirm archive password']) {
    fireEvent.change(screen.getByLabelText(field), { target: { value: 'private-fixture' } });
  }
  fireEvent.change(screen.getByLabelText('If a name exists'), { target: { value: 'overwrite' } });
  fireEvent.click(screen.getByRole('button', { name: /Review replacements/ }));
  await screen.findByText('t.zip');
  expect(calls).toContainEqual([
    'archive_conflicts',
    {
      request: expect.any(Number),
      name: 't.zip',
      sources: [uri],
      dest: folder,
    },
  ]);
  expect(JSON.stringify(calls)).not.toContain('private-fixture');
  expect(screen.queryByLabelText('Archive password')).toBeNull();
  fireEvent.click(screen.getByRole('button', { name: 'Replace 1 file' }));
  await waitFor(() => expect(useArchive.getState().plan).toBeNull());
  expect(calls).toContainEqual([
    'job_archive',
    expect.objectContaining({
      request: expect.objectContaining({
        password: 'private-fixture',
        conflict: 'overwrite',
        reviewed: ['existing-archive'],
        name: 't.zip',
      }),
    }),
  ]);
});
it('offers to skip existing folders without a replacement option on extract', async () => {
  const calls = mockCommands({ job_archive: () => 943 });
  extract(entry, folder);
  render(<ArchiveDialog />);
  expect(screen.queryByRole('option', { name: 'Replace' })).toBeNull();
  fireEvent.change(screen.getByLabelText('If a name exists'), { target: { value: 'skip' } });
  expect(screen.getByText(/Skip extraction if this subfolder/)).toBeTruthy();
  fireEvent.click(screen.getByRole('button', { name: 'Extract' }));
  await waitFor(() =>
    expect(calls).toContainEqual([
      'job_archive',
      expect.objectContaining({
        request: expect.objectContaining({ action: 'extract', folder: 't', conflict: 'skip' }),
      }),
    ]),
  );
});
