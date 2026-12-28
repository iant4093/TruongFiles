import { memo } from 'react';
import {
  ArrowLeftRight,
  Check,
  Pause,
  Play,
  X,
  TriangleAlert,
  FolderOpen,
  CircleSlash,
  Copy,
} from 'lucide-react';
import { address, same, type VfsUri } from '../../lib/vfsUri';
import { copyText } from '../../lib/clipboard';
import { activateEditor } from '../../store/editorStore';
import { useWorkspace, other } from '../../store/panesStore';
import { useBrowser } from '../../store/browser';
import { toast } from '../../store/feedback';
import { formatBytes } from '../../lib/format';
import { useJobs, jobAction, finished, percent, type Activity } from '../../store/jobsStore';

function goToFolder(uri: VfsUri) {
  const state = useWorkspace.getState();
  const side = state.focused;
  for (const target of [side, other(side)]) {
    if (target === 'right' && !state.split) continue;
    const tab = state[target]?.tabs.find((t) => same(t.uri, uri));
    if (!tab) continue;
    activateEditor(target, null);
    state.select(target, tab.id);
    const table = useBrowser.getState()[target];
    if (table && same(table.uri, uri)) table.focus();
    return;
  }
  const previous = state[side]?.selected;
  state.open(side, uri);
  if (previous !== useWorkspace.getState()[side]?.selected) activateEditor(side, null);
}

const Row = memo(function Row({ item: a }: { item: Activity }) {
  const places = useWorkspace((s) => s.places);
  const path = a.destination ?? a.source_folder;
  const folder = path ? address(path, places) : '';
  const jump = a.destination ? 'Open destination' : 'Open source folder';
  const pct = percent(a);
  const Icon =
    a.status === 'failed'
      ? TriangleAlert
      : a.status === 'done'
        ? Check
        : a.status === 'cancelled'
          ? CircleSlash
          : a.status === 'paused'
            ? Pause
            : ArrowLeftRight;
  const done = finished(a);
  return (
    <li className={`job-row status-${a.status}`}>
      <Icon size={17} aria-hidden="true" />
      <div className="job-summary">
        <div className="job-heading">
          <strong title={a.label}>{a.label}</strong>
          <span>
            {a.status}
            {pct !== null && !done ? ` · ${pct}%` : ''}
          </span>
        </div>
        {path && (
          <button
            type="button"
            className="job-path"
            title={jump + ' · ' + folder}
            aria-label={jump + ' · ' + folder}
            onClick={() => goToFolder(path)}
          >
            <FolderOpen size={13} aria-hidden="true" />
            <span>{folder}</span>
          </button>
        )}
        {!done && <progress aria-label={a.label} max={100} value={pct ?? undefined} />}
        {a.detail ? (
          <small>{a.detail}</small>
        ) : !done && a.bytes_done > 0 ? (
          <small>
            {formatBytes(a.bytes_done)}
            {a.bytes_total ? ' of ' + formatBytes(a.bytes_total) : ''}
            {a.speed_bps > 0 && a.status === 'running' && ` · ${formatBytes(a.speed_bps)}/s`}
            {a.status === 'running' &&
              a.eta_sec !== null &&
              a.eta_sec > 0 &&
              ` · ${a.eta_sec < 60 ? a.eta_sec + ' sec' : Math.ceil(a.eta_sec / 60) + ' min'} left`}
          </small>
        ) : null}
      </div>
      {a.status === 'failed' && a.detail && (
        <button
          type="button"
          className="icon-button"
          title="Copy error"
          aria-label={'Copy error · ' + a.label}
          onClick={() => {
            void copyText(a.detail).then((ok) =>
              ok ? toast.success('Error copied.') : toast.error('Could not copy error.'),
            );
          }}
        >
          <Copy size={15} />
        </button>
      )}
      {a.pausable && (a.status === 'running' || a.status === 'paused') && (
        <button
          className="icon-button"
          title={a.status === 'paused' ? 'Resume' : 'Pause'}
          aria-label={(a.status === 'paused' ? 'Resume' : 'Pause') + ' · ' + a.label}
          onClick={() => jobAction('job_pause', a.job_id, a.status !== 'paused')}
        >
          {a.status === 'paused' ? <Play size={15} /> : <Pause size={15} />}
        </button>
      )}
      {!done && (
        <button
          className="icon-button"
          title="Cancel"
          aria-label={'Cancel · ' + a.label}
          disabled={a.status === 'cancelling'}
          onClick={() => jobAction('job_cancel', a.job_id)}
        >
          <X size={15} />
        </button>
      )}
    </li>
  );
});
export function Transfers() {
  const rows = useJobs((s) => s.items);
  if (!rows.length)
    return (
      <div className="drawer-empty">
        <ArrowLeftRight size={18} />
        No active transfers
      </div>
    );
  return (
    <div className="jobs-panel">
      <ul aria-label="File activity">
        {rows.map((row) => (
          <Row key={row.job_id} item={row} />
        ))}
      </ul>
      {rows.some(finished) && (
        <button className="button button-quiet" onClick={() => jobAction('job_clear')}>
          Clear finished
        </button>
      )}
    </div>
  );
}
