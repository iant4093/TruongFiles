import { afterEach, it, expect } from 'vitest';
import { act, render, screen, fireEvent, waitFor } from '@testing-library/react';
import type { FileEntry } from '../src/lib/files';
import { formats } from '../src/lib/media';
import { convertMenu } from '../src/components/browser/convertMenu';
import { ConvertDialog } from '../src/components/modals/ConvertDialog';
import { useConvert, convertTo, closeConvert } from '../src/store/convert';
import { mockCommands, resetTauriMock } from './tauriMock';

const folder = { scheme: 'local', path: 'C:\\fixture' } as const;
const file = (name: string): FileEntry => ({
  name,
  uri: { ...folder, path: folder.path + '\\' + name },
  size: 100,
  is_dir: false,
  is_symlink: false,
  is_archive: false,
  online_only: false,
  hidden: false,
  modified_ms: 1,
  readonly: false,
  mime_hint: null,
});
afterEach(async () => {
  closeConvert();
  await resetTauriMock();
});
it('filters conversion targets across the entire selection', () => {
  expect(formats([file('a.CR3'), file('b.jpg')])).toContain('pdf');
  expect(formats([file('a.csv'), file('b.pdf')])).toEqual([]);
  expect(formats([file('a.md'), file('b.png')])).toEqual([]);
  expect(formats([file('a.m4a'), file('b.MOV')])).toEqual(['mp3', 'flac', 'wav']);
  expect(formats([file('x.tsv')])).toEqual(['json', 'csv', 'parquet']);
  expect(formats([{ ...file('1.png'), online_only: true }])).toEqual([]);
  expect(
    formats([{ ...file('f.csv'), uri: { scheme: 'cloud', remote: 'test', path: 'f.csv' } }]),
  ).toEqual([]);
  expect(convertMenu([file('x.foo')], folder)).toHaveLength(0);
});
it('queues one-click Discord MP4 and keeps both names', async () => {
  const calls = mockCommands({ job_convert: () => 711 });
  const [menu] = convertMenu([file('one.mp4')], folder);
  menu.children?.find((c) => c.label.includes('Discord'))?.run?.();
  await waitFor(() =>
    expect(calls).toContainEqual([
      'job_convert',
      expect.objectContaining({
        request: expect.objectContaining({
          name: null,
          target_format: 'discord',
          conflict: 'auto_rename',
        }),
      }),
    ]),
  );
  expect(useConvert.getState().plan).toBeNull();
});
it('supports changing destination and ordering a single photo PDF', async () => {
  const dest = { ...folder, path: 'C:\\other' };
  const calls = mockCommands({ select_path: () => dest, job_convert: () => 712 });
  const files = [file('a.jpg'), file('b.ARW')];
  convertTo(files, folder, 'pdf');
  render(<ConvertDialog />);
  fireEvent.click(screen.getByTitle('Change destination'));
  await screen.findByText(dest.path);
  fireEvent.click(screen.getByLabelText('Move page down'));
  fireEvent.change(screen.getByLabelText('File name'), { target: { value: 'Album' } });
  fireEvent.click(screen.getByRole('button', { name: 'Create PDF' }));
  await waitFor(() => expect(useConvert.getState().plan).toBeNull());
  expect(calls).toContainEqual([
    'job_convert',
    expect.objectContaining({
      request: expect.objectContaining({
        sources: [files[1].uri, files[0].uri],
        dest,
        name: 'Album.pdf',
        target_format: 'pdf',
      }),
    }),
  ]);
});
it('validates dimensions and requires explicit confirmation before replacing', async () => {
  const calls = mockCommands({
    convert_conflicts: () => ({
      collisions: 1,
      folders: 0,
      duplicates: 0,
      reviewed: ['saved-version'],
      details: [['photo.webp', null, ['file', 1200, 1000]]],
    }),
    job_convert: () => 713,
  });
  convertTo([file('photo.png')], folder, 'webp');
  render(<ConvertDialog />);
  const button = screen.getByRole('button', { name: 'Convert' }) as HTMLButtonElement;
  fireEvent.click(screen.getByRole('checkbox'));
  const size = screen.getByLabelText('Maximum pixels');
  fireEvent.change(size, { target: { value: '0' } });
  expect(button.disabled).toBe(true);
  fireEvent.change(size, { target: { value: '1600' } });
  expect(button.disabled).toBe(false);
  fireEvent.change(screen.getByLabelText('If a file exists'), { target: { value: 'overwrite' } });
  expect(button.textContent).toContain('Review replacements');
  fireEvent.click(button);
  await screen.findByText('photo.webp');
  expect(document.activeElement).toBe(screen.getByRole('button', { name: 'Back' }));
  expect(calls.some(([cmd]) => cmd === 'job_convert')).toBe(false);
  fireEvent.click(screen.getByRole('button', { name: 'Replace 1 file' }));
  await waitFor(() =>
    expect(calls).toContainEqual([
      'job_convert',
      expect.objectContaining({
        request: expect.objectContaining({
          name: 'photo.webp',
          max_dimension: 1600,
          conflict: 'overwrite',
          reviewed: ['saved-version'],
        }),
      }),
    ]),
  );
});

it('cancels outstanding checks and ignores their replies after an edit', async () => {
  let finish!: (value: unknown) => void;
  const delayed = new Promise((resolve) => {
    finish = resolve;
  });
  let checks = 0;
  const calls = mockCommands({
    convert_conflicts: () =>
      ++checks === 1 ? delayed : { collisions: 0, duplicates: 0, folders: 0 },
    transfer_cancel_check: () => {},
    job_convert: () => 714,
  });
  convertTo([file('a.csv')], folder, 'json');
  render(<ConvertDialog />);
  fireEvent.change(screen.getByLabelText('If a file exists'), { target: { value: 'overwrite' } });
  fireEvent.click(screen.getByRole('button', { name: /Review replacements/ }));
  await screen.findByText(/Checking existing names/);
  fireEvent.click(screen.getByRole('button', { name: 'Back' }));
  expect(calls).toContainEqual(['transfer_cancel_check', { request: expect.any(Number) }]);
  fireEvent.change(screen.getByLabelText('File name'), { target: { value: 'new' } });
  fireEvent.click(screen.getByRole('button', { name: /Review replacements/ }));
  await screen.findByText('No files will be replaced.');
  await act(async () =>
    finish({ collisions: 1, reviewed: ['old'], details: [['a.json', null, ['file', 2, 0]]] }),
  );
  expect(screen.queryByText('a.json')).toBeNull();
  expect(calls.filter(([name]) => name === 'job_convert')).toHaveLength(0);
  fireEvent.click(screen.getByRole('button', { name: 'Convert' }));
  await waitFor(() =>
    expect(calls).toContainEqual([
      'job_convert',
      expect.objectContaining({
        request: expect.objectContaining({ name: 'new.json', reviewed: [] }),
      }),
    ]),
  );
});
it('makes incomplete replacements unavailable and preserves settings on back', async () => {
  const calls = mockCommands({
    convert_conflicts: () => ({ collisions: 2, duplicates: 0, folders: 0, reviewed: ['one'] }),
    job_convert: () => 715,
  });
  convertTo([file('a.csv'), file('b.csv')], folder, 'json');
  render(<ConvertDialog />);
  fireEvent.change(screen.getByLabelText('If a file exists'), { target: { value: 'overwrite' } });
  fireEvent.click(screen.getByRole('button', { name: /Review replacements/ }));
  await screen.findByText(/Some files could not be checked/);
  expect(screen.queryByRole('button', { name: /Replace/ })).toBeNull();
  fireEvent.click(screen.getByRole('button', { name: 'Back' }));
  fireEvent.change(screen.getByLabelText('If a file exists'), { target: { value: 'skip' } });
  fireEvent.click(screen.getByRole('button', { name: 'Convert' }));
  await waitFor(() =>
    expect(calls).toContainEqual([
      'job_convert',
      expect.objectContaining({
        request: expect.objectContaining({ conflict: 'skip', target_format: 'json', reviewed: [] }),
      }),
    ]),
  );
});
