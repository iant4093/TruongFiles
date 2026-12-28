import { afterEach, expect, it } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { mockCommands, resetTauriMock } from './tauriMock';
import { BatchRename } from '../src/components/modals/BatchRename';
import { batchRename, canRenameMany, closeBatch, useBatch } from '../src/store/batchRename';
import type { FileEntry } from '../src/lib/files';

const files: FileEntry[] = ['a.jpg', 'b.jpg'].map((name) => ({
  name,
  uri: { scheme: 'local', path: 'C:\\fixture\\' + name },
  hidden: false,
  readonly: false,
  is_archive: false,
  is_symlink: false,
  is_dir: false,
  online_only: false,
  modified_ms: 100,
  size: 42,
  mime_hint: null,
}));
afterEach(async () => {
  await resetTauriMock();
  closeBatch();
});
it('detects unsuitable selections', () => {
  expect(canRenameMany(files)).toBe(true);
  expect(canRenameMany(files.slice(0, 1))).toBe(false);
  expect(canRenameMany([files[0], { ...files[1], is_symlink: true }])).toBe(false);
});
it('requires a current conflict-free preview before queuing grouped rename', async () => {
  const calls = mockCommands({
    batch_rename_preview: ({ request }) => {
      const { prefix } = (request as { rule: { prefix: string } }).rule;
      return {
        revision: 'stamp-' + prefix,
        rows: files.map((f) => ({ from: f.name, to: prefix + f.name, issue: null })),
        changed: prefix ? 2 : 0,
        conflicts: prefix === 'conflict' ? 1 : 0,
      };
    },
    job_batch_rename: () => 999,
  });
  batchRename(files);
  render(<BatchRename files={files} />);
  const go = screen.getByRole('button', { name: 'Rename' }) as HTMLButtonElement;
  expect(go.disabled).toBe(true);
  fireEvent.change(screen.getByLabelText('Prefix'), { target: { value: 'conflict' } });
  await screen.findByText('1 name needs attention', {}, { timeout: 10000 });
  expect(go.disabled).toBe(true);
  fireEvent.click(screen.getByLabelText('Add numbers'));
  fireEvent.change(screen.getByLabelText('Prefix'), { target: { value: 'Trip ' } });
  await waitFor(() => expect(go.disabled).toBe(false), { timeout: 10000 });
  fireEvent.click(go);
  await waitFor(() => expect(useBatch.getState().files).toBeNull());
  expect(calls).toContainEqual([
    'job_batch_rename',
    expect.objectContaining({
      revision: 'stamp-Trip ',
      request: {
        sources: files.map((f) => f.uri),
        rule: expect.objectContaining({
          prefix: 'Trip ',
          counter: expect.objectContaining({ start: 1, width: 3 }),
          include_extension: false,
        }),
      },
    }),
  ]);
});
