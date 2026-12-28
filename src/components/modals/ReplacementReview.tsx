import { useEffect, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { asPath, type Conflicts, nextConflictCheck } from '../../store/fileActions';
import { describeError } from '../../lib/ipc';
import type { VfsUri } from '../../lib/vfsUri';
import { ConflictTable } from './ConflictTable';
import { Panel } from './Panel';

type Props = {
  destination: VfsUri;
  action: string;
  incoming: string;
  check: (request: number) => Promise<Conflicts>;
  confirm: (reviewed: string[]) => Promise<boolean>;
  back: () => void;
  close: () => void;
};

export function ReplacementReview({
  destination,
  action,
  incoming,
  check,
  confirm,
  back,
  close,
}: Props) {
  const [report, setReport] = useState<Conflicts>();
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(false);
  // The plan is fixed while this step is open. Going back discards the
  // entire report, including permission to replace the reviewed versions.
  const [inspect] = useState(() => check);
  useEffect(() => {
    const request = nextConflictCheck();
    let active = true;
    let pending = true;
    void inspect(request).then(
      (response) => {
        pending = false;
        if (!active) return;
        if (
          response.collisions !== (response.reviewed?.length ?? 0) ||
          response.collisions !== (response.details?.length ?? 0)
        ) {
          setError('Some files could not be checked. Go back and try again.');
        } else setReport(response);
      },
      (e: unknown) => {
        pending = false;
        if (active) setError(describeError(e));
      },
    );
    return () => {
      active = false;
      if (pending) void invoke('transfer_cancel_check', { request }).catch(() => {});
    };
  }, [inspect]);

  async function submit() {
    if (busy || !report) return;
    setBusy(true);
    try {
      if (await confirm(report.reviewed ?? [])) close();
    } catch (e) {
      setError(describeError(e));
    } finally {
      setBusy(false);
    }
  }
  const count = report?.collisions ?? 0;
  const label = count === 1 ? '1 file' : `${count.toLocaleString()} files`;
  return (
    <Panel
      title="Review replacements"
      className={count ? 'has-comparison' : ''}
      close={close}
      busy={busy}
      actions={
        <>
          <button className="button button-quiet" onClick={close} disabled={busy}>
            Cancel
          </button>
          <button className="button" data-initial onClick={back} disabled={busy}>
            Back
          </button>
          {report && (
            <button
              className={count ? 'button button-danger' : 'button button-primary'}
              disabled={busy}
              onClick={() => void submit()}
            >
              {count ? `Replace ${label}` : action}
            </button>
          )}
        </>
      }
    >
      <p>
        Destination <strong>{asPath(destination)}</strong>
      </p>
      {!report && !error && (
        <p role="status">
          <span className="spinner" aria-hidden="true" /> Checking existing names…
        </p>
      )}
      {report && (
        <>
          <p role="status">
            {count ? `This will permanently replace ${label}.` : 'No files will be replaced.'}
          </p>
          {count > 0 && <ConflictTable rows={report.details!} generated={incoming} />}
          <p>
            TruongFiles checks these names again before starting. Repeated output names get a
            number.
          </p>
        </>
      )}
      {error && <span role="alert">{error}</span>}
    </Panel>
  );
}
