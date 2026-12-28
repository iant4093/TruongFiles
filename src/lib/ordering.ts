import type { Display, FileEntry } from './files';
export type OrderOptions = Omit<Display, 'view'>;
type Sortable = Pick<FileEntry, 'is_dir' | 'name' | 'size' | 'modified_ms' | 'hidden'>;

// Keep compound extensions intact during F2, compression and extraction.
export function fileStem(name: string) {
  return name.replace(/\.(?:tar\.(?:gz|xz|bz2|zst)|7z\.001|zip\.001|[^.]+)$/i, '') || name;
}
export const extension = (name: string) => {
  const dot = name.lastIndexOf('.');
  return dot > 0 ? name.slice(dot + 1).toLowerCase() : '';
};
function typeLabel(name: string, directory: boolean) {
  if (directory) return 'Folder';
  const ext = extension(name);
  return ext ? ext.toUpperCase() + ' file' : 'File';
}
export const fileType = (item: Pick<Sortable, 'name' | 'is_dir'>) =>
  typeLabel(item.name, item.is_dir);

// For discovery only. An address or operation always keeps its original
// spelling, including the exact normalization returned by the provider.
const extended = /[^ -~]/u;
export const plainSearch = (text: string) => !extended.test(text);
export function nameKey(value: string, plain: boolean) {
  const text = value.toLowerCase();
  if (!extended.test(text)) return text;
  if (!plain) return text.normalize('NFC');
  return text
    .normalize('NFD')
    .replace(/([a-z])\p{M}+/gu, '$1')
    .replaceAll('đ', 'd')
    .normalize('NFC');
}

// Type-ahead runs on the input path. Compare ASCII prefixes in place,
// including without allocating a lowercased copy of each name. Decomposed
// accents require the full spelling because the next mark can change the
// previous character. Retain those keys only while the file row is alive.
const foldedNames = new WeakMap<Pick<Sortable, 'name'>, string>();
const exactNames = new WeakMap<Pick<Sortable, 'name'>, string>();
function starts(row: Pick<Sortable, 'name'>, key: string, plain: boolean) {
  const value = row.name;
  let i = 0;
  for (; i < key.length; i++) {
    if (i === value.length) return false;
    const ch = value.charCodeAt(i);
    const target = key.charCodeAt(i);
    if (ch > 127) break;
    if (target > 127) {
      if (i + 1 === value.length || value.charCodeAt(i + 1) <= 127) return false;
      break;
    }
    if ((ch >= 65 && ch <= 90 ? ch + 32 : ch) !== target) return false;
  }
  if (i === key.length && (i === value.length || value.charCodeAt(i) <= 127)) return true;
  const cache = plain ? foldedNames : exactNames;
  let label = cache.get(row);
  if (label === undefined) {
    label = nameKey(value, plain);
    cache.set(row, label);
  }
  return label.startsWith(key);
}

// The ordering worker provides short normalized prefixes in display order.
// A block can rule out 256 rows at once. Matches are always checked against
// the full name, including typed prefixes longer than the stored portion.
const PREFIX_ROWS = 256;
const PREFIX_LENGTH = 16;
const hints = new WeakMap<Pick<Sortable, 'name'>[], string[]>();
export function attachPrefixes(rows: Pick<Sortable, 'name'>[], blocks: string[]) {
  if (blocks.length === Math.ceil(rows.length / PREFIX_ROWS)) hints.set(rows, blocks);
}

function matchPrefix<T extends Pick<Sortable, 'name'>>(
  rows: T[],
  text: string,
  start: number,
  accept?: (item: T) => boolean,
) {
  const key = text.toLowerCase().normalize('NFC');
  const plain = plainSearch(key);
  const pivot = Math.max(0, Math.min(start, rows.length));
  const blocks = hints.get(rows);
  const token = '\0' + key.slice(0, PREFIX_LENGTH);
  function seek(from: number, limit: number) {
    for (let i = from; i < limit;) {
      const block = Math.floor(i / PREFIX_ROWS);
      const end = Math.min(limit, (block + 1) * PREFIX_ROWS);
      if (blocks && !blocks[block].includes(token)) {
        i = end;
        continue;
      }
      for (; i < end; i++) {
        if (starts(rows[i], key, plain) && (!accept || accept(rows[i]))) return i;
      }
    }
    return -1;
  }
  const next = seek(pivot, rows.length);
  return next < 0 && pivot ? seek(0, pivot) : next;
}

export function prefixIndex(rows: Pick<Sortable, 'name'>[], text: string, start = 0) {
  return matchPrefix(rows, text, start);
}

export function prefixFolders(rows: FileEntry[], text: string, limit: number) {
  const found: FileEntry[] = [];
  if (limit > 0)
    matchPrefix(rows, text, 0, (item) => {
      if (item.is_dir) found.push(item);
      return found.length >= limit;
    });
  return found;
}

const collator = new Intl.Collator(undefined, { numeric: true, sensitivity: 'base' });
const FOLDER = 1;
const HIDDEN = 2;

// postMessage copies every object property synchronously. Send names and transfer
// numeric columns instead, keeping paths and the original entries in the pane.
export function packOrderKeys(entries: Sortable[]) {
  const names: string[] = [];
  const size = new Float64Array(entries.length);
  const modified_ms = new Float64Array(entries.length);
  const flags = new Uint8Array(entries.length);
  for (let i = 0; i < entries.length; i++) {
    const row = entries[i];
    names.push(row.name);
    size[i] = row.size ?? -1;
    modified_ms[i] = row.modified_ms ?? -1;
    flags[i] = (row.is_dir ? FOLDER : 0) | (row.hidden ? HIDDEN : 0);
  }
  return { names, size, modified_ms, flags };
}
type OrderKeys = ReturnType<typeof packOrderKeys>;
export type OrderRequest = { rows?: OrderKeys; display: OrderOptions; serial: number };
export type OrderReply =
  { serial: number; order: Uint32Array } | { serial: number; prefixes: string[] };

// Keep a stable ordering for this listing. Typing or toggling hidden files
// only selects a subset, never re-sorts or detaches the cached buffer.
export class FolderOrder {
  private readonly keys: OrderKeys;
  private sorted?: { display: OrderOptions; indices: Uint32Array };
  private labels?: { plain: boolean; values: string[] };
  private types?: string[];

  constructor(keys: OrderKeys) {
    this.keys = keys;
  }

  *prefixBlocks(order: Uint32Array) {
    for (let start = 0; start < order.length; start += PREFIX_ROWS) {
      const parts: string[] = [];
      const end = Math.min(order.length, start + PREFIX_ROWS);
      for (let at = start; at < end; at++) {
        const name = this.keys.names[order[at]];
        const lower = name.toLowerCase();
        if (!extended.test(lower)) {
          parts.push(lower.slice(0, PREFIX_LENGTH));
          continue;
        }
        const exact = lower.normalize('NFC').slice(0, PREFIX_LENGTH);
        const folded = nameKey(lower, true).slice(0, PREFIX_LENGTH);
        parts.push(exact);
        if (folded !== exact) parts.push(folded);
      }
      yield '\0' + parts.join('\0');
    }
  }

  private indices(display: OrderOptions) {
    const { sort, desc, foldersFirst } = display;
    const last = this.sorted?.display;
    if (
      this.sorted &&
      last?.sort === sort &&
      last.desc === desc &&
      last.foldersFirst === foldersFirst
    )
      return this.sorted.indices;
    const { names, flags } = this.keys;
    const types =
      sort === 'type'
        ? (this.types ??= names.map((name, i) => typeLabel(name, !!(flags[i] & FOLDER))))
        : undefined;
    const numbers = sort === 'size' || sort === 'modified_ms' ? this.keys[sort] : undefined;
    const indices = new Uint32Array(names.length);
    for (let i = 0; i < indices.length; i++) indices[i] = i;
    indices.sort((a, b) => {
      if (foldersFirst) {
        const group = (flags[b] & FOLDER) - (flags[a] & FOLDER);
        if (group) return group;
      }
      const cmp = types
        ? collator.compare(types[a], types[b])
        : numbers
          ? numbers[a] - numbers[b]
          : 0;
      return (cmp || collator.compare(names[a], names[b])) * (desc ? -1 : 1);
    });
    this.sorted = { display, indices };
    return indices;
  }

  order(display: OrderOptions) {
    const indices = this.indices(display);
    const text = display.filter.trim().toLowerCase().normalize('NFC');
    if (display.hidden && !text) return indices.slice();
    const { names, flags } = this.keys;
    const plain = plainSearch(text);
    if (text && this.labels?.plain !== plain) {
      this.labels = { plain, values: names.map((name) => nameKey(name, plain)) };
    }
    const lower = text ? this.labels?.values : undefined;
    const visible = new Uint32Array(indices.length);
    let count = 0;
    for (let i = 0; i < indices.length; i++) {
      const index = indices[i];
      if (!display.hidden && flags[index] & HIDDEN) continue;
      if (lower && !lower[index].includes(text)) continue;
      visible[count++] = index;
    }
    return visible.subarray(0, count);
  }
}

export function orderedItems<T>(entries: T[], order: Uint32Array) {
  const items = new Array<T>(order.length);
  for (let i = 0; i < order.length; i++) items[i] = entries[order[i]];
  return items;
}

export function sortFiles<T extends Sortable>(entries: T[], display: OrderOptions): T[] {
  return orderedItems(entries, new FolderOrder(packOrderKeys(entries)).order(display));
}
