import { useMemo, useState, useRef } from 'react';
import {
  ArrowRightLeft,
  CopyCheck,
  FolderOpen,
  FolderSearch,
  FolderSync,
  ScanSearch,
  Trash2,
} from 'lucide-react';
import { useVirtualizer } from '@tanstack/react-virtual';
import type { VfsUri } from '../../lib/vfsUri';
import { formatBytes, formatDateTime, plural } from '../../lib/format';
import { describeError } from '../../lib/ipc';
import { asPath } from '../../store/fileActions';
import { choosePath } from '../../store/search';
import {
  clearReview,
  closeReview,
  scanReview,
  submitReview,
  automaticSelection,
  remainingCopies,
  revealReviewed,
  useReview,
  type Row,
  type Start,
  type ReviewMode,
  type Summary,
} from '../../store/review';
import { Panel } from './Panel';
import './organize.css';

function SideInfo({ item }: { item: Summary | null }) {
  return item ? (
    <span className="review-details" title={asPath(item.uri)}>
      {item.dir ? 'Folder' : formatBytes(item.size)}
      <small>{formatDateTime(item.modified)}</small>
    </span>
  ) : (
    <span>—</span>
  );
}
const statusLabels = {
  missing: 'New',
  extra: 'Destination only',
  different: 'Changed',
  blocked: 'Conflict',
  duplicate: 'Copy',
};
export function ReviewDialog({ start }: { start: Start }) {
  const { report, progress, error, scanning } = useReview();
  const [mode, setMode] = useState(start.mode);
  const [source, setSource] = useState(start.source);
  const [destination, setDestination] = useState(start.destination);
  const [verify, setVerify] = useState(true);
  const [hidden, setHidden] = useState(false);
  const [selected, setSelected] = useState(new Set<number>());
  const [confirmed, setConfirmed] = useState(false);
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState('');
  const [filter, setFilter] = useState('all');
  const duplicates = mode === 'duplicates';
  const summary = useMemo(() => {
    const rows = report?.rows ?? [];
    let bytes = 0,
      overwrite = 0;
    const stats = { missing: 0, extra: 0, different: 0, blocked: 0, duplicate: 0 };
    for (let i = 0; i < rows.length; i++) {
      const row = rows[i];
      stats[row.status]++;
      if (selected.has(i)) {
        bytes += row.left?.size ?? 0;
        if (row.status === 'different') overwrite++;
      }
    }
    return { stats, bytes, overwrite, copies: remainingCopies(rows, selected) };
  }, [report, selected]);
  const shown = useMemo(
    () =>
      report?.rows
        .map((row, id) => ({ row, id }))
        .filter(({ row }) => filter === 'all' || row.status === filter) ?? [],
    [report, filter],
  );
  const list = useRef<HTMLDivElement>(null);
  const virtual = useVirtualizer({
    count: shown.length,
    getScrollElement: () => list.current,
    estimateSize: () => 54,
    overscan: 4,
    initialRect: { width: 764, height: 270 },
  });
  function select(next: Set<number>) {
    setConfirmed(false);
    setSelected(next);
  }
  function reset() {
    clearReview();
    setProblem('');
    setFilter('all');
    select(new Set());
  }
  function changeMode(next: ReviewMode) {
    if (next !== mode) {
      reset();
      setMode(next);
    }
  }
  async function choose(destinationField = false) {
    try {
      const picked = await choosePath();
      if (!picked) return;
      reset();
      if (destinationField) setDestination(picked);
      else setSource(picked);
    } catch (e) {
      setProblem(describeError(e));
    }
  }
  function scan() {
    reset();
    void scanReview({
      source,
      destination: duplicates ? null : destination,
      include_hidden: hidden,
      verify,
    });
  }
  function toggle(id: number) {
    const picks = new Set(selected);
    if (!picks.delete(id)) picks.add(id);
    select(picks);
  }
  function folder(label: string, uri: VfsUri | null, right = false) {
    const path = uri ? asPath(uri) : 'Choose a folder…';
    return (
      <div className="review-location">
        <span>{label}</span>
        <button
          type="button"
          className="button"
          aria-label={`Choose ${label.toLowerCase()}`}
          title={path}
          onClick={() => void choose(right)}
          disabled={busy || scanning}
        >
          <FolderOpen size={15} />
          <span className="path-tail">
            <bdi dir="ltr">{path}</bdi>
          </span>
        </button>
      </div>
    );
  }
  const destructive = duplicates || summary.overwrite > 0;
  const allowed = !!report && selected.size > 0 && !busy && (!destructive || confirmed);
  async function submit() {
    if (!allowed || !report) return;
    setBusy(true);
    try {
      await submitReview(mode, report, selected, confirmed);
    } finally {
      setBusy(false);
    }
  }
  const prohibited = (row: Row, id: number) =>
    row.status === 'extra' ||
    row.status === 'blocked' ||
    (row.group != null && !selected.has(id) && summary.copies.get(row.group) === 1);
  return (
    <Panel
      title={duplicates ? 'Find duplicate files' : 'Compare and sync folders'}
      className={duplicates ? 'folder-review duplicates' : 'folder-review'}
      close={closeReview}
      busy={busy}
      actions={
        <>
          <span role="status" className="organize-count">
            {report
              ? selected.size
                ? `${selected.size.toLocaleString()} selected · ${formatBytes(summary.bytes)}`
                : plural(report.rows.length, 'result')
              : scanning
                ? 'Scanning…'
                : ''}
          </span>
          <button className="button button-quiet" disabled={busy} onClick={closeReview}>
            {scanning ? 'Cancel scan' : 'Close'}
          </button>
          {report && (
            <button
              className={duplicates ? 'button button-danger' : 'button button-primary'}
              disabled={!allowed}
              onClick={() => void submit()}
            >
              {duplicates ? <Trash2 size={15} /> : <FolderSync size={15} />}
              {duplicates ? 'Move to Trash' : 'Copy selected'}
            </button>
          )}
        </>
      }
    >
      <div className="review-tabs">
        <button
          type="button"
          className="button"
          aria-pressed={!duplicates}
          onClick={() => changeMode('compare')}
          disabled={busy || scanning}
        >
          <FolderSync size={15} />
          Compare folders
        </button>
        <button
          type="button"
          className="button"
          aria-pressed={duplicates}
          onClick={() => changeMode('duplicates')}
          disabled={busy || scanning}
        >
          <CopyCheck size={15} />
          Duplicates
        </button>
      </div>
      <div className="review-locations">
        {folder(duplicates ? 'Folder' : 'Source', source)}
        {!duplicates && (
          <>
            <button
              type="button"
              title="Swap source and destination"
              aria-label="Swap source and destination"
              className="icon-button"
              disabled={busy || scanning || !destination}
              onClick={() => {
                if (destination) {
                  reset();
                  setSource(destination);
                  setDestination(source);
                }
              }}
            >
              <ArrowRightLeft size={16} />
            </button>
            {folder('Destination', destination, true)}
          </>
        )}
      </div>
      <div className="organize-line review-options">
        {!duplicates && (
          <label>
            <input
              type="checkbox"
              disabled={busy || scanning}
              checked={verify}
              onChange={(e) => {
                reset();
                setVerify(e.target.checked);
              }}
            />
            Compare file contents
          </label>
        )}
        <label>
          <input
            type="checkbox"
            disabled={busy || scanning}
            checked={hidden}
            onChange={(e) => {
              reset();
              setHidden(e.target.checked);
            }}
          />
          Include hidden items
        </label>
        <button
          type="button"
          className={report ? 'button' : 'button button-primary'}
          disabled={busy || scanning || (!duplicates && !destination)}
          onClick={scan}
        >
          <ScanSearch size={15} />
          {report ? 'Scan again' : duplicates ? 'Find duplicates' : 'Compare'}
        </button>
      </div>
      {(problem || error) && <div role="alert">{problem || error}</div>}
      {scanning && (
        <div className="scan-progress">
          <progress />
          <span>
            {progress
              ? `${plural(progress.entries, 'entry', 'entries')} · ${plural(progress.hashed, 'file')} hashed · ${formatBytes(progress.bytes)} read`
              : 'Reading folders…'}
          </span>
        </div>
      )}
      {!report && !scanning && !error && (
        <p>
          {duplicates
            ? 'Matches require identical file contents. Empty files, links and online-only items are skipped. You choose which copies to keep.'
            : verify
              ? 'Preview a one-way copy from source to destination. Files found only in the destination are always kept.'
              : 'Quick comparison uses file size and modified time. Files with the same size and timestamp may have different contents.'}
        </p>
      )}
      {report && (
        <>
          <div className="review-summary">
            {duplicates ? (
              <strong>{plural(summary.copies.size, 'duplicate group')}</strong>
            ) : (
              <strong>{plural(report.same, 'matching file')}</strong>
            )}
            {report.skipped > 0 && (
              <span title="Hidden, linked, online-only or unreadable items may be excluded.">
                {report.skipped.toLocaleString()} skipped
              </span>
            )}
            {!duplicates && !!report.rows.length && (
              <select
                value={filter}
                aria-label="Show differences"
                onChange={(e) => {
                  setFilter(e.target.value);
                  if (list.current) list.current.scrollTop = 0;
                }}
              >
                <option value="all">All differences ({report.rows.length})</option>
                {(['missing', 'different', 'extra', 'blocked'] as const).map((k) => (
                  <option key={k} value={k}>
                    {statusLabels[k]} ({summary.stats[k]})
                  </option>
                ))}
              </select>
            )}
          </div>
          {!!report.rows.length && (
            <div className="organize-line review-picks">
              <button
                className="button button-quiet"
                onClick={() => {
                  setFilter('all');
                  select(automaticSelection(report.rows, mode));
                }}
              >
                {duplicates ? 'Select all except the first in each group' : 'Select new items'}
              </button>
              {!duplicates && !!summary.stats.different && (
                <button
                  className="button button-quiet"
                  onClick={() => {
                    setFilter('all');
                    select(automaticSelection(report.rows, mode, true));
                  }}
                >
                  Select new and changed
                </button>
              )}
              <button
                className="button button-quiet"
                disabled={!selected.size}
                onClick={() => select(new Set())}
              >
                Clear selection
              </button>
            </div>
          )}
          <div className="review-results">
            <div className="review-row review-heading">
              <span />
              <span>Relative path</span>
              <span>{duplicates ? 'Group' : 'Status'}</span>
              <span>{duplicates ? 'Size' : 'Source'}</span>
              {!duplicates && <span>Destination</span>}
              <span />
            </div>
            <div className="review-list" ref={list}>
              {!shown.length ? (
                <div className="organize-prompt">
                  {filter !== 'all'
                    ? 'No items in this category.'
                    : duplicates
                      ? 'No duplicates found.'
                      : 'No differences found among the checked items.'}
                </div>
              ) : (
                <div style={{ height: virtual.getTotalSize(), position: 'relative' }}>
                  {virtual.getVirtualItems().map((item) => {
                    const slot = shown[item.index];
                    if (!slot) return null;
                    const { row, id } = slot;
                    const file = row.left ?? row.right;
                    return (
                      <div
                        className="review-row review-entry"
                        key={id}
                        data-checked={selected.has(id)}
                        style={{ transform: `translateY(${item.start}px)` }}
                      >
                        <input
                          aria-label={`Select ${row.relative}`}
                          type="checkbox"
                          checked={selected.has(id)}
                          disabled={busy || prohibited(row, id)}
                          onChange={() => toggle(id)}
                        />
                        <button
                          className="review-file"
                          title={row.relative}
                          disabled={busy || prohibited(row, id)}
                          onClick={() => toggle(id)}
                        >
                          {row.relative}
                        </button>
                        <span data-state={row.status}>
                          {row.group ? `Group ${row.group}` : statusLabels[row.status]}
                        </span>
                        <SideInfo item={row.left} />
                        {!duplicates && <SideInfo item={row.right} />}
                        <button
                          type="button"
                          className="icon-button"
                          title="Show in file pane"
                          aria-label={`Show ${row.relative} in file pane`}
                          onClick={() => {
                            if (file) revealReviewed(start.side, file.uri);
                          }}
                        >
                          <FolderSearch size={15} />
                        </button>
                      </div>
                    );
                  })}
                </div>
              )}
            </div>
          </div>
          {destructive && selected.size > 0 ? (
            <label className="warning review-confirm">
              <input
                type="checkbox"
                checked={confirmed}
                onChange={(e) => setConfirmed(e.target.checked)}
              />
              {duplicates
                ? `Move ${selected.size} selected copies to Trash after verifying their contents`
                : `Permanently replace ${summary.overwrite} changed destination file${summary.overwrite === 1 ? '' : 's'}`}
            </label>
          ) : (
            !!report.rows.length && (
              <p>
                {duplicates
                  ? 'Keep at least one file in each group. Hard links count as a single file.'
                  : 'Only selected items are copied. Conflicts and destination-only files stay untouched.'}
              </p>
            )
          )}
        </>
      )}
    </Panel>
  );
}
