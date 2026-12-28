import { FolderOrder, type OrderRequest } from './ordering';

let folder: FolderOrder | undefined;
let idle: ReturnType<typeof setTimeout> | undefined;
self.onmessage = (ev: MessageEvent<OrderRequest>) => {
  const { rows, display, serial } = ev.data;
  clearTimeout(idle);
  if (rows) folder = new FolderOrder(rows);
  if (!folder) throw new Error('Missing folder listing');
  const order = folder.order(display);
  const copy = order.length > 2048 ? order.slice() : null;
  self.postMessage({ serial, order }, { transfer: [order.buffer] });
  if (!copy) return;

  // Deliver the visible list first. Yield between batches so a new filter
  // or refresh can replace this work without waiting for the full index.
  const build = folder.prefixBlocks(copy);
  const prefixes: string[] = [];
  const advance = () => {
    const deadline = performance.now() + 8;
    do {
      const next = build.next();
      if (next.done) {
        self.postMessage({ serial, prefixes });
        return;
      }
      prefixes.push(next.value);
    } while (performance.now() < deadline);
    idle = setTimeout(advance, 0);
  };
  idle = setTimeout(advance, 80);
};
