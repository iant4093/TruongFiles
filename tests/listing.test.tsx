import { useState } from 'react';
import { Panel } from '../src/components/modals/Panel';
import type { DirectoryPage } from '../src/lib/directoryPage';
import { useFeedback } from '../src/store/feedback';
import { ContextMenuHost } from '../src/components/ContextMenu';
import { workspaceMenu } from '../src/components/browser/workspaceMenu';
import { afterEach, expect, it, vi } from 'vitest';
import { emit } from '@tauri-apps/api/event';
import type { OrderReply, OrderRequest } from '../src/lib/ordering';
import { applyName, startName, useActions } from '../src/store/fileActions';
import { act, render, fireEvent, screen, waitFor } from '@testing-library/react';
import { type Channel } from '@tauri-apps/api/core';
import { FileTable } from '../src/components/browser/FileTable';
import { useBrowser } from '../src/store/browser';
import { mockCommands, resetTauriMock } from './tauriMock';
import { type FileEntry } from '../src/lib/files';

afterEach(async () => {
  await resetTauriMock();
  vi.unstubAllGlobals();
});
const uri = { scheme: 'local', path: 'C:\\Example' } as const;
const file = (name: string): FileEntry => ({
  name,
  uri: { scheme: 'local', path: uri.path + '\\' + name },
  hidden: false,
  readonly: false,
  is_archive: false,
  is_symlink: false,
  is_dir: false,
  online_only: false,
  modified_ms: 100,
  size: 42,
  mime_hint: null,
});

it('waits for the last channel batch, selects in display order and cleans up the directory', async () => {
  let deliver: Channel<FileEntry[]> | undefined;
  const calls = mockCommands({
    vfs_list_dir: ({ onBatch }) => {
      deliver = onBatch as Channel<FileEntry[]>;
      return { count: 3, watching: true, skipped: 0 };
    },
    vfs_unwatch: () => null,
  });
  const view = render(<FileTable uri={uri} side="left" tabId={4} />);
  await act(async () => {
    deliver?.onmessage([file('b'), file('a')]);
  });
  expect(screen.getByRole('listbox').getAttribute('aria-busy')).toBe('true');
  await act(async () => {
    deliver?.onmessage([file('c')]);
  });
  expect(useBrowser.getState().left?.items.map((e) => e.name)).toEqual(['a', 'b', 'c']);
  expect(screen.getByRole('listbox').getAttribute('aria-busy')).toBe('false');
  fireEvent.keyDown(screen.getByRole('listbox'), { key: 'a', ctrlKey: true });
  expect(useBrowser.getState().left?.selection.names.size).toBe(3);
  fireEvent.click(screen.getByRole('button', { name: 'Filter folder' }));
  fireEvent.change(screen.getByRole('searchbox'), { target: { value: 'b' } });
  expect(useBrowser.getState().left?.items).toHaveLength(1);
  view.unmount();
  expect(calls.some(([cmd]) => cmd === 'vfs_unwatch')).toBe(true);
  expect(useBrowser.getState().left).toBeNull();
});

it('reports permission failures instead of declaring a folder empty', async () => {
  mockCommands({
    vfs_list_dir: () => {
      throw { code: 'permission_denied', message: 'Access denied' };
    },
    vfs_unwatch: () => null,
  });
  render(<FileTable uri={uri} side="right" tabId={15} />);
  await waitFor(() => expect(screen.getByRole('alert').textContent).toContain('Access denied'));
  expect(screen.queryByText('This folder is empty')).toBeNull();
});

it('applies select all to the finished listing and cancels the pending choice on Escape', async () => {
  let channel: Channel<FileEntry[]> | undefined;
  mockCommands({
    vfs_list_dir: ({ onBatch }) => {
      channel = onBatch as Channel<FileEntry[]>;
      return { count: 3, watching: false, skipped: 0 };
    },
  });
  const listing = render(<FileTable uri={uri} side="left" tabId={731} />);
  const list = screen.getByRole('listbox');
  await act(async () => {
    channel?.onmessage([file('first')]);
  });
  fireEvent.keyDown(list, { key: 'a', ctrlKey: true });
  expect(useBrowser.getState().left?.selection.names.size).toBe(0);
  expect(screen.getByText('Selecting all…')).toBeTruthy();
  await act(async () => {
    channel?.onmessage([file('two'), file('three')]);
  });
  expect(useBrowser.getState().left?.selection.names.size).toBe(3);
  expect(screen.getByText(/3 selected · 126 B/)).toBeTruthy();
  listing.unmount();
  render(<FileTable uri={uri} side="left" tabId={732} />);
  const next = screen.getByRole('listbox');
  await act(async () => {
    channel?.onmessage([file('first')]);
  });
  fireEvent.keyDown(next, { key: 'a', ctrlKey: true });
  fireEvent.keyDown(next, { key: 'Escape' });
  await act(async () => {
    channel?.onmessage([file('two'), file('three')]);
  });
  expect(useBrowser.getState().left?.selection.names.size).toBe(0);
});

it('restores the same tab and folder position, focus and selection anchor after visiting a child', async () => {
  let channel: Channel<FileEntry[]> | undefined;
  mockCommands({
    vfs_list_dir: ({ onBatch }) => {
      channel = onBatch as Channel<FileEntry[]>;
      return { count: 4, watching: false, skipped: 0 };
    },
  });
  const parent = <FileTable key="parent" uri={uri} side="left" tabId={941} />;
  const view = render(parent);
  const finish = () =>
    act(async () => {
      channel?.onmessage(['a', 'b', 'c', 'd'].map(file));
    });
  await finish();
  const list = screen.getByRole('listbox');
  expect(document.activeElement).toBe(list);
  fireEvent.keyDown(list, { key: 'Home' });
  fireEvent.keyDown(list, { key: 'ArrowDown', ctrlKey: true });
  expect([...useBrowser.getState().left!.selection.names]).toEqual(['a']);
  fireEvent.keyDown(list, { key: ' ', ctrlKey: true });
  fireEvent.keyDown(list, { key: 'ArrowDown', shiftKey: true });
  expect([...useBrowser.getState().left!.selection.names]).toEqual(['b', 'c']);
  list.scrollTop = 51;
  view.rerender(
    <FileTable key="child" uri={{ ...uri, path: uri.path + '\\child' }} side="left" tabId={941} />,
  );
  await finish();
  expect(useBrowser.getState().left!.selection.names.size).toBe(0);
  view.rerender(parent);
  await finish();
  expect(useBrowser.getState().left!.selection).toEqual({
    active: 'c',
    anchor: 'b',
    names: new Set(['b', 'c']),
  });
  expect(screen.getByRole('listbox').scrollTop).toBe(51);
  expect(document.activeElement).toBe(screen.getByRole('listbox'));
});

it('opens a folder context menu by keyboard and restores focus on Escape', async () => {
  mockCommands({});
  render(
    <>
      <FileTable uri={uri} side="left" tabId={713} />
      <ContextMenuHost appItems={workspaceMenu} />
    </>,
  );
  await act(async () => {});
  const list = screen.getByRole('listbox');
  fireEvent.keyDown(list, { key: 'F10', shiftKey: true });
  expect(screen.getByRole('menuitem', { name: 'New folder' })).toBeTruthy();
  const menu = screen.getByRole('menu');
  expect(document.activeElement).toBe(menu);
  fireEvent.keyDown(menu, { key: 'Escape' });
  await waitFor(() => expect(document.activeElement).toBe(list));
});

it('offers every sort key and both directions even when a narrow pane hides columns', async () => {
  mockCommands({});
  render(
    <>
      <FileTable uri={{ ...uri, path: 'C:\\sorted' }} side="left" tabId={714} />
      <ContextMenuHost appItems={workspaceMenu} />
    </>,
  );
  await act(async () => {});
  const choose = (label: string) => {
    fireEvent.contextMenu(screen.getByRole('listbox'));
    fireEvent.click(screen.getByRole('menuitem', { name: 'Sort by' }));
    fireEvent.click(screen.getByRole('menuitem', { name: label }));
  };
  choose('Size');
  choose('Descending');
  expect(useBrowser.getState().left?.display).toMatchObject({ sort: 'size', desc: true });
  choose('Ascending');
  expect(useBrowser.getState().left?.display).toMatchObject({ sort: 'size', desc: false });
});

it('reports ambiguous cloud paths without labeling their folder empty', async () => {
  mockCommands({
    vfs_list_dir: () => ({ count: 0, watching: false, skipped: 3, ambiguous: 2 }),
    vfs_unwatch: () => null,
  });
  render(
    <FileTable
      uri={{ scheme: 'cloud', remote: 'Drive', path: 'Photos' }}
      side="right"
      tabId={442}
    />,
  );
  const notice = await screen.findByRole('button', { name: '2 items hidden · duplicate names' });
  expect(screen.getByText('No visible items')).toBeDefined();
  expect(screen.getByText('1 unreadable')).toBeDefined();
  expect(screen.queryByText('This folder is empty')).toBeNull();
  fireEvent.click(notice);
  expect(useFeedback.getState().toasts.at(-1)?.message).toContain('distinct names');
  useFeedback.getState().clearAll();
});

it('assembles compact pages in the same listing as full, nonuniform entries', async () => {
  let channel: Channel<DirectoryPage> | undefined;
  mockCommands({
    vfs_list_dir: ({ onBatch }) => {
      channel = onBatch as Channel<DirectoryPage>;
      return { count: 3, skipped: 0, watching: true };
    },
  });
  render(<FileTable uri={uri} side="left" tabId={611} />);
  await act(async () => {
    channel?.onmessage({
      base: { scheme: 'local', path: uri.path + '\\' },
      rows: [
        ['b', 0, 1, 100, null],
        ['a', 0, 2, 100, null],
      ],
    });
    channel?.onmessage([file('c')]);
  });
  expect(useBrowser.getState().left?.items.map((e) => e.uri)).toEqual(
    ['a', 'b', 'c'].map((n) => file(n).uri),
  );
  expect(screen.getByRole('listbox').getAttribute('aria-busy')).toBe('false');
});

it('jumps to Vietnamese names from a plain keyboard and preserves their exact path', async () => {
  const entry = file('Ảnh chụp.jpg');
  mockCommands({
    vfs_list_dir: ({ onBatch }) => {
      (onBatch as Channel<FileEntry[]>).onmessage([file('photo.jpg'), entry]);
      return { count: 2, skipped: 0, watching: false };
    },
    vfs_unwatch: () => null,
  });
  render(<FileTable uri={uri} side="right" tabId={778} />);
  const list = screen.getByRole('listbox');
  await waitFor(() => expect(list.getAttribute('aria-busy')).toBe('false'));
  for (const key of ['a', 'n', 'h']) fireEvent.keyDown(list, { key });
  expect(useBrowser.getState().right?.selection.active).toBe(entry.name);
  expect(useBrowser.getState().right?.items.find((e) => e.name === entry.name)?.uri).toEqual(
    entry.uri,
  );
});

it('coalesces folder changes while sorting and keeps the last complete order throughout a refresh', async () => {
  const requests: number[] = [];
  const posted: OrderRequest[] = [];
  let send: (event: { data: OrderReply }) => void;
  vi.stubGlobal(
    'Worker',
    class {
      set onmessage(fn: typeof send) {
        send = fn;
      }
      postMessage(msg: OrderRequest) {
        posted.push(msg);
      }
      terminate() {}
    },
  );
  const left = () => useBrowser.getState().left!;
  mockCommands({
    vfs_list_dir: ({ request, onBatch }) => {
      requests.push(request as number);
      const list = Array.from({ length: 2701 }, (_, i) => file('item' + i));
      list[100] = file('revision-' + requests.length);
      (onBatch as Channel<FileEntry[]>).onmessage(list);
      return { count: list.length, watching: true, skipped: 0 };
    },
  });
  render(<FileTable uri={uri} side="left" tabId={2224} />);
  const reply = () => {
    const serial = posted.at(-1)!.serial;
    act(() => send({ data: { serial, order: Uint32Array.from({ length: 2701 }, (_, i) => i) } }));
  };
  await waitFor(() => expect(posted.length).toBeGreaterThan(0));
  reply();
  await waitFor(() => expect(left().items).toHaveLength(2701));
  const snapshot = left().items;
  const start = posted.length;
  fireEvent.keyDown(screen.getByRole('listbox'), { key: 'End' });
  expect(left().selection.active).toBe('item2700');
  act(() => left().refresh());
  await waitFor(() => expect(posted.length).toBeGreaterThan(start));
  expect(left().items).toBe(snapshot);
  expect(left().items[100].name).toBe('revision-1');
  expect(left().selection.active).toBe('item2700');
  await act(async () => {
    for (let i = 0; i < 5; i++) await emit('vfs:dir_changed', requests[1]);
    await new Promise((resolve) => setTimeout(resolve, 115));
  });
  expect(requests).toHaveLength(2);
  reply();
  expect(left().items[100].name).toBe('revision-2');
  await waitFor(() => expect(requests).toHaveLength(3));
  expect(left().items).toHaveLength(2701);
  expect(left().selection.active).toBe('item2700');
});

it('reveals a rename that left the current filter and ignores extra pages after completion', async () => {
  const start = file('original-project.txt');
  const result = file('travel.txt');
  let current = start;
  let last!: Channel<FileEntry[]>;
  mockCommands({
    vfs_list_dir: ({ onBatch }) => {
      last = onBatch as Channel<FileEntry[]>;
      last.onmessage([file('other.txt'), current]);
      return { count: 2, skipped: 0, watching: true };
    },
    vfs_mutate: () => {
      current = result;
      return result;
    },
  });
  render(<FileTable uri={uri} side="right" tabId={272} />);
  const table = () => useBrowser.getState().right!;
  await waitFor(() => expect(table().items).toHaveLength(2));
  act(() => last.onmessage([file('unrelated')]));
  expect(table().items).toHaveLength(2);
  act(() => table().change({ filter: 'original' }));
  expect(table().items).toHaveLength(1);
  await act(() =>
    applyName(
      { side: 'right', kind: 'rename', table: table(), file: start, initial: start.name },
      result.name,
    ),
  );
  await waitFor(() => expect(table().selection.active).toBe(result.name));
  expect(table().display.filter).toBe('');
  expect(table().items).toHaveLength(2);
  expect(useBrowser.getState().reveal).toBeNull();
});

it('starts a fresh type-ahead sequence after arrow navigation or a mouse selection', async () => {
  mockCommands({
    vfs_list_dir: ({ onBatch }) => {
      (onBatch as Channel<FileEntry[]>).onmessage([
        file('apricot'),
        file('banana'),
        file('cherry'),
      ]);
      return { count: 3, watching: true, skipped: 0 };
    },
  });
  render(<FileTable uri={uri} side="left" tabId={855} />);
  const list = screen.getByRole('listbox');
  await waitFor(() => expect(list.getAttribute('aria-busy')).toBe('false'));
  const active = () => useBrowser.getState().left?.selection.active;
  fireEvent.keyDown(list, { key: 'a' });
  expect(active()).toBe('apricot');
  fireEvent.keyDown(list, { key: 'ArrowDown' });
  expect(active()).toBe('banana');
  fireEvent.keyDown(list, { key: 'c' });
  expect(active()).toBe('cherry');
  fireEvent.mouseDown(list, { button: 0 });
  fireEvent.keyDown(list, { key: 'b' });
  expect(active()).toBe('banana');
});

it('retains a newer name and selection when a slow earlier rename succeeds', async () => {
  let finish!: (item: FileEntry) => void;
  const pending = new Promise<FileEntry>((resolve) => {
    finish = resolve;
  });
  const original = file('original.txt');
  const next = file('second.txt');
  let renamed = original;
  mockCommands({
    vfs_list_dir: ({ onBatch }) => {
      (onBatch as Channel<FileEntry[]>).onmessage([renamed, next]);
      return { count: 2, skipped: 0, watching: true };
    },
    vfs_mutate: () => pending,
  });
  render(<FileTable uri={uri} side="left" tabId={792} />);
  const table = () => useBrowser.getState().left!;
  await waitFor(() => expect(table().items).toHaveLength(2));
  act(() => startName('left', table(), 'rename', original));
  const old = screen.getByLabelText('Rename') as HTMLInputElement;
  fireEvent.change(old, { target: { value: 'moved.txt' } });
  fireEvent.submit(old.form!);
  expect(old.disabled).toBe(true);
  act(() => {
    table().setSelection({ names: new Set([next.name]), anchor: next.name, active: next.name });
    startName('left', table(), 'rename', next);
  });
  const fresh = screen.getByLabelText('Rename') as HTMLInputElement;
  expect(fresh.disabled).toBe(false);
  expect(fresh.value).toBe('second.txt');
  fireEvent.change(fresh, { target: { value: 'still editing.txt' } });
  renamed = file('moved.txt');
  await act(async () => {
    finish(renamed);
    await pending;
  });
  await waitFor(() => expect(table().items.some((item) => item.name === renamed.name)).toBe(true));
  expect(useActions.getState().naming?.file).toBe(next);
  expect(screen.getByLabelText('Rename')).toBe(fresh);
  expect(fresh.value).toBe('still editing.txt');
  expect(table().selection.active).toBe(next.name);
  expect(document.activeElement).toBe(fresh);
});

it('returns keyboard commands to the file pane after cancelling a context-menu review', async () => {
  function Fixture() {
    const [dialog, setDialog] = useState('');
    return (
      <>
        <button className="file-scroll" type="button">
          Sample files
        </button>
        <ContextMenuHost
          appItems={() => [
            { label: 'Unavailable', disabled: true },
            { label: 'Convert', children: [{ label: 'WebP', run: () => setDialog('Convert') }] },
            { label: 'Properties', run: () => setDialog('Properties') },
          ]}
        />
        {dialog === 'Convert' && (
          <Panel title="Convert" close={() => setDialog('')}>
            <button type="button" onClick={() => setDialog('Review')}>
              Review replacements
            </button>
          </Panel>
        )}
        {dialog === 'Review' && (
          <Panel title="Review" close={() => setDialog('')}>
            File details
          </Panel>
        )}
      </>
    );
  }
  render(<Fixture />);
  const list = screen.getByText('Sample files');
  fireEvent.contextMenu(list);
  const menu = screen.getByRole('menu');
  fireEvent.keyDown(menu, { key: 'End' });
  expect(menu.getAttribute('aria-activedescendant')).toBe(
    screen.getByRole('menuitem', { name: 'Properties' }).id,
  );
  fireEvent.keyDown(menu, { key: 'Home' });
  fireEvent.keyDown(menu, { key: 'ArrowRight' });
  fireEvent.click(screen.getByText('WebP'));
  const review = screen.getByText('Review replacements');
  review.focus();
  fireEvent.click(review);
  fireEvent.keyDown(screen.getByRole('dialog', { name: 'Review' }), { key: 'Escape' });
  expect(screen.queryByRole('dialog')).toBeNull();
  expect(document.activeElement).toBe(list);
  fireEvent.contextMenu(list);
  fireEvent.keyDown(screen.getByRole('menu'), { key: 'Tab' });
  await waitFor(() => expect(document.activeElement).toBe(list));
  expect(screen.queryByRole('menu')).toBeNull();
});
