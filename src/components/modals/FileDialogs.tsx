import { toast } from '../../store/feedback';
import { fileStem } from '../../lib/ordering';
import { blockWebviewKeys } from '../../lib/appShell';
import { useCallback, useEffect, useRef, useState } from 'react';
import { Channel, invoke } from '@tauri-apps/api/core';
import { Check, Copy, FileDigit, Folder, LoaderCircle, X } from 'lucide-react';
import {
  applyName,
  asPath,
  cancelPasteCheck,
  copyPaths,
  transfer,
  useActions,
  type Naming,
} from '../../store/fileActions';
import { type Progress, jobAction, percent } from '../../store/jobsStore';
import { type FileEntry, fileType } from '../../lib/files';
import { describeError } from '../../lib/ipc';
import { formatBytes, formatDateTime } from '../../lib/format';
import { copyText } from '../../lib/clipboard';
import { readWithPassword } from '../../store/archiveAccess';
import { Panel } from './Panel';
import { ConflictTable } from './ConflictTable';
import { SelectionProperties, FolderContents } from './SelectionProperties';

export function NameField({ request: n }: { request: Naming }) {
  const ref = useRef<HTMLInputElement>(null);
  const [text, setText] = useState(n.initial);
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    const field = ref.current;
    field?.focus();
    field?.setSelectionRange(0, n.file?.is_dir ? n.initial.length : fileStem(n.initial).length);
  }, [n]);
  function cancel() {
    useActions.setState({ naming: null });
    n.table.focus();
  }
  return (
    <form
      className="name-field"
      onKeyDown={(e) => {
        blockWebviewKeys(e.nativeEvent);
        e.stopPropagation();
        if (e.key === 'Escape' && !busy) cancel();
      }}
      onSubmit={(e) => {
        e.preventDefault();
        if (!text.trim() || busy) return;
        setBusy(true);
        void applyName(n, text).catch((err) => {
          if (!ref.current || (n.id != null && useActions.getState().naming !== n)) {
            toast.error(
              describeError(err),
              n.kind === 'rename' ? 'Could not rename ' + n.initial : 'Could not create ' + text,
            );
            return;
          }
          setError(describeError(err));
          setBusy(false);
          requestAnimationFrame(() => ref.current?.focus());
        });
      }}
    >
      <input
        ref={ref}
        aria-label={n.kind === 'rename' ? 'Rename' : 'Name'}
        value={text}
        onChange={(e) => {
          setText(e.target.value);
          setError('');
        }}
        disabled={busy}
      />
      <button className="icon-button" title="Save name" disabled={busy || !text.trim()}>
        <Check size={15} />
      </button>
      <button type="button" className="icon-button" onClick={cancel} title="Cancel" disabled={busy}>
        <X size={15} />
      </button>
      {error && (
        <span className="warning" role="alert">
          {error}
        </span>
      )}
    </form>
  );
}

function Properties({ file: f }: { file: FileEntry }) {
  const [hash, setHash] = useState('');
  const [expected, setExpected] = useState('');
  const auto = useActions((s) => s.hashOnOpen);
  const [error, setError] = useState('');
  const [progress, setProgress] = useState<Progress | null>(null);
  const [working, setWorking] = useState(false);
  const active = useRef<(() => void) | null>(null);
  const cancel = useCallback(() => {
    active.current?.();
    active.current = null;
  }, []);
  useEffect(() => cancel, [cancel, f.uri]);
  function close() {
    cancel();
    useActions.setState({ properties: null, hashOnOpen: false });
  }
  const checksum = useCallback(async () => {
    if (active.current) return;
    setWorking(true);
    setError('');
    setProgress(null);
    const controller = new AbortController();
    let cancelled = false;
    let sent = false;
    let id: number | undefined;
    function stop() {
      cancelled = true;
      controller.abort();
      if (!sent && id != null) {
        sent = true;
        jobAction('job_cancel', id);
      }
    }
    active.current = stop;
    let attempt = 0;
    try {
      const hash = await readWithPassword(
        f.uri,
        (password) => {
          const current = ++attempt;
          id = undefined;
          const onProgress = new Channel<Progress>();
          onProgress.onmessage = (update) => {
            if (current !== attempt) return;
            id = update.job_id;
            if (cancelled) stop();
            else setProgress(update);
          };
          return invoke<string>('vfs_checksum', {
            uri: f.uri,
            ...(f.uri.scheme === 'archive' && { password }),
            onProgress,
          });
        },
        controller.signal,
      );
      if (!cancelled && hash) setHash(hash);
    } catch (e) {
      if (!cancelled) setError(describeError(e));
    } finally {
      if (active.current === stop) {
        active.current = null;
        setWorking(false);
      }
    }
  }, [f.uri]);
  useEffect(() => {
    if (!auto) return;
    const timer = setTimeout(() => void checksum(), 0);
    return () => clearTimeout(timer);
  }, [auto, checksum]);
  const Icon = f.is_dir ? Folder : FileDigit;
  return (
    <Panel
      title={auto ? 'SHA-256 checksum' : 'Properties'}
      close={close}
      actions={
        <>
          <button type="button" className="button" onClick={() => void copyPaths([f])}>
            Copy path
          </button>
          <button type="button" className="button button-primary" data-initial onClick={close}>
            Close
          </button>
        </>
      }
    >
      <h3>
        <Icon size={19} /> <bdi>{f.name}</bdi>
      </h3>
      <dl className="facts">
        <dt>Type</dt>
        <dd>{fileType(f)}</dd>
        <dt>Location</dt>
        <dd>{asPath(f.uri)}</dd>
        {f.size != null && (
          <>
            <dt>Size</dt>
            <dd>
              {formatBytes(f.size)} ({f.size.toLocaleString()} bytes)
            </dd>
          </>
        )}
        <dt>Modified</dt>
        <dd>{formatDateTime(f.modified_ms) || 'Unknown'}</dd>
        <dt>Attributes</dt>
        <dd>
          {[
            f.hidden && 'Hidden',
            f.readonly && 'Read-only',
            f.online_only && 'Online only',
            f.is_symlink && 'Link',
            f.encrypted && 'Password protected',
          ]
            .filter(Boolean)
            .join(' · ') || 'Normal'}
        </dd>
      </dl>
      {f.is_dir && <FolderContents folders={[f]} fileBytes={0} unknownSize={false} />}
      {!f.is_dir && !f.online_only && !f.is_symlink && (
        <div className="checksum">
          {hash ? (
            <>
              <code>{hash}</code>
              <button
                className="icon-button"
                title="Copy SHA-256"
                onClick={() => void copyText(hash)}
              >
                <Copy size={15} />
              </button>
            </>
          ) : (
            <button className="button" onClick={() => void checksum()} disabled={working}>
              {working ? (
                <>
                  <LoaderCircle size={16} />{' '}
                  {progress && percent(progress) != null ? `${percent(progress)}%` : 'Calculating…'}
                </>
              ) : (
                'Calculate SHA-256'
              )}
            </button>
          )}
          {error && <span role="alert">{error}</span>}
        </div>
      )}
      {hash && (
        <label className="field">
          Compare with expected SHA-256
          <input
            placeholder="Paste a checksum"
            spellCheck={false}
            onChange={(e) => setExpected(e.target.value)}
            value={expected}
          />
          {expected.trim() && (
            <span role="status">
              {expected.trim().toLowerCase() === hash
                ? 'Checksums match'
                : /^[a-f0-9]{64}$/i.test(expected.trim())
                  ? 'Checksums do not match'
                  : 'Enter 64 hexadecimal digits'}
            </span>
          )}
        </label>
      )}
    </Panel>
  );
}

export function FileDialogs() {
  const paste = useActions((s) => s.paste);
  const checking = useActions((s) => s.checking);
  const file = useActions((s) => s.properties);
  function cancel() {
    useActions.setState({ paste: null });
  }
  if (checking)
    return (
      <Panel
        title="Checking destination"
        close={cancelPasteCheck}
        actions={
          <button type="button" className="button" data-initial onClick={cancelPasteCheck}>
            Cancel
          </button>
        }
      >
        <p role="status">
          <span className="spinner" aria-hidden="true" /> Checking existing names in{' '}
          <strong>{asPath(checking)}</strong>.
        </p>
      </Panel>
    );
  if (paste)
    return (
      <Panel
        title="Files already exist"
        className={paste.details?.length ? 'has-comparison' : ''}
        close={cancel}
        actions={
          <>
            <button className="button button-quiet" onClick={cancel}>
              Cancel
            </button>
            <button className="button" onClick={() => void transfer(paste, 'skip')}>
              Skip
            </button>
            {!paste.folders && !paste.duplicates && (
              <button
                className="button button-danger"
                onClick={() => void transfer(paste, 'overwrite')}
              >
                Replace files
              </button>
            )}
            <button
              className="button button-primary"
              data-initial
              onClick={() => void transfer(paste, 'auto_rename')}
            >
              Keep both
            </button>
          </>
        }
      >
        <p>
          {paste.duplicates ? (
            'Several incoming items have the same name.'
          ) : (
            <>
              {paste.collisions} {paste.collisions === 1 ? 'name is' : 'names are'} already in use
              in <strong>{asPath(paste.dest)}</strong>.
            </>
          )}
        </p>
        {!!paste.details?.length && <ConflictTable rows={paste.details} />}
        <p>
          Keep both adds a number to each new name.{' '}
          {paste.duplicates
            ? 'Skip leaves colliding items in their original locations.'
            : paste.folders
              ? 'Folders, links, read-only and online-only items cannot be replaced.'
              : 'Replacing a file cannot be undone.'}
        </p>
      </Panel>
    );
  if (file && 'files' in file) return <SelectionProperties {...file} />;
  if (file) return <Properties key={asPath(file.uri)} file={file} />;
  return null;
}
