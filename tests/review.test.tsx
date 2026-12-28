import { afterEach, expect, it } from 'vitest';
import { render, fireEvent, screen, waitFor } from '@testing-library/react';
import { mockCommands, resetTauriMock } from './tauriMock';
import { ReviewDialog } from '../src/components/modals/ReviewDialog';
import {
  folderReview,
  useReview,
  closeReview,
  scanReview,
  automaticSelection,
  remainingCopies,
  submitReview,
  type Report,
  type Row,
} from '../src/store/review';
import { folderMenu } from '../src/components/browser/folderMenu';

const left = { scheme: 'local', path: 'C:\\A' } as const;
const right = { scheme: 'local', path: 'C:\\B' } as const;
const row = (relative: string, status: Row['status'], group: number | null = null): Row => ({
  relative,
  status,
  group,
  left:
    status === 'extra'
      ? null
      : { uri: { ...left, path: left.path + '\\' + relative }, size: 3, modified: 100, dir: false },
  right:
    status === 'missing' || status === 'duplicate'
      ? null
      : {
          uri: { ...right, path: right.path + '\\' + relative },
          size: 4,
          modified: 200,
          dir: false,
        },
});
const compare: Report = {
  token: 'review',
  skipped: 1,
  same: 1,
  rows: [
    row('old', 'different'),
    row('new', 'missing'),
    row('keep', 'extra'),
    row('conflict', 'blocked'),
  ],
};
const duplicates: Report = {
  token: 'groups',
  skipped: 2,
  same: 0,
  rows: [
    row('one', 'duplicate', 1),
    row('two', 'duplicate', 1),
    row('three', 'duplicate', 2),
    row('four', 'duplicate', 2),
    row('five', 'duplicate', 2),
  ],
};
afterEach(async () => {
  closeReview();
  await resetTauriMock();
});

it('offers a comparison for a local pair and protects destination-only and blocked rows', async () => {
  const calls = mockCommands({
    review_folders: () => compare,
    review_cancel: () => null,
    job_sync: () => 121,
  });
  expect(folderMenu('left', { scheme: 'cloud', remote: 'example', path: '' })).toHaveLength(0);
  const menu = folderMenu('left', left, right);
  menu[0].run?.();
  const state = useReview.getState();
  render(<ReviewDialog start={state.start!} />);
  fireEvent.click(screen.getByRole('button', { name: 'Compare' }));
  fireEvent.click(await screen.findByRole('button', { name: 'Select new and changed' }));
  const submit = screen.getByRole('button', { name: 'Copy selected' }) as HTMLButtonElement;
  expect(submit.disabled).toBe(true);
  fireEvent.click(screen.getByLabelText(/Permanently replace/));
  expect(submit.disabled).toBe(false);
  fireEvent.click(submit);
  await waitFor(() => expect(useReview.getState().start).toBeNull());
  expect(calls).toContainEqual([
    'job_sync',
    expect.objectContaining({
      selection: { action: 'copy', token: 'review', selected: [0, 1], overwrite: true },
    }),
  ]);
  expect(calls.some(([k]) => k === 'review_cancel')).toBe(true);
});
it('keeps one copy in each group and requires a second action to trash matches', async () => {
  const calls = mockCommands({
    review_folders: () => duplicates,
    job_sync: () => 42,
    review_cancel: () => null,
  });
  folderReview('duplicates', 'left', left);
  render(<ReviewDialog start={useReview.getState().start!} />);
  fireEvent.click(screen.getByRole('button', { name: 'Find duplicates' }));
  fireEvent.click(await screen.findByRole('button', { name: /except the first/ }));
  const picks = automaticSelection(duplicates.rows, 'duplicates');
  expect([...picks]).toEqual([1, 3, 4]);
  expect([...remainingCopies(duplicates.rows, picks).values()]).toEqual([1, 1]);
  expect(await submitReview('duplicates', duplicates, new Set([0, 1]), true)).toBe(false);
  expect(await submitReview('duplicates', duplicates, picks, false)).toBe(false);
  expect(calls.some(([k]) => k === 'job_sync')).toBe(false);
  fireEvent.click(screen.getByLabelText(/after verifying/));
  fireEvent.click(screen.getByRole('button', { name: 'Move to Trash' }));
  await waitFor(() => expect(useReview.getState().start).toBeNull());
  expect(calls).toContainEqual([
    'job_sync',
    expect.objectContaining({
      selection: {
        action: 'trash_duplicates',
        token: 'groups',
        selected: [1, 3, 4],
        confirmed: true,
      },
    }),
  ]);
});
it('releases cancelled plans and never displays a stale scan', async () => {
  let resolve!: (r: Report) => void;
  const calls = mockCommands({
    review_cancel: () => null,
    review_folders: () =>
      new Promise<Report>((done) => {
        resolve = done;
      }),
  });
  const pending = scanReview({
    source: left,
    destination: right,
    include_hidden: false,
    verify: true,
  });
  closeReview();
  resolve(compare);
  await pending;
  expect(useReview.getState().report).toBeNull();
  expect(calls.some(([k]) => k === 'review_cancel')).toBe(true);
});
