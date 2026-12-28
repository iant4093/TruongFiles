import { entryIndex, nameAt, pickedBytes, pickedItems } from '../src/lib/selection';
import { expect, it } from 'vitest';
import { sortFiles, defaults, type FileEntry } from '../src/lib/files';
import { cleared, pick } from '../src/store/browser';

const example = (name: string, is_dir = false): FileEntry => ({
  uri: { scheme: 'local', path: '/tmp/' + name },
  name,
  is_dir,
  size: is_dir ? null : name.length,
  modified_ms: null,
  is_archive: false,
  is_symlink: false,
  mime_hint: null,
  hidden: name.startsWith('.'),
  readonly: false,
  online_only: false,
});
const entries = [
  example('a10.txt'),
  example('a2.txt'),
  example('z', true),
  example('.hidden'),
  example('Ex.bin'),
];

it('sorts naturally with folders first and filters without mutating the input', () => {
  expect(sortFiles(entries, defaults).map((e) => e.name)).toEqual([
    'z',
    'a2.txt',
    'a10.txt',
    'Ex.bin',
  ]);
  expect(sortFiles(entries, { ...defaults, desc: true, hidden: true })).toHaveLength(5);
  expect(sortFiles(entries, { ...defaults, filter: '.TXT' })).toHaveLength(2);
  expect(entries[0].name).toBe('a10.txt');
});

it('tracks independent Shift and Ctrl ranges using a stable anchor', () => {
  const first = pick(entries, cleared(), 1);
  const two = pick(entries, first, 4, true);
  expect(two.names.size).toBe(2);
  expect(pick(entries, two, 3, false, true).names).toEqual(new Set(['.hidden', 'Ex.bin']));
  expect(pick(entries, two, 4, true).names).toEqual(first.names);
  expect(pick(entries, first, 3, true, true).names.size).toBe(3);
  expect(pick(entries, first, 7)).toBe(first);
});

it('keeps range selection and file actions near the last row independent of folder length', () => {
  let reads = 0;
  const many = new Proxy(
    Array.from({ length: 100001 }, (_, i) => example('File ' + i)),
    {
      get(target, key, receiver) {
        if (typeof key === 'string' && /^\d+$/.test(key)) reads++;
        return Reflect.get(target, key, receiver);
      },
    },
  );
  const last = pick(many, cleared(), 100000);
  const shift = pick(many, last, 99998, false, true);
  expect(entryIndex(many, shift.active)).toBe(99998);
  expect(pickedItems(many, shift.names).map((f) => f.name)).toEqual([
    'File 99998',
    'File 99999',
    'File 100000',
  ]);
  expect(pickedBytes(many, shift.names)).toBe(31);
  expect(reads).toBeLessThan(100);
});
it('recovers display order after a refresh, filtering, hint eviction or backwards toggles', () => {
  const many = Array.from({ length: 1100 }, (_, i) => example('img_' + i));
  const first = pick(many, cleared(), 1099);
  const names = pick(many, first, 1, true).names;
  expect(pickedItems(many, names)).toEqual([many[1], many[1099]]);
  for (let i = 2; i < 900; i++) nameAt(many, i);
  expect(entryIndex(many, first.active)).toBe(1099);
  const reversed = [...many].reverse();
  expect(entryIndex(reversed, first.active)).toBe(0);
  expect(pickedItems(reversed, names)).toEqual([many[1099], many[1]]);
  const filtered = reversed.slice(0, 5);
  expect(pickedItems(filtered, names)).toEqual([many[1099]]);
  expect(pickedBytes(filtered, names)).toBeNull();
  expect(pickedBytes(entries, new Set(['z', 'Ex.bin']))).toBeNull();
  const all = new Set(many.map((f) => f.name));
  expect(pickedItems(many, all)).toHaveLength(many.length);
  expect(pickedBytes(many, all)).toBe(many.reduce((sum, f) => sum + (f.size ?? 0), 0));
});
