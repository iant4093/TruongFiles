import { addressSuggestions, directoryAddress, resolveAddress } from '../src/lib/address';
import { beforeEach, expect, it } from 'vitest';
import { useWorkspace as store, current, paneAt, snapshot, restore } from '../src/store/panesStore';
import {
  address,
  breadcrumbs,
  defaultPlaces as places,
  HOME,
  parseAddress,
  parentOf,
  place,
  type Location,
} from '../src/lib/vfsUri';

beforeEach(() => store.setState(store.getInitialState(), true));

it.each([
  ['c:', 'C:\\'],
  ['D:/Media/Photos/../New/', 'D:\\Media\\New'],
  ['"C:\\Folder with spaces\\Đẹp"', 'C:\\Folder with spaces\\Đẹp'],
  ['\\\\nas\\pictures\\..\\..\\archive', '\\\\nas\\pictures\\archive'],
  ['\\\\wsl$\\Ubuntu\\home\\joe', '\\\\wsl.localhost\\Ubuntu\\home\\joe'],
  ['/Volumes/Photos/../../..', '/'],
  ['/Users/A\\B', '/Users/A\\B'],
  ['downloads', 'Downloads'],
])('normalizes %s without filesystem access', (text, expected) => {
  const uri = parseAddress(text, places)!;
  expect(address(uri, places)).toBe(expected);
  expect(parseAddress(expected, places)).toEqual(uri);
  expect(breadcrumbs(uri, places).at(-1)?.uri).toEqual(uri);
});

it.each([
  '',
  'x:y',
  'folder',
  'C:\\a\0b',
  '\\\\host',
  'https://example.com',
  '\\\\?\\device',
  'C:\\x*',
])('rejects invalid address %s', (text) => {
  expect(parseAddress(text, places)).toBeNull();
});

it('keeps provider roots intact when moving up', () => {
  const wsl = parseAddress('\\\\wsl.localhost\\Ubuntu\\home', places)!;
  expect(parentOf(wsl, places)).toEqual({ scheme: 'wsl', distro: 'Ubuntu', linux_path: '/' });
  expect(parentOf(parseAddress('\\\\host\\share', places)!, places)).toEqual(place('network'));
  expect(parentOf(parseAddress('C:\\', places)!, places)).toEqual(place('computer'));
  expect(parentOf(HOME, places)).toBeNull();
});

it('preserves independent histories, closes and reopens tabs, and invalidates forward history', () => {
  const s = store.getState();
  const a = place('documents'),
    b = place('pictures');
  s.navigate('left', a);
  s.toggleSplit();
  s.navigate('right', b);
  s.go('right', 'past');
  expect(current(store.getState().left).uri).toEqual(a);
  s.navigate('right', place('music'));
  const right = () => paneAt(store.getState(), 'right');
  expect(current(right()).future).toEqual([]);
  s.open('right');
  expect(right().tabs).toHaveLength(2);
  s.close('right', right().selected);
  expect(current(right()).uri).toEqual(place('music'));
  s.reopen();
  expect(current(right()).uri).toEqual(HOME);
  s.toggleSplit();
  expect(store.getState().left.tabs).toHaveLength(2);
  s.toggleSplit();
  expect(current(right()).uri).toEqual(a);
});

it('round-trips the window layout without persisting undo, search or tab histories', () => {
  const s = store.getState();
  s.navigate('left', place('downloads'));
  s.openBeside('left', { scheme: 'local', path: 'C:\\Photos' });
  s.open('right');
  s.patch({ width: 260, ratio: 33, drawer: 'terminal', settings: true });
  const saved = snapshot(store.getState());
  const loaded = restore(saved, places);
  expect(snapshot(loaded)).toEqual(saved);
  expect(loaded.focused).toBe('right');
  expect(loaded.right?.tabs).toHaveLength(2);
  expect(current(loaded.left).past).toHaveLength(0);
  expect(saved).not.toMatch(/drawer"|terminal|settings|closed/);
  s.close('left', s.left.selected);
  expect(store.getState().split).toBe(false);
  expect(store.getState().left.tabs).toHaveLength(2);
});

it('recovers safely from malformed snapshots, out of range sizes and unknown locations', () => {
  for (const value of ['', 'null', '{}', '{"version":3}', 'broken']) {
    expect(current(restore(value, places).left).uri).toEqual(HOME);
  }
  const data = restore(
    JSON.stringify({
      version: 1,
      left: { uris: [null, 42, { scheme: 'place', id: '__proto__' }] },
      width: -1,
      ratio: 800,
      focused: 'right',
      split: true,
    }),
    places,
  );
  expect(data.width).toBe(168);
  expect(data.ratio).toBe(75);
  expect(data.split).toBe(false);
  expect(data.focused).toBe('left');
  expect(current(data.left).uri).toEqual(HOME);
});

it('caps recent locations and removes duplicate visits', () => {
  const path = (i: number): Location => ({ scheme: 'local', path: '/test/' + i });
  for (let i = 0; i < 24; i++) store.getState().navigate('left', path(i));
  store.getState().navigate('left', path(17));
  const { recent } = store.getState();
  expect(recent).toHaveLength(12);
  expect(recent[0]).toEqual(path(17));
  expect(recent.filter((item) => address(item, places) === '/test/17')).toHaveLength(1);
});

it('round-trips preview pane and split choices with old layouts defaulting to automatic', () => {
  store.getState().toggleSplit();
  store.setState({ previewDock: { left: true, right: false }, ratio: 66, focused: 'right' });
  const encoded = snapshot(store.getState());
  const loaded = restore(encoded, places);
  expect(loaded.previewDock).toEqual({ left: true, right: false });
  expect([loaded.ratio, loaded.focused, loaded.split]).toEqual([66, 'right', true]);
  const old = JSON.parse(encoded);
  delete old.previewDock;
  expect(restore(JSON.stringify(old), places).previewDock).toEqual({ left: null, right: null });
});

it.each([
  ['C:\\Users\\Ian', '..\\Other', 'C:\\Users\\Other'],
  ['C:\\', 'file:///D:/Family%20Photos/2025', 'D:\\Family Photos\\2025'],
  ['C:\\', 'file://server/share/Family%20Photos', '\\\\server\\share\\Family Photos'],
  ['/Users/ian', 'file:///Users/ian/f%C3%AAtes', '/Users/ian/fêtes'],
  ['\\\\wsl.localhost\\Ubuntu\\home\\ian', '/etc', '\\\\wsl.localhost\\Ubuntu\\etc'],
  ['\\\\wsl.localhost\\Ubuntu\\home\\ian', '../other', '\\\\wsl.localhost\\Ubuntu\\home\\other'],
  ['cloud://My Drive/Team', '../../Photos', 'cloud://My Drive/Photos'],
  ['D:\\folder.zip!/family/sub', '..', 'D:\\folder.zip!/family'],
  ['cloud://Drive/Album!/Party', './A', 'cloud://Drive/Album!/Party/A'],
  ['/Root/Party!/photos', '../clips', '/Root/Party!/clips'],
])('resolves %s plus %s without visiting the filesystem', (base, fragment, expected) => {
  const current = parseAddress(base, places)!;
  const result = resolveAddress(fragment, current, places);
  expect(result).not.toBeNull();
  expect(address(result!, places)).toBe(expected);
});
it('suggests only known paths and ignores unrelated URL schemes and incomplete escapes', () => {
  const current = parseAddress('D:\\Media', places)!;
  const uri = { scheme: 'local', path: 'D:\\Media\\New' } as const;
  expect(directoryAddress(current, places)).toBe('D:\\Media\\');
  for (const value of [
    'https://example.com',
    'file:///C:/bad%',
    'd:relative',
    'file://example/share#bad',
  ]) {
    expect(resolveAddress(value, current, places)).toBeNull();
  }
  const options = {
    current,
    places,
    volumes: [],
    recent: [uri],
    favorites: [{ id: 1, uri, label: 'New media' }],
    visible: ['New', 'Newer', 'New file'].map((name) => ({
      name,
      is_dir: name !== 'New file',
      uri: { ...uri, path: 'D:\\Media\\' + name },
      is_archive: false,
      is_symlink: false,
      hidden: false,
      online_only: false,
      size: null,
      modified_ms: null,
      readonly: false,
      mime_hint: null,
    })),
  };
  expect(addressSuggestions('NE', options).map((x) => x.label)).toEqual([
    'New',
    'Newer',
    'Network',
  ]);
  for (const query of ['D:\\Media\\ne', './Ne', 'd:/Media/NE'])
    expect(addressSuggestions(query, options).map((x) => x.label)).toEqual(['New', 'Newer']);
  expect(addressSuggestions('XYZ', options)).toEqual([]);
});

it('moves tabs with both histories and gives the emptied pane a Home tab', () => {
  const s = store.getState();
  s.navigate('left', { scheme: 'local', path: 'C:\\one' });
  s.navigate('left', { scheme: 'local', path: 'C:\\two' });
  s.go('left', 'past');
  const item = current(store.getState().left);
  s.moveTab('left', item.id, 'right');
  let live = store.getState();
  expect(live.split).toBe(true);
  expect(live.focused).toBe('right');
  expect(current(live.left).uri).toEqual(HOME);
  expect(current(live.right!)).toEqual(item);
  live.go('right', 'future');
  live.duplicate('right', item.id);
  live = store.getState();
  const duplicate = current(live.right!);
  expect(duplicate.id).not.toBe(item.id);
  expect(duplicate.past).toEqual(live.right!.tabs[0].past);
  live.go('right', 'past');
  expect(current(store.getState().right!).uri).toEqual(item.uri);
  expect(store.getState().right!.tabs[0].uri).toEqual({ scheme: 'local', path: 'C:\\two' });
  live.moveTab('right', duplicate.id, 'right', item.id);
  expect(store.getState().right!.tabs.map((t) => t.id)).toEqual([duplicate.id, item.id]);
  live.closeOthers('right', duplicate.id);
  expect(store.getState().right!.tabs.map((t) => t.id)).toEqual([duplicate.id]);
  live.reopen();
  expect(current(store.getState().right!).id).toBe(item.id);
});

it('follows the surviving pane with its preview preference, including after a swap', () => {
  const s = store.getState();
  s.toggleSplit();
  store.setState({ previewDock: { left: false, right: true }, focused: 'right' });
  s.toggleSplit();
  expect(store.getState().previewDock).toEqual({ left: true, right: false });
  s.toggleSplit();
  s.close('left', current(store.getState().left).id);
  expect(store.getState().previewDock).toEqual({ left: false, right: null });
});

it('expands known locations without using arbitrary environment values or leaving a relative cloud path', () => {
  const win = {
    ...places,
    profile: { scheme: 'local', path: 'C:\\Profiles\\Test' } as const,
    temporary: { scheme: 'local', path: 'E:\\Scratch' } as const,
  };
  const current = { scheme: 'local', path: 'D:\\Media' } as const;
  for (const [input, path] of [
    ['~', win.profile.path],
    ['~/Pictures', 'C:\\Profiles\\Test\\Pictures'],
    ['%userprofile%\\Videos', 'C:\\Profiles\\Test\\Videos'],
    ['"%Temp%\\Export Files"', 'E:\\Scratch\\Export Files'],
    ['%tmp%', win.temporary.path],
    ['\\Pictures', 'D:\\Pictures'],
    ['//server/share/folder', '\\\\server\\share\\folder'],
    ['%UNKNOWN%\\test', 'D:\\Media\\%UNKNOWN%\\test'],
  ])
    expect(resolveAddress(input, current, win)).toEqual({ scheme: 'local', path });
  expect(
    resolveAddress('~/code', HOME, {
      ...places,
      profile: { scheme: 'local', path: '/Users/Test' },
    }),
  ).toEqual({ scheme: 'local', path: '/Users/Test/code' });
  expect(
    resolveAddress('~/notes', { scheme: 'cloud', remote: 'Drive', path: 'Projects' }, win),
  ).toEqual({ scheme: 'cloud', remote: 'Drive', path: 'Projects/~/notes' });
});
it('offers accent-insensitive folder completions and preserves their spelling and location', () => {
  const current = { scheme: 'local', path: 'C:\\Work' } as const;
  const name = 'Ảnh mới';
  const uri = { ...current, path: current.path + '\\' + name };
  const row = {
    name,
    is_dir: true,
    uri,
    size: null,
    modified_ms: null,
    readonly: false,
    is_archive: false,
    is_symlink: false,
    hidden: false,
    online_only: false,
    mime_hint: null,
  };
  const options = {
    current,
    places,
    volumes: [],
    recent: [],
    favorites: [],
    visible: [{ ...row, name: 'Anh-moi.png', is_dir: false }, row],
  };
  for (const text of ['anh', 'A\u0309nh', 'C:\\Work\\ANH MOI']) {
    expect(addressSuggestions(text, options)).toEqual([{ uri, label: name, path: uri.path }]);
  }
});
