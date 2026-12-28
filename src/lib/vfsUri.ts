// The first four variants mirror Rust's VfsUri. Shell pages never go to a file provider.
export type Local = { scheme: 'local'; path: string };
export type VfsUri =
  | Local
  | { scheme: 'wsl'; distro: string; linux_path: string }
  | { scheme: 'cloud'; remote: string; path: string }
  | { scheme: 'archive'; outer: VfsUri; inner_path: string };

export const folders = {
  desktop: 'Desktop',
  downloads: 'Downloads',
  documents: 'Documents',
  pictures: 'Pictures',
  music: 'Music',
  videos: 'Videos',
} as const;
export type FolderId = keyof typeof folders;
export type PlaceId = 'home' | 'computer' | 'network' | 'cloud' | 'linux' | FolderId;
export type Place = { scheme: 'place'; id: PlaceId };
export type Location = VfsUri | Place;
export type Places = {
  profile?: Local | null;
  temporary?: Local | null;
  computer: string;
  shortcuts: { id: FolderId; uri: Location }[];
};

export const place = (id: PlaceId): Place => ({ scheme: 'place', id });
export const HOME = place('home');
export const onMac = typeof navigator !== 'undefined' && /Mac/.test(navigator.platform);
export const modifier = onMac ? '⌘' : 'Ctrl+';
export const defaultPlaces: Places = {
  computer: onMac ? 'This Mac' : 'This PC',
  shortcuts: (Object.keys(folders) as FolderId[]).map((id) => ({ id, uri: place(id) })),
};

export function placeNames(places: Places): Record<PlaceId, string> {
  return {
    home: 'Home',
    computer: places.computer,
    network: 'Network',
    cloud: 'Cloud',
    linux: 'WSL',
    ...folders,
  };
}

export function address(uri: Location, places: Places): string {
  switch (uri.scheme) {
    case 'place':
      return placeNames(places)[uri.id];
    case 'local':
      return uri.path;
    case 'cloud':
      return 'cloud://' + uri.remote + '/' + uri.path;
    case 'archive':
      return address(uri.outer, places) + '!/' + uri.inner_path;
    case 'wsl':
      return '\\\\wsl.localhost\\' + uri.distro + uri.linux_path.replaceAll('/', '\\');
  }
}

export function same(a: Location, b: Location): boolean {
  if (a.scheme === 'place') return b.scheme === 'place' && a.id === b.id;
  if (a.scheme === 'local') return b.scheme === 'local' && a.path === b.path;
  if (a.scheme === 'cloud')
    return b.scheme === 'cloud' && a.remote === b.remote && a.path === b.path;
  if (a.scheme === 'archive')
    return b.scheme === 'archive' && same(a.outer, b.outer) && a.inner_path === b.inner_path;
  return b.scheme === 'wsl' && a.distro === b.distro && a.linux_path === b.linux_path;
}

function validRoot(part: string) {
  return !!part && !['.', '..'].includes(part) && !/[<>:"|?*\0]/.test(part);
}

function normalize(parts: string[]): string[] {
  const result: string[] = [];
  for (const part of parts) {
    if (part === '..') result.pop();
    else if (part && part !== '.') result.push(part);
  }
  return result;
}

/** Purely lexical. Never resolve a symlink, wake a drive or start a distro. */
export function parseAddress(value: string, places: Places, depth = 0): Location | null {
  const text = value.trim().replace(/^"([^"]+)"$/, '$1');
  if (!text || text.length > 32767 || [...text].some((ch) => ch.charCodeAt(0) < 32)) return null;
  const labels = placeNames(places);
  const alias = (Object.keys(labels) as PlaceId[]).find(
    (id) => labels[id].toLowerCase() === text.toLowerCase(),
  );
  if (alias) return places.shortcuts.find((s) => s.id === alias)?.uri ?? place(alias);
  // A regular folder can end in an exclamation mark. Only a supported
  // archive extension introduces a virtual path.
  let marker = text.lastIndexOf('!/');
  while (
    marker > 0 &&
    !/\.(?:zip|7z|rar|tar(?:\.gz|\.xz|\.zst|\.bz2)?|tgz|tbz2|txz|tzst|7z\.001|zip\.001)$/i.test(
      text.slice(0, marker),
    )
  ) {
    marker = text.lastIndexOf('!/', marker - 1);
  }
  if (marker > 0) {
    if (depth >= 8) return null;
    const outer = parseAddress(text.slice(0, marker), places, depth + 1);
    if (!outer || outer.scheme === 'place') return null;
    return {
      scheme: 'archive',
      outer,
      inner_path: normalize(text.slice(marker + 2).split('/')).join('/'),
    };
  }
  const remote = text.match(/^cloud:\/\/([^/]+)\/?(.*)$/i);
  if (remote && validRoot(remote[1]) && !remote[1].includes('\\'))
    return { scheme: 'cloud', remote: remote[1], path: normalize(remote[2].split('/')).join('/') };
  if (text.startsWith('/'))
    return { scheme: 'local', path: '/' + normalize(text.split('/')).join('/') };
  const win = text.replaceAll('/', '\\');
  if (/^[a-z]:(?:\\|$)/i.test(win)) {
    const parts = normalize(win.slice(2).split('\\'));
    if (!parts.every(validRoot)) return null;
    return { scheme: 'local', path: win[0].toUpperCase() + ':\\' + parts.join('\\') };
  }
  if (win.startsWith('\\\\')) {
    const [host, root, ...rest] = win.slice(2).split('\\');
    if (!validRoot(host) || !validRoot(root)) return null;
    const parts = normalize(rest);
    if (/^wsl(?:\.localhost|\$)$/i.test(host)) {
      return { scheme: 'wsl', distro: root, linux_path: '/' + parts.join('/') };
    }
    if (!parts.every(validRoot)) return null;
    return { scheme: 'local', path: '\\\\' + [host, root, ...parts].join('\\') };
  }
  return null;
}

export function isLocation(value: unknown, places: Places, depth = 0): value is Location {
  if (!value || typeof value !== 'object' || !('scheme' in value)) return false;
  if (value.scheme === 'place')
    return (
      'id' in value && typeof value.id === 'string' && Object.hasOwn(placeNames(places), value.id)
    );
  if (value.scheme === 'cloud')
    return (
      'remote' in value &&
      typeof value.remote === 'string' &&
      validRoot(value.remote) &&
      !/[\\/]/.test(value.remote) &&
      'path' in value &&
      typeof value.path === 'string' &&
      !value.path.includes('\0')
    );
  if (value.scheme === 'archive')
    return (
      depth < 8 &&
      'outer' in value &&
      isLocation(value.outer, places, depth + 1) &&
      value.outer.scheme !== 'place' &&
      'inner_path' in value &&
      typeof value.inner_path === 'string' &&
      !value.inner_path.includes('\0')
    );
  if (value.scheme === 'local') {
    return (
      'path' in value &&
      typeof value.path === 'string' &&
      parseAddress(value.path, places)?.scheme === 'local'
    );
  }
  return (
    value.scheme === 'wsl' &&
    'distro' in value &&
    typeof value.distro === 'string' &&
    validRoot(value.distro) &&
    !/[\\/]/.test(value.distro) &&
    'linux_path' in value &&
    typeof value.linux_path === 'string' &&
    value.linux_path.startsWith('/') &&
    !value.linux_path.includes('\0')
  );
}

export type Crumb = { label: string; uri: Location };

export function breadcrumbs(uri: Location, places: Places): Crumb[] {
  if (uri.scheme === 'place') return [{ label: address(uri, places), uri }];
  const addRoot = (id: PlaceId) => ({ label: placeNames(places)[id], uri: place(id) });
  if (uri.scheme === 'cloud' || uri.scheme === 'archive') {
    const parts = (uri.scheme === 'cloud' ? uri.path : uri.inner_path).split('/').filter(Boolean);
    const result: Crumb[] =
      uri.scheme === 'cloud'
        ? [addRoot('cloud'), { label: uri.remote, uri: { ...uri, path: '' } }]
        : [
            ...breadcrumbs(uri.outer, places).slice(0, -1),
            { label: locationName(uri.outer, places), uri: { ...uri, inner_path: '' } },
          ];
    let path = '';
    for (const label of parts) {
      path = path ? path + '/' + label : label;
      result.push({
        label,
        uri: uri.scheme === 'cloud' ? { ...uri, path } : { ...uri, inner_path: path },
      });
    }
    return result;
  }
  if (uri.scheme === 'wsl') {
    const parts = uri.linux_path.split('/').filter(Boolean);
    const result: Crumb[] = [
      addRoot('linux'),
      { label: uri.distro, uri: { ...uri, linux_path: '/' } },
    ];
    let path = '';
    for (const label of parts) {
      path += '/' + label;
      result.push({ label, uri: { ...uri, linux_path: path } });
    }
    return result;
  }
  const unc = uri.path.startsWith('\\\\');
  const sep = uri.path.startsWith('/') ? '/' : '\\';
  const result: Crumb[] = [addRoot(unc ? 'network' : 'computer')];
  const parts = uri.path.split(sep).filter(Boolean);
  let path = unc
    ? '\\\\' + parts.splice(0, 2).join('\\')
    : sep === '/'
      ? '/'
      : parts.shift() + '\\';
  result.push({ label: path, uri: { scheme: 'local', path } });
  for (const label of parts) {
    path += (path.endsWith(sep) ? '' : sep) + label;
    result.push({ label, uri: { scheme: 'local', path } });
  }
  return result;
}

export function locationName(uri: Location, places: Places): string {
  if (uri.scheme === 'place') return address(uri, places);
  if (uri.scheme === 'cloud') return uri.path.split('/').at(-1) || uri.remote;
  if (uri.scheme === 'archive')
    return uri.inner_path.split('/').at(-1) || locationName(uri.outer, places);
  const shortcut = places.shortcuts.find((s) => same(s.uri, uri));
  if (shortcut) return folders[shortcut.id];
  if (uri.scheme === 'wsl') return uri.linux_path.split('/').filter(Boolean).at(-1) || uri.distro;
  return uri.path.split(uri.path.startsWith('/') ? '/' : '\\').at(-1) || uri.path;
}

export function parentOf(uri: Location, places: Places): Location | null {
  if (uri.scheme === 'place') return uri.id === 'home' ? null : HOME;
  return breadcrumbs(uri, places).at(-2)?.uri ?? HOME;
}
