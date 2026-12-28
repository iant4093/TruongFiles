import { ChevronLeft, ChevronRight } from 'lucide-react';
import { useDeferredValue, useMemo, useState } from 'react';
import { formatBytes, formatDateTime } from '../../lib/format';
import { nameKey, plainSearch } from '../../lib/ordering';
import type { ConflictRow, ConflictItem } from '../../store/fileActions';

const names = {
  read_only: 'Read-only',
  archive: 'Archive item',
  folder: 'Folder',
  online: 'Online only',
  link: 'Link',
};
const pageSize = 4;

function Summary({ item, other }: { item: ConflictItem | null; other: ConflictItem | null }) {
  if (!item) return <span>—</span>;
  const [kind, size, date] = item;
  if (kind !== 'file') return <span>{names[kind]}</span>;
  const otherDate = other?.[2];
  const newer = date != null && otherDate != null && date > otherDate;
  const closeTimes =
    date != null && otherDate != null && date !== otherDate && Math.abs(date - otherDate) < 60000;
  return (
    <>
      <span title={size == null ? undefined : `${size.toLocaleString()} bytes`}>
        {formatBytes(size)}
      </span>
      {newer ? <strong className="version-label">Newer</strong> : null}
      {date != null && (
        <small
          title={
            date > 0 && Number.isFinite(new Date(date).getTime())
              ? new Date(date).toISOString()
              : undefined
          }
        >
          {closeTimes
            ? new Date(date).toLocaleString(undefined, {
                month: 'short',
                day: 'numeric',
                hour: 'numeric',
                minute: '2-digit',
                second: '2-digit',
                fractionalSecondDigits: 3,
              })
            : formatDateTime(date)}
        </small>
      )}
    </>
  );
}

export function ConflictTable({ rows, generated }: { rows: ConflictRow[]; generated?: string }) {
  const [filter, setFilter] = useState('');
  const [page, setPage] = useState(0);
  const query = useDeferredValue(filter.trim());
  const matches = useMemo(() => {
    if (!query) return rows;
    const plain = plainSearch(query);
    const key = nameKey(query, plain);
    return rows.filter(([name]) => nameKey(name, plain).includes(key));
  }, [query, rows]);
  const offset = Math.min(
    page * pageSize,
    Math.max(0, Math.floor((matches.length - 1) / pageSize) * pageSize),
  );
  const end = Math.min(matches.length, offset + pageSize);
  return (
    <section className="conflict-review" aria-label="Compare existing files">
      {rows.length > pageSize && (
        <div className="conflict-nav">
          <input
            type="search"
            value={filter}
            placeholder="Find a name"
            aria-label="Find a conflicting name"
            onChange={(e) => {
              setFilter(e.target.value);
              setPage(0);
            }}
          />
          <span role="status">
            {matches.length
              ? `${offset + 1}–${end} of ${matches.length.toLocaleString()}`
              : 'No matches'}
          </span>
          <button
            type="button"
            className="icon-button"
            aria-label="Previous names"
            disabled={offset === 0}
            onClick={() => setPage((n) => n - 1)}
          >
            <ChevronLeft size={16} />
          </button>
          <button
            type="button"
            className="icon-button"
            aria-label="Next names"
            disabled={end === matches.length}
            onClick={() => setPage((n) => n + 1)}
          >
            <ChevronRight size={16} />
          </button>
        </div>
      )}
      {matches.length > 0 && (
        <table>
          <thead>
            <tr>
              <th scope="col">Name</th>
              <th scope="col">Incoming</th>
              <th scope="col">In destination</th>
            </tr>
          </thead>
          <tbody>
            {matches.slice(offset, end).map(([name, incoming, existing], i) => (
              <tr key={offset + i}>
                <th scope="row">
                  <bdi>{name}</bdi>
                </th>
                <td>{generated || <Summary item={incoming} other={existing} />}</td>
                <td>
                  {existing ? <Summary item={existing} other={incoming} /> : 'Same incoming name'}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
      {rows.length > pageSize && (
        <small>Choices apply to all {rows.length.toLocaleString()} conflicts.</small>
      )}
    </section>
  );
}
