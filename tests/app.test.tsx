import { installAppShell } from '../src/lib/appShell';
import { afterEach, beforeEach, expect, it } from 'vitest';
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { App } from '../src/App';
import { useWorkspace, current, persistLayout } from '../src/store/panesStore';
import { useBrowser } from '../src/store/browser';
import { useUI } from '../src/store/uiStore';
import { mockCommands, resetTauriMock } from './tauriMock';

afterEach(async () => {
  await act(async () => {});
  await resetTauriMock();
});
beforeEach(() => {
  useWorkspace.setState(useWorkspace.getInitialState(), true);
  useUI.setState(useUI.getInitialState(), true);
});

function mount() {
  const calls = mockCommands({
    vfs_stat: ({ uri }) => ({ uri, is_dir: true }),
    new_window: () => null,
    save_workspace: () => null,
    'plugin:window|set_title': () => null,
  });
  installAppShell({ appName: 'TruongFiles', workspace: true });
  render(<App />);
  return calls;
}

const key = (key: string, opts: KeyboardEventInit = {}) =>
  fireEvent.keyDown(document, { key, ...opts });
const ctrl = (k: string) => key(k, { ctrlKey: true });

it('opens tabs, closes only the active tab, then reopens it', () => {
  const calls = mount();
  ctrl('t');
  expect(screen.getAllByRole('tab')).toHaveLength(2);
  ctrl('w');
  expect(screen.getAllByRole('tab')).toHaveLength(1);
  expect(calls.some(([cmd]) => cmd === 'plugin:window|close')).toBe(false);
  key('t', { ctrlKey: true, shiftKey: true });
  expect(screen.getAllByRole('tab')).toHaveLength(2);
  ctrl('n');
  expect(calls.some(([cmd]) => cmd === 'new_window')).toBe(true);
});

it('edits only the active pane and supports cancel, history and breadcrumbs', async () => {
  mount();
  fireEvent.click(screen.getByRole('button', { name: 'Split view' }));
  key('F6');
  const right = within(screen.getByRole('region', { name: 'Right pane' }));
  ctrl('l');
  const input = right.getByRole('combobox', { name: 'Address' });
  expect(document.activeElement).toBe(input);
  fireEvent.change(input, { target: { value: 'invalid' } });
  fireEvent.submit(input.closest('form')!);
  expect(right.getByRole('alert')).toBeTruthy();
  fireEvent.keyDown(input, { key: 'Escape' });
  expect(screen.queryByRole('combobox', { name: 'Address' })).toBeNull();
  ctrl('l');
  const edit = right.getByRole('combobox', { name: 'Address' });
  fireEvent.change(edit, { target: { value: 'D:/Media/Raw' } });
  await act(async () => {
    fireEvent.submit(edit.closest('form')!);
  });
  expect(right.getByRole('tab', { name: 'Raw' })).toBeTruthy();
  expect(current(useWorkspace.getState().left).uri).toEqual({ scheme: 'place', id: 'home' });
  fireEvent.click(right.getByRole('button', { name: 'Media' }));
  expect(right.getByRole('tab', { name: 'Media' })).toBeTruthy();
  key('ArrowLeft', { altKey: true });
  expect(right.getByRole('tab', { name: 'Raw' })).toBeTruthy();
  key('ArrowRight', { altKey: true });
  expect(right.getByRole('tab', { name: 'Media' })).toBeTruthy();
});

it('switches locations by keyboard and scopes Escape to the frontmost layer', () => {
  mount();
  ctrl('j');
  ctrl('k');
  const input = screen.getByRole('searchbox');
  fireEvent.change(input, { target: { value: 'pict' } });
  fireEvent.keyDown(input, { key: 'Enter' });
  expect(screen.getByRole('tab', { name: 'Pictures' })).toBeTruthy();
  ctrl('k');
  fireEvent.keyDown(screen.getByRole('searchbox'), { key: 'Escape' });
  expect(screen.queryByRole('dialog')).toBeNull();
  expect(screen.getByRole('region', { name: 'Transfer queue' })).toBeTruthy();
  key('Escape');
  expect(screen.queryByRole('region', { name: 'Transfer queue' })).toBeNull();
});

it('adjusts split ratio and sidebar size by keyboard and toggles the sidebar', () => {
  mount();
  key('e', { ctrlKey: true, shiftKey: true });
  fireEvent.keyDown(screen.getByRole('separator', { name: 'Pane divider' }), { key: 'ArrowRight' });
  expect(useWorkspace.getState().ratio).toBe(52);
  fireEvent.keyDown(screen.getByRole('separator', { name: 'Sidebar width' }), { key: 'Home' });
  expect(useWorkspace.getState().width).toBe(168);
  ctrl('b');
  expect(screen.queryByRole('navigation')).toBeNull();
  fireEvent.click(screen.getByLabelText('Show sidebar'));
  expect(screen.getByRole('navigation')).toBeTruthy();
});

it('lets the user change theme and close behavior and return without losing tabs', () => {
  const calls = mount();
  ctrl('t');
  ctrl(',');
  expect(screen.getAllByRole('radio')).toHaveLength(10);
  fireEvent.click(screen.getByRole('radio', { name: 'Nord' }));
  expect(document.documentElement.dataset.theme).toBe('nord');
  fireEvent.click(screen.getByText('Automatic'));
  fireEvent.click(screen.getByText('Stay in tray'));
  expect(calls).toContainEqual(['settings_set', { key: 'closeBehavior', value: 'tray' }]);
  key('Escape');
  expect(screen.getAllByRole('tab')).toHaveLength(2);
});

it('opens Settings from the sidebar', () => {
  mockCommands({ check_update_feed: () => ({ available: false, version: null, notes: null }) });
  render(<App />);
  fireEvent.click(screen.getByRole('button', { name: 'Settings' }));
  expect(useWorkspace.getState().settings).toBe(true);
  expect(screen.getByText('Theme')).toBeTruthy();
});

it('offers cached address completions and commits them only on request', async () => {
  const movies = { scheme: 'local', path: 'D:\\Movies' } as const;
  const music = { scheme: 'local', path: 'D:\\Music' } as const;
  useWorkspace.setState({ recent: [movies, music] });
  const calls = mount();
  ctrl('l');
  const input = screen.getByRole('combobox', { name: 'Address' }) as HTMLInputElement;
  fireEvent.change(input, { target: { value: 'D:\\M' } });
  expect(screen.getAllByRole('option')).toHaveLength(2);
  expect(calls.some(([cmd]) => cmd === 'vfs_stat' || cmd === 'vfs_list_dir')).toBe(false);
  fireEvent.keyDown(input, { key: 'ArrowDown' });
  expect(
    document.getElementById(input.getAttribute('aria-activedescendant')!)?.textContent,
  ).toContain('Movies');
  fireEvent.keyDown(input, { key: 'Tab' });
  expect(input.value).toBe('D:\\Movies\\');
  expect(current(useWorkspace.getState().left).uri).toEqual({ scheme: 'place', id: 'home' });
  fireEvent.change(input, { target: { value: 'D:\\Mu' } });
  fireEvent.keyDown(input, { key: 'ArrowUp' });
  fireEvent.keyDown(input, { key: 'Enter' });
  expect(current(useWorkspace.getState().left).uri).toEqual(music);
  await act(async () => {});
  expect(calls.some(([cmd]) => cmd === 'vfs_list_dir')).toBe(true);
});

it('selects a pasted file in another folder without launching it or adding a false history entry', async () => {
  const uri = { scheme: 'local', path: 'D:\\My Files\\Example.exe' };
  const file = {
    name: 'Example.exe',
    uri,
    is_dir: false,
    is_archive: false,
    is_symlink: false,
    size: 5,
    modified_ms: null,
    hidden: false,
    readonly: false,
    online_only: false,
    mime_hint: null,
  };
  const calls = mockCommands({
    vfs_stat: () => ({ ...file, name: 'example.exe' }),
    vfs_list_dir: ({ onBatch }) => {
      (onBatch as { onmessage: (entries: unknown[]) => void }).onmessage([file]);
      return { count: 1, skipped: 0, watching: false };
    },
  });
  render(<App />);
  ctrl('l');
  const input = screen.getByRole('combobox', { name: 'Address' });
  fireEvent.change(input, { target: { value: 'file:///D:/My%20Files/example.exe' } });
  expect(calls.some(([cmd]) => cmd === 'vfs_stat')).toBe(false);
  fireEvent.submit(input.closest('form')!);
  await waitFor(() => expect(useBrowser.getState().left?.selection.active).toBe('Example.exe'));
  const active = current(useWorkspace.getState().left);
  expect(active.uri).toEqual({ scheme: 'local', path: 'D:\\My Files' });
  expect(active.past).toEqual([{ scheme: 'place', id: 'home' }]);
  expect(calls.some(([cmd]) => cmd === 'system_open')).toBe(false);
});

it('ignores late path checks after edits and Escape, and opens an archive only after submission', async () => {
  const replies: ((value: unknown) => void)[] = [];
  const calls = mockCommands({
    vfs_stat: () => new Promise((resolve) => replies.push(resolve)),
  });
  render(<App />);
  ctrl('l');
  const input = screen.getByRole('combobox', { name: 'Address' });
  const submit = () => fireEvent.submit(input.closest('form')!);
  fireEvent.change(input, { target: { value: 'D:\\Old' } });
  submit();
  expect(screen.getByRole('status', { name: 'Checking path' })).toBeTruthy();
  fireEvent.change(input, { target: { value: 'D:\\Other' } });
  await act(async () => {
    replies[0]({ is_dir: true });
  });
  expect(current(useWorkspace.getState().left).uri.scheme).toBe('place');
  submit();
  fireEvent.keyDown(input, { key: 'Escape' });
  await act(async () => {
    replies[1]({ is_dir: true });
  });
  expect(screen.queryByRole('combobox', { name: 'Address' })).toBeNull();
  expect(calls.some(([cmd]) => cmd === 'vfs_list_dir')).toBe(false);
  ctrl('l');
  const next = screen.getByRole('combobox', { name: 'Address' });
  const uri = { scheme: 'local', path: 'D:\\Pictures.zip' };
  fireEvent.change(next, { target: { value: uri.path } });
  fireEvent.submit(next.closest('form')!);
  await act(async () => {
    replies[2]({ is_dir: false, is_archive: true, uri, name: 'Pictures.zip' });
  });
  expect(current(useWorkspace.getState().left).uri).toEqual({
    scheme: 'archive',
    outer: uri,
    inner_path: '',
  });
});

it('handles folder refresh and search before the WebView shortcuts are suppressed', async () => {
  const calls = mount();
  act(() => useWorkspace.getState().navigate('left', { scheme: 'local', path: 'C:\\Example' }));
  const listings = () => calls.filter(([cmd]) => cmd === 'vfs_list_dir').length;
  await waitFor(() => expect(listings()).toBeGreaterThan(0));
  const initial = listings();
  expect(key('F5')).toBe(false);
  await waitFor(() => expect(listings()).toBe(initial + 1));
  expect(ctrl('r')).toBe(false);
  await waitFor(() => expect(listings()).toBe(initial + 2));
  expect(ctrl('f')).toBe(false);
  const search = await screen.findByPlaceholderText('Search in this folder and subfolders');
  expect(document.activeElement).toBe(search);
  expect(fireEvent.keyDown(search, { key: 'r', ctrlKey: true })).toBe(false);
  expect(listings()).toBe(initial + 2);
  fireEvent.keyDown(search, { key: 'Escape' });
});

it('selects tabs by number and moves the selected tab without losing it', async () => {
  mount();
  const s = useWorkspace.getState();
  act(() => {
    s.open('left', { scheme: 'local', path: 'C:\\one' });
    s.open('left', { scheme: 'local', path: 'C:\\two' });
  });
  const [a, b, c] = useWorkspace.getState().left.tabs.map((t) => t.id);
  ctrl('2');
  expect(useWorkspace.getState().left.selected).toBe(b);
  const list = await waitFor(() => {
    const scroller = document.querySelector('.file-scroll');
    expect(scroller).toBeTruthy();
    return scroller!;
  });
  fireEvent.keyDown(list, { key: 'PageDown', ctrlKey: true, shiftKey: true });
  expect(useWorkspace.getState().left.tabs.map((t) => t.id)).toEqual([a, c, b]);
  ctrl('1');
  expect(useWorkspace.getState().left.selected).toBe(a);
  ctrl('9');
  expect(useWorkspace.getState().left.selected).toBe(b);
  key('PageUp', { ctrlKey: true, shiftKey: true });
  expect(useWorkspace.getState().left.tabs.map((t) => t.id)).toEqual([a, b, c]);
});

it('allows dragging a folder tab between panes, including cancellation with Escape', async () => {
  mount();
  const s = useWorkspace.getState();
  act(() => {
    s.open('left', { scheme: 'local', path: 'C:\\one' });
    s.toggleSplit();
  });
  await act(async () => {});
  const id = useWorkspace.getState().left.selected;
  const from = document.getElementById('tab-' + id)!;
  const target = document.querySelector('[data-pane="right"] [data-tab]')!;
  const original = document.elementFromPoint;
  document.elementFromPoint = () => target;
  // jsdom does not expose PointerEvent. Preserve coordinates, buttons and pointer identity.
  function pointer(type: string, clientX: number) {
    return Object.assign(
      new MouseEvent(type, {
        bubbles: true,
        cancelable: true,
        button: 0,
        buttons: type === 'pointerup' ? 0 : 1,
        clientX,
        clientY: 12,
      }),
      { pointerId: 3, isPrimary: true },
    );
  }
  const drag = () => {
    fireEvent(from, pointer('pointerdown', 50));
    fireEvent(window, pointer('pointermove', 400));
  };
  const finish = () => fireEvent(window, pointer('pointerup', 400));
  try {
    drag();
    expect(target.getAttribute('data-insert')).toBe('after');
    key('Escape');
    finish();
    expect(target.hasAttribute('data-insert')).toBe(false);
    expect(useWorkspace.getState().left.selected).toBe(id);
    drag();
    finish();
    expect(useWorkspace.getState().right?.selected).toBe(id);
    expect(useWorkspace.getState().left.tabs).toHaveLength(1);
  } finally {
    document.elementFromPoint = original;
    fireEvent.blur(window);
  }
});

it('keeps a missing or denied address editable without replacing the active folder or history', async () => {
  let reply = 0;
  const calls = mockCommands({
    vfs_stat: ({ uri }) => {
      if (++reply === 1) throw { code: 'not_found', message: 'missing' };
      if (reply === 2) throw { code: 'permission_denied', message: 'denied' };
      return { uri, is_dir: true };
    },
  });
  render(<App />);
  ctrl('l');
  const input = screen.getByRole('combobox', { name: 'Address' }) as HTMLInputElement;
  const submit = () => fireEvent.submit(input.closest('form')!);
  fireEvent.change(input, { target: { value: 'C:\\Work\\draft' } });
  submit();
  await screen.findByText(/Path not found/);
  expect(input.value).toBe('C:\\Work\\draft');
  expect(document.activeElement).toBe(input);
  expect(useWorkspace.getState().recent).toHaveLength(0);
  expect(calls.some(([cmd]) => cmd === 'vfs_list_dir')).toBe(false);
  fireEvent.change(input, { target: { value: 'C:\\Work\\drafts' } });
  expect(screen.queryByText(/Path not found/)).toBeNull();
  submit();
  await screen.findByText(/Access denied/);
  expect(current(useWorkspace.getState().left).uri.scheme).toBe('place');
  submit();
  await waitFor(() =>
    expect(current(useWorkspace.getState().left).uri).toEqual({
      scheme: 'local',
      path: 'C:\\Work\\drafts',
    }),
  );
  expect(useWorkspace.getState().recent).toHaveLength(1);
});

it('previews a divider locally, saves once on release and abandons interrupted drags', async () => {
  const calls = mount();
  const stop = persistLayout();
  const saves = () => calls.filter(([cmd]) => cmd === 'save_workspace');
  const grip = screen.getByRole('separator', { name: 'Sidebar width' });
  const frame = grip.parentElement!;
  grip.getBoundingClientRect = () => ({ left: 208, width: 8 }) as DOMRect;
  function pointer(type: string, clientX: number, pointerId = 1) {
    fireEvent(
      grip,
      Object.assign(
        new MouseEvent(type, {
          bubbles: true,
          cancelable: true,
          button: 0,
          clientX,
        }),
        { pointerId, isPrimary: true },
      ),
    );
  }
  try {
    pointer('pointerdown', 212);
    for (let x = 213; x <= 291; x++) pointer('pointermove', x);
    pointer('pointerup', 340, 2);
    await waitFor(() => expect(frame.style.getPropertyValue('--moving-nav')).toBe('291px'));
    expect(saves()).toHaveLength(0);
    expect(useWorkspace.getState().width).toBe(212);
    pointer('pointerup', 298);
    expect(saves()).toHaveLength(1);
    expect(useWorkspace.getState().width).toBe(298);
    expect(frame.style.getPropertyValue('--moving-nav')).toBe('');
    grip.getBoundingClientRect = () => ({ left: 294, width: 8 }) as DOMRect;
    for (const mode of ['Escape', 'blur', 'pointercancel', 'lostpointercapture']) {
      pointer('pointerdown', 298);
      pointer('pointermove', 320);
      if (mode === 'Escape') key(mode);
      else if (mode === 'blur') fireEvent.blur(window);
      else pointer(mode, 320);
      pointer('pointerup', 320);
      expect(saves()).toHaveLength(1);
      expect(useWorkspace.getState().width).toBe(298);
      expect(frame.style.getPropertyValue('--moving-nav')).toBe('');
    }
    fireEvent.doubleClick(grip);
    expect(useWorkspace.getState().width).toBe(212);
    expect(saves()).toHaveLength(2);
  } finally {
    stop();
  }
});
