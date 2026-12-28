import type { FileEntry } from './files';

// A listing is immutable. Remember only recently visited positions, including
// keyboard range anchors. A new order, filter or directory gets its own hints.
// Building a 100,000-name Map on the first click would stall the pane.
const recent = new WeakMap<FileEntry[], Map<string, number>>();
const MAX_HINTS = 512;

export function nameAt(items: FileEntry[], index: number) {
  const name = items[index]?.name;
  if (name === undefined) return undefined;
  let positions = recent.get(items);
  if (!positions) {
    positions = new Map();
    recent.set(items, positions);
  }
  if (positions.size === MAX_HINTS && !positions.has(name)) {
    const oldest = positions.keys().next().value;
    if (oldest !== undefined) positions.delete(oldest);
  }
  positions.set(name, index);
  return name;
}

export function entryIndex(items: FileEntry[], name: string | null) {
  if (name === null) return -1;
  const hit = recent.get(items)?.get(name);
  if (hit !== undefined && items[hit]?.name === name) return hit;
  const index = items.findIndex((item) => item.name === name);
  if (index >= 0) nameAt(items, index);
  return index;
}

// A sparse selection may have been made in any order. Keep the displayed
// order for drag, copy, numbered rename and combined PDF output. If any
// position is unknown, recover all missing entries in one pass.
function sparsePositions(items: FileEntry[], names: Set<string>) {
  if (!names.size) return [];
  const positions = recent.get(items);
  const indices: number[] = [];
  for (const name of names) {
    const index = positions?.get(name);
    if (index === undefined || items[index]?.name !== name) {
      indices.length = 0;
      for (let i = 0; i < items.length; i++) {
        if (!names.has(items[i].name)) continue;
        nameAt(items, i);
        indices.push(i);
        if (indices.length === names.size) break;
      }
      return indices;
    }
    indices.push(index);
  }
  return indices.sort((a, b) => a - b);
}

export function pickedItems(items: FileEntry[], names: Set<string>) {
  if (names.size <= MAX_HINTS) return sparsePositions(items, names).map((i) => items[i]);
  return items.filter((f) => names.has(f.name));
}

export function pickedBytes(items: FileEntry[], names: Set<string>) {
  if (!names.size) return null;
  let bytes = 0;
  if (names.size <= MAX_HINTS) {
    const indices = sparsePositions(items, names);
    if (indices.length !== names.size) return null;
    for (const i of indices) {
      const f = items[i];
      if (f.is_dir || f.size === null) return null;
      bytes += f.size;
    }
    return bytes;
  }
  let found = 0;
  for (const f of items) {
    if (!names.has(f.name)) continue;
    if (f.is_dir || f.size === null) return null;
    bytes += f.size;
    if (++found === names.size) return bytes;
  }
  return null;
}
