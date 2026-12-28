// A weighted binary subdivision. Split across the longest side, near
// half the remaining bytes, so each tile area represents its actual share.
import type { Usage } from '../store/storage';
type Weight = { index: number; bytes: number; name: string };
export type Tile = Weight & { x: number; y: number; width: number; height: number };
export function treemap(rows: Usage[], width: number, height: number, maximum = 144): Tile[] {
  if (!(width > 0 && height > 0)) return [];
  const group: Weight[] = [];
  let hidden = 0,
    extra = 0;
  for (let i = 0; i < rows.length; i++) {
    const item = rows[i];
    if (!(item.bytes > 0)) continue;
    if (group.length < maximum - 1) group.push({ index: i, bytes: item.bytes, name: item.name });
    else {
      hidden++;
      extra += item.bytes;
    }
  }
  if (hidden) group.push({ index: -1, bytes: extra, name: `${hidden.toLocaleString()} more` });
  const tiles: Tile[] = [];
  function fill(items: Weight[], x: number, y: number, w: number, h: number) {
    if (!items.length) return;
    if (items.length === 1) {
      tiles.push({ ...items[0], x, y, width: w, height: h });
      return;
    }
    const total = items.reduce((sum, row) => sum + row.bytes, 0);
    let cutoff = 1;
    let weight = items[0].bytes;
    while (
      cutoff < items.length - 1 &&
      Math.abs(total / 2 - weight - items[cutoff].bytes) < Math.abs(total / 2 - weight)
    ) {
      weight += items[cutoff].bytes;
      cutoff++;
    }
    const fraction = weight / total;
    if (w >= h) {
      const left = w * fraction;
      fill(items.slice(0, cutoff), x, y, left, h);
      fill(items.slice(cutoff), x + left, y, w - left, h);
    } else {
      const top = h * fraction;
      fill(items.slice(0, cutoff), x, y, w, top);
      fill(items.slice(cutoff), x, y + top, w, h - top);
    }
  }
  fill(group, 0, 0, width, height);
  return tiles;
}
