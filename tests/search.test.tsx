import { StrictMode } from 'react';
import { afterEach, it, expect } from 'vitest';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { mockCommands, resetTauriMock } from './tauriMock';
import { useIndex, useIndexEvents, type Source } from '../src/store/search';
import { emit } from '@tauri-apps/api/event';
import { useWorkspace, current } from '../src/store/panesStore';
import { useBrowser } from '../src/store/browser';
import { IndexPanel } from '../src/components/search/IndexPanel';
import { FindLocation } from '../src/components/search/Find';
import { type VfsUri } from '../src/lib/vfsUri';

const folder: VfsUri = { scheme: 'local', path: 'C:\\Fixture' };
const hit = {
  uri: { scheme: 'local', path: 'C:\\Fixture\\file.jpg' },
  name: 'file.jpg',
  size: 4,
  is_dir: false,
  modified_ms: 0,
  score: 42,
};
afterEach(async () => {
  await resetTauriMock();
  useBrowser.setState(useBrowser.getInitialState(), true);
  useWorkspace.setState(useWorkspace.getInitialState(), true);
  useIndex.setState(useIndex.getInitialState(), true);
});

it('does not start a scan on mount or while picking folders', async () => {
  const calls = mockCommands({ select_path: () => folder, index_trigger: () => 5 });
  render(<IndexPanel />);
  expect(calls.some(([cmd]) => cmd === 'index_trigger')).toBe(false);
  fireEvent.click(screen.getByText('Choose another folder'));
  await screen.findByText('C:\\Fixture');
  expect(calls.some(([cmd]) => cmd === 'index_trigger')).toBe(false);
  fireEvent.click(screen.getByText('Start indexing (1)'));
  await waitFor(() =>
    expect(calls).toContainEqual([
      'index_trigger',
      expect.objectContaining({ options: { uri: folder, ignore: [], content: false } }),
    ]),
  );
});
it('ignores late search results and reveals a file without launching an app', async () => {
  let delayed: (rows: unknown[]) => void = () => {};
  const first = new Promise((resolve) => {
    delayed = resolve;
  });
  const calls = mockCommands({ search_query: ({ query }) => (query === 'first' ? first : [hit]) });
  render(<FindLocation />);
  const input = screen.getByRole('searchbox');
  fireEvent.change(input, { target: { value: 'first' } });
  await waitFor(() => expect(calls.some(([cmd]) => cmd === 'search_query')).toBe(true));
  fireEvent.change(input, { target: { value: 'second' } });
  await screen.findByText('file.jpg');
  await act(async () => {
    delayed([{ ...hit, name: 'stale.png' }]);
  });
  expect(screen.queryByText('stale.png')).toBeNull();
  fireEvent.keyDown(input, { key: 'Enter' });
  expect(current(useWorkspace.getState().left).uri).toEqual(folder);
  expect(useBrowser.getState().reveal?.name).toBe('file.jpg');
  expect(calls.some(([cmd]) => cmd === 'system_open')).toBe(false);
});

it('reuses an on-demand scan while typing, refreshes on F5, and releases it on clear or close', async () => {
  useIndex.setState({ scope: folder });
  const calls = mockCommands({ search_query: () => [hit] });
  const queries = () =>
    calls
      .filter(([cmd]) => cmd === 'search_query')
      .map(([, args]) => (args as { session: number }).session);
  const { unmount } = render(
    <StrictMode>
      <FindLocation />
    </StrictMode>,
  );
  const input = screen.getByRole('searchbox');
  const enter = (value: string) => fireEvent.change(input, { target: { value } });
  enter('file');
  await waitFor(() => expect(queries()).toHaveLength(1));
  enter('file ext:jpg');
  await waitFor(() => expect(queries()).toHaveLength(2));
  expect(queries()[0]).toBe(queries()[1]);
  const order = calls
    .filter(([cmd]) => cmd === 'search_query')
    .map(([, args]) => (args as { request: number }).request);
  expect(order[1]).toBeGreaterThan(order[0]);
  expect(calls.some(([cmd]) => cmd === 'search_cancel')).toBe(false);
  fireEvent.keyDown(input, { key: 'F5' });
  await waitFor(() => expect(queries()).toHaveLength(3));
  expect(queries()[2]).toBeGreaterThan(queries()[1]);
  expect(calls).toContainEqual(['search_cancel', { session: queries()[0] }]);
  enter('');
  expect(calls).toContainEqual(['search_cancel', { session: queries()[2] }]);
  enter('jpg');
  await waitFor(() => expect(queries()).toHaveLength(4));
  unmount();
  expect(calls).toContainEqual(['search_cancel', { session: queries()[3] }]);
});

it('starts indexed results immediately and honors a quick Ctrl+Enter without opening the file', async () => {
  let send!: (rows: unknown[]) => void;
  const answer = new Promise((resolve) => {
    send = resolve;
  });
  const calls = mockCommands({ search_query: () => answer });
  render(<FindLocation />);
  const input = screen.getByRole('searchbox');
  fireEvent.change(input, { target: { value: 'panorama' } });
  expect(calls.some(([cmd]) => cmd === 'search_query')).toBe(true);
  fireEvent.keyDown(input, { key: 'Enter', ctrlKey: true });
  await act(async () => {
    send([hit]);
  });
  expect(useWorkspace.getState().left.tabs).toHaveLength(2);
  expect(current(useWorkspace.getState().left).uri).toEqual(folder);
  expect(useBrowser.getState().reveal?.name).toBe('file.jpg');
  expect(calls.some(([cmd]) => cmd === 'system_open')).toBe(false);
});

it('cancels an early Enter when the user changes the query and exposes the active keyboard choice', async () => {
  let send!: (rows: unknown[]) => void;
  const answer = new Promise((resolve) => {
    send = resolve;
  });
  const second = { ...hit, name: 'other.jpg', uri: { ...hit.uri, path: 'C:\\Fixture\\other.jpg' } };
  const calls = mockCommands({
    search_query: ({ query }) => (query === 'oldquery' ? answer : [hit, second]),
  });
  render(<FindLocation />);
  const input = screen.getByRole('searchbox');
  fireEvent.change(input, { target: { value: 'oldquery' } });
  fireEvent.keyDown(input, { key: 'Enter' });
  fireEvent.change(input, { target: { value: 'newquery' } });
  const list = await screen.findAllByRole('option');
  await act(async () => {
    send([second]);
  });
  expect(list).toHaveLength(2);
  expect(input.getAttribute('aria-activedescendant')).toBe(list[0].id);
  fireEvent.keyDown(input, { key: 'ArrowDown' });
  expect(input.getAttribute('aria-activedescendant')).toBe(list[1].id);
  expect(list[1].getAttribute('aria-selected')).toBe('true');
  expect(current(useWorkspace.getState().left).uri).not.toEqual(folder);
  expect(calls.filter(([cmd]) => cmd === 'search_query')).toHaveLength(2);
});

it('keeps slow results visible without navigating after the search box loses focus', async () => {
  let send!: (rows: unknown[]) => void;
  const answer = new Promise((resolve) => {
    send = resolve;
  });
  mockCommands({ search_query: () => answer });
  render(<FindLocation />);
  const input = screen.getByRole('searchbox');
  fireEvent.change(input, { target: { value: 'file.jpg' } });
  fireEvent.keyDown(input, { key: 'Enter' });
  act(() => {
    input.blur();
  });
  await act(async () => {
    send([hit]);
  });
  expect(screen.getByRole('option')).toBeTruthy();
  expect(current(useWorkspace.getState().left).uri).not.toEqual(folder);
});

it('coalesces text-index reads and starts cached filename lookups on the same keystroke', async () => {
  const calls = mockCommands({ search_query: () => [hit] });
  render(<FindLocation />);
  const input = screen.getByRole('searchbox');
  const queries = () =>
    calls
      .filter(([cmd]) => cmd === 'search_query')
      .map(([, args]) => (args as { query: string }).query);
  for (const value of ['content:mo', 'content:mon', 'content:moon'])
    fireEvent.change(input, { target: { value } });
  expect(queries()).toEqual([]);
  await screen.findByText('file.jpg');
  expect(queries()).toEqual(['content:moon']);
  fireEvent.change(input, { target: { value: 'moon.jpg' } });
  expect(queries()).toEqual(['content:moon', 'moon.jpg']);
  await screen.findByText('file.jpg');
});

it('shows metadata and moves a page at a time without opening a result', async () => {
  const rows = Array.from({ length: 14 }, (_, n) => ({
    ...hit,
    name: 'copy ' + n + '.jpg',
    uri: { ...hit.uri, path: 'C:\\Fixture\\copy ' + n + '.jpg' },
  }));
  mockCommands({ search_query: () => rows });
  render(<FindLocation />);
  const input = screen.getByRole('searchbox');
  fireEvent.change(input, { target: { value: 'copy ext:jpg' } });
  const options = await screen.findAllByRole('option');
  expect(options[0].textContent).toContain('C:\\Fixture');
  expect(options[0].textContent).toContain('4 B');
  expect(screen.getByText('14 results')).toBeTruthy();
  fireEvent.keyDown(input, { key: 'PageDown' });
  expect(options[8].getAttribute('aria-selected')).toBe('true');
  fireEvent.keyDown(input, { key: 'PageDown' });
  expect(options[13].getAttribute('aria-selected')).toBe('true');
  fireEvent.keyDown(input, { key: 'PageUp' });
  expect(options[5].getAttribute('aria-selected')).toBe('true');
  expect(useBrowser.getState().reveal).toBe(useBrowser.getInitialState().reveal);
});

it('uses indexes for nested locations immediately and does not misclassify siblings', async () => {
  useIndex.setState({
    scope: { ...folder, path: 'C:\\Fixture\\sub' },
    sources: [
      {
        id: 1,
        generation: 1,
        revision: 1,
        uri: folder,
        label: 'Fixture',
        ignore: [],
        count: 3,
        scanning: false,
        watching: true,
        content: false,
        last_scan: 1,
        error: null,
      },
    ],
  });
  const calls = mockCommands({ search_query: () => [] });
  const first = render(<FindLocation />);
  fireEvent.change(screen.getByRole('searchbox'), { target: { value: 'nested' } });
  expect(calls.filter(([cmd]) => cmd === 'search_query')).toHaveLength(1);
  first.unmount();
  useIndex.setState({ scope: { ...folder, path: 'C:\\Fixture-extra' } });
  const second = render(<FindLocation />);
  fireEvent.change(screen.getByRole('searchbox'), { target: { value: 'sibling' } });
  expect(calls.filter(([cmd]) => cmd === 'search_query')).toHaveLength(1);
  second.unmount();
});

it('shows progress through changes of query, stops the shared walk and ignores a stopped session', async () => {
  useIndex.setState({ scope: folder });
  type Scan = { progress: { onmessage: (n: number) => void } };
  const requests: Array<{
    session: number;
    progress: Scan['progress'];
    finish: (rows: unknown[]) => void;
  }> = [];
  const calls = mockCommands({
    search_query: ({ session, scan }) =>
      new Promise((resolve) => {
        requests.push({
          session: session as number,
          progress: (scan as Scan).progress,
          finish: resolve,
        });
      }),
  });
  render(<FindLocation />);
  const input = screen.getByRole('searchbox') as HTMLInputElement;
  fireEvent.change(input, { target: { value: 'first' } });
  await waitFor(() => expect(requests).toHaveLength(1));
  fireEvent.change(input, { target: { value: 'second' } });
  await waitFor(() => expect(requests).toHaveLength(2));
  act(() => requests[0].progress.onmessage(500));
  expect(screen.getByRole('status').textContent).toContain('500 items checked');
  fireEvent.click(screen.getByRole('button', { name: 'Stop search' }));
  expect(input.value).toBe('second');
  expect(document.activeElement).toBe(input);
  expect(screen.getByText(/Search stopped/)).toBeTruthy();
  expect(calls).toContainEqual(['search_cancel', { session: requests[0].session }]);
  fireEvent.keyDown(input, { key: 'Enter' });
  await waitFor(() => expect(requests).toHaveLength(3));
  expect(requests[2].session).not.toBe(requests[0].session);
  await act(async () => {
    requests[0].progress.onmessage(900);
    requests[0].finish([hit]);
    requests[1].finish([hit]);
  });
  expect(screen.queryByText('file.jpg')).toBeNull();
  expect(screen.queryByText(/items checked/)).toBeNull();
  await act(async () => requests[2].finish([hit]));
  await screen.findByText('file.jpg');
});

const initialSource: Source = {
  id: 7,
  generation: 1,
  revision: 1,
  label: 'Project files',
  uri: folder,
  count: 31,
  ignore: ['*.bak'],
  content: true,
  last_scan: 1,
  scanning: true,
  watching: false,
  error: null,
};
it('preserves newer scans and removals against a late snapshot and repeated progress', async () => {
  let finish!: (sources: Source[]) => void;
  const first = new Promise<Source[]>((resolve) => {
    finish = resolve;
  });
  const calls = mockCommands({ index_status: () => first });
  function Events() {
    useIndexEvents();
    return null;
  }
  render(<Events />);
  await waitFor(() => expect(calls.some(([command]) => command === 'index_status')).toBe(true));
  const latest = { ...initialSource, revision: 3, count: 100, scanning: false };
  await act(async () => {
    await emit('index:status', latest);
    await emit('index:status', { ...initialSource, revision: 2 });
    await emit('index:removed', { id: 8, generation: 2 });
    finish([initialSource, { ...initialSource, id: 8, generation: 2 }]);
  });
  await waitFor(() => expect(useIndex.getState().ready).toBe(true));
  expect(useIndex.getState().sources).toEqual([latest]);
  const before = useIndex.getState().sources;
  await act(async () => emit('index:status', latest));
  expect(useIndex.getState().sources).toBe(before);
  const newFolder = { ...initialSource, generation: 4, label: 'New folder' };
  await act(async () => {
    await emit('index:removed', { id: 7, generation: 1 });
    await emit('index:status', { ...latest, revision: 4 });
  });
  expect(useIndex.getState().sources).toEqual([]);
  await act(async () => {
    await emit('index:status', newFolder);
    await emit('index:removed', { id: 7, generation: 1 });
    await emit('index:status', { ...latest, revision: 99 });
  });
  expect(useIndex.getState().sources).toEqual([newFolder]);
});

it('keeps a text indexing choice attached to its folder and guards pause and rescan actions', async () => {
  useIndex.setState({ sources: [initialSource] });
  const calls = mockCommands({
    index_cancel: () => null,
    index_trigger: () => 7,
    select_path: () => ({ scheme: 'local', path: 'C:\\second' }),
  });
  render(<IndexPanel />);
  fireEvent.click(screen.getByRole('button', { name: 'Stop indexing Project files' }));
  await waitFor(() => expect(calls).toContainEqual(['index_cancel', { id: 7, generation: 1 }]));
  fireEvent.click(screen.getByTitle('Change indexing options'));
  expect((screen.getByLabelText(/Include text/) as HTMLInputElement).checked).toBe(true);
  expect(screen.queryByText('Choose another folder')).toBeNull();
  fireEvent.click(screen.getByText('Save and rescan'));
  await waitFor(() =>
    expect(calls).toContainEqual([
      'index_trigger',
      expect.objectContaining({
        options: {
          uri: folder,
          content: true,
          ignore: ['*.bak'],
          previous: { id: 7, generation: 1 },
        },
      }),
    ]),
  );
  fireEvent.click(await screen.findByText('Choose another folder'));
  const checkbox = await screen.findByLabelText(/Include text/);
  expect((checkbox as HTMLInputElement).checked).toBe(false);
  expect((screen.getByRole('textbox') as HTMLTextAreaElement).value).toBe('');
});
