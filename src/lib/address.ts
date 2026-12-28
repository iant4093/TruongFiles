import {
  address,
  HOME,
  locationName,
  parseAddress,
  onMac,
  place,
  same,
  type Location,
  type Places,
} from './vfsUri';
import { nameKey, plainSearch, prefixFolders } from './ordering';
import type { FileEntry, Volume } from './files';
import type { Favorite } from '../store/library';

function separator(uri: Location) {
  return uri.scheme === 'wsl' || (uri.scheme === 'local' && !uri.path.startsWith('/')) ? '\\' : '/';
}

/** Complete paths lexically. Address editing must not probe disks, contact
 * cloud accounts, wake a network share, or start a Linux distribution. */
export function directoryAddress(uri: Location, places: Places): string {
  const path = address(uri, places);
  const sep = separator(uri);
  return uri.scheme === 'place' || path.endsWith(sep) ? path : path + sep;
}
// Expand only known folders, never arbitrary environment strings.
// The path service supplies these names during normal startup.
function expandKnown(text: string, current: Location, places: Places) {
  const local = current.scheme === 'local' || current.scheme === 'place';
  const profile = local && places.profile;
  if (profile && /^~(?:[\\/]|$)/.test(text))
    return directoryAddress(profile, places) + text.slice(1).replace(/^[\\/]/, '');
  const win = current.scheme === 'local' ? !current.path.startsWith('/') : !onMac;
  if (!win) return text;
  if (text.startsWith('//')) return text.replaceAll('/', '\\');
  const match = text.match(/^%(USERPROFILE|TEMP|TMP)%(?:[\\/]|$)/i);
  if (match) {
    const root = match[1].toUpperCase() === 'USERPROFILE' ? places.profile : places.temporary;
    if (root) return directoryAddress(root, places) + text.slice(match[0].length);
  }
  if (current.scheme === 'local' && /^[a-z]:/i.test(current.path) && /^\\(?!\\)/.test(text)) {
    return current.path.slice(0, 2) + text;
  }
  return text;
}

export function resolveAddress(value: string, current: Location, places: Places): Location | null {
  const text = expandKnown(value.trim().replace(/^"([^"]+)"$/, '$1'), current, places);
  if (!text || text.length > 32767) return null;
  if (/^file:\/\//i.test(text)) {
    try {
      const url = new URL(text);
      if (url.username || url.password || url.port || url.search || url.hash) return null;
      let path = decodeURIComponent(url.pathname);
      if (url.hostname) path = '\\\\' + url.hostname + path.replaceAll('/', '\\');
      else if (/^\/[a-z]:\//i.test(path)) path = path.slice(1);
      return parseAddress(path, places);
    } catch {
      return null;
    }
  }
  if (current.scheme === 'wsl' && text.startsWith('/') && !text.startsWith('//')) {
    return parseAddress(
      directoryAddress({ ...current, linux_path: '/' }, places) + text.slice(1),
      places,
    );
  }
  const parsed = parseAddress(text, places);
  if (parsed) return parsed;
  if (
    current.scheme === 'place' ||
    text.startsWith('\\') ||
    text.startsWith('/') ||
    /^[\w+.-]+:/.test(text)
  )
    return null;
  // Relative paths stay in the current provider, even at a share or archive root.
  const relative =
    separator(current) === '/' && current.scheme !== 'local' ? text.replaceAll('\\', '/') : text;
  return parseAddress(directoryAddress(current, places) + relative, places);
}

export type Suggestion = { label: string; uri: Location; path: string };
type Options = {
  current: Location;
  places: Places;
  favorites: Favorite[];
  recent: Location[];
  volumes: Volume[];
  visible: FileEntry[];
};
export function addressSuggestions(value: string, options: Options) {
  const { current, places, favorites, recent, volumes, visible } = options;
  const sep = separator(current);
  const expanded = expandKnown(value.trimStart().replace(/^"/, ''), current, places);
  const plain = plainSearch(expanded);
  const key = (raw: string) => nameKey(sep === '\\' ? raw.replaceAll('/', '\\') : raw, plain);
  const query = key(expanded);
  const list: Suggestion[] = [];
  function add(uri: Location, label = locationName(uri, places), child = false) {
    if (
      (!child &&
        query &&
        !key(label).startsWith(query) &&
        !key(address(uri, places)).startsWith(query)) ||
      list.length >= 8 ||
      same(uri, current) ||
      list.some((x) => same(uri, x.uri))
    )
      return;
    list.push({ label, uri, path: address(uri, places) });
  }
  if (current.scheme !== 'place' && query) {
    const prefix = key(directoryAddress(current, places));
    const fragment =
      key(address(current, places)) === query
        ? ''
        : query.startsWith(prefix)
          ? query.slice(prefix.length)
          : query.replace(/^\.[/\\]/, '');
    if (!fragment.includes(sep)) {
      for (const entry of prefixFolders(visible, fragment, 8)) {
        add(entry.uri, entry.name, true);
        if (list.length === 8) return list;
      }
    }
  }
  for (const item of recent) add(item);
  for (const item of favorites) add(item.uri, item.label);
  for (const item of places.shortcuts) add(item.uri);
  for (const volume of volumes) add(volume.uri, volume.name);
  for (const target of [HOME, place('computer'), place('network'), place('cloud')]) add(target);
  return list;
}
