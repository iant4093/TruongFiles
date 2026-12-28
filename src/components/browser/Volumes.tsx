import { HardDrive, RefreshCw, Usb } from 'lucide-react';
import { formatBytes } from '../../lib/format';
import { address } from '../../lib/vfsUri';
import { useBrowser } from '../../store/browser';
import { useWorkspace, type Side } from '../../store/panesStore';

export function Volumes({ side, compact = false }: { side: Side; compact?: boolean }) {
  const { places, navigate } = useWorkspace();
  const drives = useBrowser((s) => s.volumes);
  const checking = useBrowser((s) => s.checking);
  const error = useBrowser((s) => s.error);
  const load = useBrowser((s) => s.load);
  if (compact && !drives.length) return null;
  return (
    <section className={compact ? '' : 'home-page'} aria-label="Drives">
      <div className="home-heading">
        <h2>Devices and drives</h2>
        <button
          type="button"
          className="icon-button"
          onClick={() => void load()}
          title="Refresh drives"
          aria-label="Refresh drives"
          disabled={checking}
        >
          <RefreshCw size={14} />
        </button>
      </div>
      <div className="volume-grid">
        {drives.map((d) => {
          const Icon = d.removable ? Usb : HardDrive;
          const path = address(d.uri, places);
          const percent = d.total ? Math.round(100 * (1 - d.free / d.total)) : 0;
          return (
            <button
              key={path}
              type="button"
              data-location={path}
              className="drive"
              title={path}
              onClick={() => navigate(side, d.uri)}
            >
              <Icon size={26} strokeWidth={1.4} />
              <span className="drive-detail">
                <span className="tw:truncate">{d.name}</span>
                {d.total > 0 && (
                  <>
                    <span className="progress-bar">
                      <span
                        style={{ width: percent + '%' }}
                        className={percent > 90 ? 'full' : ''}
                      />
                    </span>
                    <span className="muted">
                      {formatBytes(d.free)} free of {formatBytes(d.total)}
                    </span>
                  </>
                )}
              </span>
            </button>
          );
        })}
      </div>
      {!drives.length && (
        <div className="files-empty" role="status">
          {checking ? 'Looking for drives…' : error || 'No drives found.'}
        </div>
      )}
    </section>
  );
}
