import { afterEach, expect, it, vi } from 'vitest';
import { act, fireEvent, render, renderHook, screen, waitFor } from '@testing-library/react';
import { emit } from '@tauri-apps/api/event';
import { mockCommands, resetTauriMock } from './tauriMock';
import { Transfers } from '../src/components/jobs/Transfers';
import {
  useJobs,
  useJobEvents,
  enqueue,
  clearJobs,
  updateJob,
  type Activity,
} from '../src/store/jobsStore';
import { useWorkspace, current } from '../src/store/panesStore';
import { useEditors } from '../src/store/editorStore';
import { useBrowser, cleared, type Table } from '../src/store/browser';
import { defaults } from '../src/lib/files';
import type { VfsUri } from '../src/lib/vfsUri';

const dest: VfsUri = { scheme: 'local', path: 'D:\\Photos' };
const drive: VfsUri = { scheme: 'cloud', remote: 'Drive', path: 'Trip' };
const sample: Activity = {
  job_id: 1,
  label: 'Copy · sunset.jpg',
  destination: dest,
  status: 'running',
  revision: 1,
  generation: 0,
  bytes_done: 100,
  bytes_total: 200,
  pausable: true,
  speed_bps: 20,
  eta_sec: 5,
  detail: '',
};
const table = (uri: VfsUri): Table => ({
  uri,
  refresh: vi.fn(),
  count: 0,
  items: [],
  selection: cleared(),
  display: defaults,
  setSelection: vi.fn(),
  change: vi.fn(),
  focus: vi.fn(),
});
const done = (id: number): Activity => ({
  ...sample,
  job_id: id,
  status: 'done',
  revision: 3,
  bytes_done: 200,
  detail: '1 completed',
});
afterEach(async () => {
  vi.useRealTimers();
  await resetTauriMock();
  useJobs.setState(useJobs.getInitialState(), true);
  useWorkspace.setState(useWorkspace.getInitialState(), true);
  useBrowser.setState(useBrowser.getInitialState(), true);
  useEditors.setState(useEditors.getInitialState(), true);
});
it('identifies simultaneous jobs, opens the exact output folder and reuses its existing tab', async () => {
  const commands = mockCommands({ job_pause: () => null, job_cancel: () => null });
  updateJob(sample);
  updateJob({ ...sample, job_id: 2, destination: drive, label: 'Copy · forecast.csv' });
  render(<Transfers />);
  expect(screen.getByRole('progressbar', { name: sample.label }).getAttribute('value')).toBe('50');
  expect(screen.getAllByText(/5 sec left/)).toHaveLength(2);
  fireEvent.click(screen.getByRole('button', { name: 'Pause · Copy · forecast.csv' }));
  fireEvent.click(screen.getByRole('button', { name: 'Cancel · Copy · sunset.jpg' }));
  expect(commands).toContainEqual([
    'job_pause',
    expect.objectContaining({ jobId: 2, paused: true }),
  ]);
  expect(commands).toContainEqual(['job_cancel', expect.objectContaining({ jobId: 1 })]);
  const show = screen.getByRole('button', { name: 'Open destination · cloud://Drive/Trip' });
  fireEvent.click(show);
  fireEvent.click(show);
  expect(current(useWorkspace.getState().left).uri).toEqual(drive);
  expect(useWorkspace.getState().left.tabs).toHaveLength(2);
  act(() => updateJob({ ...sample, revision: 2, status: 'paused' }));
  expect(screen.getAllByText(/5 sec left/)).toHaveLength(1);
  expect(screen.getByRole('button', { name: 'Resume · Copy · sunset.jpg' })).toBeTruthy();
});

it('coalesces completions and refreshes only related local folders or accounts', () => {
  vi.useFakeTimers();
  const left = table({ scheme: 'local', path: 'd:/photos/Originals' });
  const right = table(drive);
  useBrowser.setState({ left, right });
  for (let i = 1; i <= 20; i++) updateJob(done(i));
  vi.advanceTimersByTime(100);
  expect(left.refresh).toHaveBeenCalledTimes(1);
  expect(right.refresh).not.toHaveBeenCalled();
  updateJob({
    ...done(21),
    destination: { scheme: 'local', path: 'D:\\Photos2' },
    source_folder: { scheme: 'cloud', remote: 'Drive', path: 'Tripod' },
  });
  updateJob({ ...done(22), destination: { scheme: 'cloud', remote: 'Another', path: 'Trip' } });
  vi.advanceTimersByTime(100);
  expect(left.refresh).toHaveBeenCalledTimes(1);
  expect(right.refresh).not.toHaveBeenCalled();
  updateJob({ ...done(23), source_folder: drive });
  vi.advanceTimersByTime(100);
  expect(left.refresh).toHaveBeenCalledTimes(2);
  expect(right.refresh).toHaveBeenCalledTimes(1);
  updateJob(done(24));
  useBrowser.setState({ left: null });
  vi.advanceTimersByTime(100);
  expect(left.refresh).toHaveBeenCalledTimes(2);
});

it('keeps active tasks across a clear, ignores late history and retains newer completions', async () => {
  let resolve!: (rows: Activity[]) => void;
  const loading = new Promise<Activity[]>((r) => {
    resolve = r;
  });
  const calls = mockCommands({ job_list: () => loading });
  renderHook(() => useJobEvents());
  await waitFor(() => expect(calls.some(([cmd]) => cmd === 'job_list')).toBe(true));
  await act(async () => {
    await emit('jobs:update', sample);
    await emit('jobs:update', { ...done(3), generation: 1 });
    await emit('jobs:cleared', { generation: 1, active: [1] });
    await emit('jobs:update', done(2));
    resolve([sample, done(2)]);
  });
  expect(useJobs.getState().items.map((i) => i.job_id)).toEqual([1, 3]);
  await act(async () => {
    await emit('jobs:update', { ...done(1), generation: 1 });
    await emit('jobs:cleared', { generation: 2, active: [] });
    await emit('jobs:cleared', { generation: 1, active: [1] });
    await emit('jobs:update', { ...sample, revision: 2, generation: 1 });
  });
  expect(useJobs.getState().items).toEqual([]);
});

it('settles a fast task once even when its completion has already been cleared', async () => {
  const finish = vi.fn();
  mockCommands({
    job_transfer: () => {
      updateJob(done(9));
      clearJobs({ generation: 1, active: [] });
      return 9;
    },
  });
  await enqueue('job_transfer', {}, finish);
  updateJob(done(9));
  expect(finish).toHaveBeenCalledOnce();
  expect(finish).toHaveBeenCalledWith(done(9));
  expect(useJobs.getState().items).toEqual([]);
});
