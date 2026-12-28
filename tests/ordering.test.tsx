import { act, renderHook, waitFor } from '@testing-library/react';
import { expect, it, vi, afterEach } from 'vitest';
import { type FileEntry, defaults } from '../src/lib/files';
import {
  fileType,
  attachPrefixes,
  prefixIndex,
  nameKey,
  plainSearch,
  FolderOrder,
  packOrderKeys,
  type OrderRequest,
  type OrderOptions,
} from '../src/lib/ordering';
import { useOrderedFiles } from '../src/components/browser/useOrderedFiles';

afterEach(() => vi.unstubAllGlobals());
it('moves 100k sort keys off the UI thread and ignores late worker replies', async () => {
  let receive: ((ev: { data: { serial: number; order: Uint32Array } }) => void) | undefined;
  const posted: OrderRequest[] = [];
  const terminate = vi.fn();
  vi.stubGlobal(
    'Worker',
    class {
      set onmessage(handler: typeof receive) {
        receive = handler;
      }
      postMessage(msg: OrderRequest, transfer: ArrayBuffer[]) {
        posted.push(structuredClone(msg, { transfer }));
        if (msg.rows) expect(msg.rows.size.byteLength).toBe(0);
      }
      terminate = terminate;
    },
  );
  const entries: FileEntry[] = Array.from({ length: 100001 }, (_, n) => ({
    name: `image-${n}.jpg`,
    uri: { scheme: 'local', path: `/test/image-${n}.jpg` },
    hidden: false,
    is_dir: false,
    is_archive: false,
    is_symlink: false,
    readonly: false,
    mime_hint: null,
    online_only: false,
    size: n,
    modified_ms: n,
  }));
  const { result, rerender, unmount } = renderHook((display) => useOrderedFiles(entries, display), {
    initialProps: defaults,
  });
  expect(result.current.ordering).toBe(true);
  await waitFor(() => expect(posted.length).toBe(1));
  const rows = posted[0].rows!;
  expect(Object.keys(rows).sort()).toEqual(['flags', 'modified_ms', 'names', 'size']);
  expect(rows.names).toHaveLength(100001);
  expect(rows.names[99]).toBe(entries[99].name);
  expect(rows.size[99]).toBe(entries[99].size);
  expect(rows.modified_ms[99]).toBe(entries[99].modified_ms);
  rerender({ ...defaults, filter: '100000' });
  await waitFor(() => expect(posted.length).toBe(2));
  expect(posted[1].rows).toBeUndefined();
  act(() => receive?.({ data: { serial: posted[0].serial, order: new Uint32Array([0]) } }));
  expect(result.current.ordering).toBe(true);
  act(() => receive?.({ data: { serial: posted[1].serial, order: new Uint32Array([100000]) } }));
  expect(result.current.items[0]).toBe(entries[100000]);
  expect(result.current.ordering).toBe(false);
  const ordered = result.current.items;
  rerender({ ...defaults, filter: '100000', view: 'extra' });
  expect(result.current.ordering).toBe(false);
  expect(result.current.items).toBe(ordered);
  expect(posted.length).toBe(2);
  unmount();
  expect(terminate).toHaveBeenCalled();
});

it('preserves natural ordering across filters, tied names, folder grouping and transferred replies', () => {
  const rows = [
    'é10.md',
    'e2.md',
    'E2.MD',
    'e02.md',
    'F',
    'e2.md',
    '.e1',
    '📷.CR3',
    'Ảnh-6',
    'Ảnh-30',
  ].map((name, i) => ({
    name,
    is_dir: i === 4 || i === 5,
    hidden: i === 5 || i === 6,
    size: i % 3 ? i * 1e10 : null,
    modified_ms: i % 2 ? 1700000000000 + i : null,
  }));
  const folder = new FolderOrder(packOrderKeys(rows));
  const collator = new Intl.Collator(undefined, { numeric: true, sensitivity: 'base' });
  for (const sort of ['name', 'size', 'type', 'modified_ms'] as const)
    for (const desc of [false, true])
      for (const foldersFirst of [true, false])
        for (const [hidden, filter] of [
          [true, ''],
          [false, ''],
          [true, '  E2 '],
          [false, 'ảnh'],
          [false, 'nothing'],
          [true, ''],
        ] as const) {
          const display: OrderOptions = { sort, desc, foldersFirst, hidden, filter };
          const expected = rows
            .filter(
              (row) =>
                (hidden || !row.hidden) &&
                row.name.toLowerCase().includes(filter.trim().toLowerCase()),
            )
            .sort((a, b) => {
              if (foldersFirst && a.is_dir !== b.is_dir) return a.is_dir ? -1 : 1;
              const primary =
                sort === 'name'
                  ? 0
                  : sort === 'type'
                    ? collator.compare(fileType(a), fileType(b))
                    : (a[sort] ?? -1) - (b[sort] ?? -1);
              return (primary || collator.compare(a.name, b.name)) * (desc ? -1 : 1);
            })
            .map((row) => rows.indexOf(row));
          const order = folder.order(display);
          const reply = structuredClone(order, { transfer: [order.buffer] });
          expect(Array.from(reply)).toEqual(expected);
        }
});

it('filters accented names without changing address spelling', () => {
  const names = ['Ảnh-10.jpg', 'A\u0309nh-2.jpg', 'Anh-3.jpg', 'Đăng.txt', '日本語.txt'];
  const folder = new FolderOrder(
    packOrderKeys(
      names.map((name) => ({ name, is_dir: false, hidden: false, size: null, modified_ms: null })),
    ),
  );
  const results = (filter: string) =>
    Array.from(folder.order({ ...defaults, filter }), (i) => names[i]);
  expect(results('anh')).toEqual(['A\u0309nh-2.jpg', 'Anh-3.jpg', 'Ảnh-10.jpg']);
  expect(results('Ảnh')).toEqual(['A\u0309nh-2.jpg', 'Ảnh-10.jpg']);
  expect(results('Dang')).toEqual(['Đăng.txt']);
  expect(results('日本')).toEqual(['日本語.txt']);
});

it('matches the complete normalized prefix scan through cycling, accents and unusual names', () => {
  const names = [
    'Adam',
    'REPORT.txt',
    'Ảnh 2',
    'A\u0309nh 9',
    'anh 1',
    'Élodie',
    'E\u0301dita',
    'da',
    'Đà',
    'Đa\u0300 Nă\u0303ng',
    'straße',
    'İstanbul',
    'ẞ',
    'Kit',
    'ぎ',
    'ぎ',
    'File.',
    '1-2',
    '😀',
    'ΘΈΑ',
    'ΟΣ.Τ',
    'Ångstrom',
    'A\u030A',
    'Á',
    '\u0301xyz',
    'a\u0327\u0301',
    '=\u0338file',
    'x\u0327',
    '1\u0308.',
  ];
  const rows = names.map((name) => ({ name }));
  const prefixes = new Set([
    'anh',
    'ả',
    'ẢNH',
    'a',
    'b',
    'd',
    'da',
    'đ',
    'e',
    'kit',
    'i',
    'x',
    '1',
    'é',
    'missing',
    '=',
  ]);
  for (const name of names) for (let n = 1; n <= name.length; n++) prefixes.add(name.slice(0, n));
  for (const prefix of prefixes)
    for (const start of [0, 1, 4, names.length - 1, names.length]) {
      const key = prefix.toLowerCase().normalize('NFC');
      const position = [...rows.slice(start), ...rows.slice(0, start)].findIndex((row) =>
        nameKey(row.name, plainSearch(key)).startsWith(key),
      );
      expect(prefixIndex(rows, prefix, start), prefix + ' at ' + start).toBe(
        position < 0 ? -1 : (start + position) % rows.length,
      );
    }
});

it('skips unrelated prefix blocks and preserves exact cycling across hidden rows and resorting', () => {
  let reads = 0;
  const names = [
    'A\u0309nh',
    '東京',
    'Đà',
    'PHOTO',
    'report',
    'école',
    'pictures numbered-',
    'Ångstrom',
  ];
  const rows = Array.from({ length: 9011 }, (_, i) => ({
    name: names[i % names.length] + String(i).padStart(5, '0') + '.jpg',
    is_dir: i % 12 === 0,
    hidden: i % 14 === 0,
    size: i,
    modified_ms: i,
  }));
  const data = new FolderOrder(packOrderKeys(rows));
  for (const patch of [
    {},
    { desc: true, sort: 'size' as const },
    { hidden: true, filter: 'anh' },
    { foldersFirst: false, sort: 'modified_ms' as const },
  ]) {
    const order = data.order({ ...defaults, ...patch });
    const visible = Array.from(order, (i) => rows[i]);
    const view = new Proxy(visible, {
      get(target, key, receiver) {
        if (typeof key === 'string' && /^\d+$/.test(key)) reads++;
        return Reflect.get(target, key, receiver);
      },
    });
    attachPrefixes(view, Array.from(data.prefixBlocks(order)));
    expect(prefixIndex(view, 'no such filename')).toBe(-1);
    expect(reads).toBe(0);
    for (const query of [
      'anh',
      'Ảnh',
      'Ảnh000',
      'dA',
      'đà',
      '東京',
      'PHOTO',
      'report000',
      'écOlE',
      'pictures numbered-086',
      'angstrom',
      'あ',
    ]) {
      for (const start of [0, 255, 256, Math.floor(visible.length / 2), visible.length - 3]) {
        const key = query.toLowerCase().normalize('NFC');
        const found = [...visible.slice(start), ...visible.slice(0, start)].findIndex((f) =>
          nameKey(f.name, plainSearch(key)).startsWith(key),
        );
        expect(prefixIndex(view, query, start)).toEqual(
          found < 0 ? -1 : (found + start) % visible.length,
        );
      }
    }
    reads = 0;
  }
});
