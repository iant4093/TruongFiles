import { convertMenu } from '../browser/convertMenu';
import { useEffect, useLayoutEffect, useMemo, useRef, useState, type CSSProperties } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { useVirtualizer } from '@tanstack/react-virtual';
import {
  ArrowUp,
  ChevronRight,
  File,
  Folder,
  FolderOpen,
  LayoutGrid,
  List,
  RefreshCw,
  Trash2,
} from 'lucide-react';
import { address, locationName } from '../../lib/vfsUri';
import { formatBytes, formatDateTime } from '../../lib/format';
import { treemap } from '../../lib/treemap';
import { useWorkspace } from '../../store/panesStore';
import { useBrowser } from '../../store/browser';
import {
  useStorage,
  storageLevel,
  freshStorage,
  closeStorage,
  drillStorage,
  revealStorage,
  usageFile,
  type Usage,
  type Breakdown,
} from '../../store/storage';
import { removeFiles } from '../../store/fileActions';
import type { ContextMenuItem } from '../ContextMenu';
import { Panel } from '../modals/Panel';
import './storage.css';

export function storageMenu(target: Element): ContextMenuItem[] | null {
  const node = target.closest<HTMLElement>('[data-usage]');
  if (!node) return null;
  const row = useStorage.getState().data?.rows[Number(node.dataset.usage)];
  if (!row) return [];
  const items: ContextMenuItem[] = [
    { label: 'Show in file pane', icon: <FolderOpen size={15} />, run: () => revealStorage(row) },
  ];
  if (row.is_dir)
    items.unshift({
      label: 'Analyze folder',
      icon: <LayoutGrid size={15} />,
      run: () => drillStorage(row),
    });
  const path = useStorage.getState().request?.path;
  if (!row.is_dir && path?.length)
    items.push(...convertMenu([usageFile(row)], path[path.length - 1], closeStorage));
  items.push({
    label: 'Move to Trash',
    icon: <Trash2 size={15} />,
    run: () => {
      closeStorage();
      return removeFiles([usageFile(row)]);
    },
  });
  return items;
}
type Quota = { total: number | null; used: number | null; free: number | null };
function Capacity({ quota }: { quota: Quota }) {
  const { used, free, total } = quota;
  const bytes = used ?? (total != null && free != null ? Math.max(0, total - free) : null);
  if (bytes === null && free === null) return null;
  const parts = [];
  if (bytes !== null)
    parts.push(`${formatBytes(bytes)}${total ? ` of ${formatBytes(total)}` : ''} used`);
  if (free !== null) parts.push(`${formatBytes(free)} free`);
  return (
    <div className="storage-quota">
      <span>{parts.join(' · ')}</span>
      {!!total && bytes !== null && (
        <meter min={0} max={total} value={Math.min(bytes, total)} aria-label="Used storage" />
      )}
    </div>
  );
}
function CloudQuota({ remote }: { remote: string }) {
  const [quota, setQuota] = useState<Quota | null>(null);
  useEffect(() => {
    let active = true;
    void invoke<Quota>('cloud_quota', { remote })
      .then((q) => {
        if (active) setQuota(q);
      })
      .catch(() => {});
    return () => {
      active = false;
    };
  }, [remote]);
  return quota ? <Capacity quota={quota} /> : null;
}

const colors = [
  '#6295df',
  '#46b5a6',
  '#9d85d6',
  '#d9985c',
  '#c36e92',
  '#72a8c4',
  '#91ad6b',
  '#969bad',
];
const color = (index: number) => colors[index < 0 ? colors.length - 1 : index % colors.length];
function percent(row: Usage, total: number) {
  if (row.bytes === 0 || !total) return '0%';
  const value = (row.bytes / total) * 100;
  return value < 0.1 ? '<0.1%' : value.toFixed(1) + '%';
}
function SizeRows({ data }: { data: Breakdown }) {
  const { rows, totals } = data;
  const wrapper = useRef<HTMLDivElement>(null);
  const list = useVirtualizer({
    count: rows.length,
    getScrollElement: () => wrapper.current,
    estimateSize: () => 40,
    overscan: 6,
    initialRect: { width: 790, height: 420 },
  });
  function onKey(e: React.KeyboardEvent, index: number) {
    const next =
      e.key === 'ArrowDown'
        ? index + 1
        : e.key === 'ArrowUp'
          ? index - 1
          : e.key === 'Home'
            ? 0
            : e.key === 'End'
              ? rows.length - 1
              : null;
    if (next == null || next < 0 || next >= rows.length) return;
    e.preventDefault();
    list.scrollToIndex(next, { align: 'auto' });
    requestAnimationFrame(() =>
      wrapper.current
        ?.querySelector<HTMLElement>(`[data-usage="${next}"]`)
        ?.focus({ preventScroll: true }),
    );
  }
  return (
    <div className="usage-table">
      <div className="usage-columns">
        <span>Name</span>
        <span>Share of folder</span>
        <span>Items</span>
        <span>Size ↓</span>
      </div>
      <div ref={wrapper} className="usage-scroll" role="list" aria-label="Largest items first">
        <div style={{ height: list.getTotalSize(), position: 'relative' }}>
          {list.getVirtualItems().map(({ index, start, size }) => {
            const row = rows[index];
            const Icon = row.is_dir ? Folder : File;
            return (
              <div
                className="usage-position"
                key={index}
                role="listitem"
                style={{ transform: `translateY(${start}px)`, height: size }}
              >
                <button
                  type="button"
                  className="usage-columns"
                  data-usage={index}
                  onKeyDown={(e) => onKey(e, index)}
                  title={row.name}
                  onClick={() => drillStorage(row)}
                >
                  <span>
                    <Icon size={16} strokeWidth={1.7} />
                    <span>{row.name}</span>
                  </span>
                  <span>
                    <i>
                      <i
                        style={{
                          width: `${totals.bytes ? (row.bytes / totals.bytes) * 100 : 0}%`,
                          backgroundColor: color(index),
                        }}
                      />
                    </i>
                    {percent(row, totals.bytes)}
                  </span>
                  <span>{row.is_dir ? (row.files + row.folders).toLocaleString() : '—'}</span>
                  <span>
                    {formatBytes(row.bytes)}
                    {row.is_dir && <ChevronRight size={13} />}
                  </span>
                </button>
              </div>
            );
          })}
        </div>
      </div>
    </div>
  );
}
function SizeMap({ data, showRows }: { data: Breakdown; showRows: () => void }) {
  const host = useRef<HTMLDivElement>(null);
  const [size, setSize] = useState({ width: 720, height: 350 });
  useLayoutEffect(() => {
    const observe = new ResizeObserver(([entry]) => {
      const { width, height } = entry.contentRect;
      if (width && height) setSize({ width, height });
    });
    if (host.current) observe.observe(host.current);
    return () => observe.disconnect();
  }, []);
  const tiles = useMemo(() => treemap(data.rows, size.width, size.height), [data.rows, size]);
  return (
    <div ref={host} className="usage-map" aria-label="Storage treemap">
      {!tiles.length && <p>All items have zero recorded size. Use the list to see them.</p>}
      {tiles.map((t) => {
        const row = data.rows[t.index];
        const label = `${t.name} · ${formatBytes(t.bytes)}`;
        return (
          <button
            key={t.index}
            className="usage-tile"
            type="button"
            data-usage={row ? t.index : undefined}
            title={label}
            aria-label={label}
            style={
              {
                left: t.x,
                top: t.y,
                width: t.width,
                height: t.height,
                '--tile': color(t.index),
              } as CSSProperties
            }
            onClick={() => (row ? drillStorage(row) : showRows())}
          >
            {t.width > 52 && t.height > 26 && <span>{t.name}</span>}
            {t.width > 72 && t.height > 48 && <small>{formatBytes(t.bytes)}</small>}
          </button>
        );
      })}
    </div>
  );
}
export function StorageView() {
  const { request, data, progress, error } = useStorage();
  const places = useWorkspace((s) => s.places);
  const drives = useBrowser((s) => s.volumes);
  const [map, setMap] = useState(false);
  if (!request) return null;
  const uri = request.path[request.path.length - 1];
  const base = uri.scheme === 'local' ? uri.path.replaceAll('\\', '/').toLowerCase() + '/' : '';
  const drive = drives
    .filter(
      (d) =>
        d.uri.scheme === 'local' &&
        base.startsWith(d.uri.path.replaceAll('\\', '/').replace(/\/$/, '').toLowerCase() + '/'),
    )
    .sort((a, b) => address(b.uri, places).length - address(a.uri, places).length)[0];
  const totals = data?.totals;
  return (
    <Panel
      title="Storage usage"
      close={closeStorage}
      className="usage-panel"
      actions={
        <>
          <small>
            {data?.indexed_ms
              ? `Indexed ${formatDateTime(data.indexed_ms)} · Excludes ignored files`
              : data
                ? 'Scan · Logical file sizes'
                : 'Sizes exclude links'}
            {data?.skipped ? ` · ${data.skipped.toLocaleString()} skipped` : ''}
          </small>
          <button className="button" onClick={() => revealStorage()}>
            Open folder
          </button>
          <button className="button" onClick={closeStorage}>
            {data || error ? 'Done' : 'Cancel'}
          </button>
        </>
      }
    >
      <div className="usage-tools">
        <button
          type="button"
          className="icon-button"
          aria-label="Up a level"
          disabled={request.path.length < 2}
          onClick={() => storageLevel(request.path.length - 2)}
        >
          <ArrowUp size={16} />
        </button>
        <div className="usage-path">
          {request.path.slice(-3).map((u, i, shown) => {
            const last = i === shown.length - 1;
            return (
              <button
                type="button"
                key={i}
                disabled={last}
                title={address(u, places)}
                onClick={() => storageLevel(request.path.length - shown.length + i)}
              >
                <span>{locationName(u, places)}</span>
                {!last && <ChevronRight size={12} />}
              </button>
            );
          })}
        </div>
        <button
          className="icon-button"
          title="Scan now, including ignored files"
          aria-label="Scan now"
          onClick={freshStorage}
        >
          <RefreshCw size={15} />
        </button>
        <div className="usage-switch">
          <button
            className="icon-button"
            title="List"
            aria-label="Size list"
            aria-pressed={!map}
            onClick={() => setMap(false)}
          >
            <List size={16} />
          </button>
          <button
            className="icon-button"
            title="Treemap"
            aria-label="Treemap"
            aria-pressed={map}
            onClick={() => setMap(true)}
          >
            <LayoutGrid size={15} />
          </button>
        </div>
      </div>
      <div className="usage-total">
        <div>
          <strong>{formatBytes(totals?.bytes ?? progress?.bytes ?? 0)}</strong>
          <span>
            {totals
              ? `${totals.files.toLocaleString()} files · ${totals.folders.toLocaleString()} folders`
              : error
                ? 'Scan stopped'
                : 'Calculating sizes…'}
          </span>
        </div>
        {uri.scheme === 'cloud' ? (
          <CloudQuota key={uri.remote} remote={uri.remote} />
        ) : (
          drive && <Capacity quota={{ total: drive.total, used: null, free: drive.free }} />
        )}
      </div>
      {error ? (
        <p role="alert">{error}</p>
      ) : !data ? (
        <p role="status">
          Scanning {progress ? `${progress.entries.toLocaleString()} items…` : 'folder…'}
        </p>
      ) : !data.rows.length ? (
        <p>This folder has no items to display.</p>
      ) : map ? (
        <SizeMap data={data} showRows={() => setMap(false)} />
      ) : (
        <SizeRows key={request.id} data={data} />
      )}
    </Panel>
  );
}
