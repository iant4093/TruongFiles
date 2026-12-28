import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { Channel, invoke } from '@tauri-apps/api/core';
import { Files } from 'lucide-react';
import type { FileEntry } from '../../lib/files';
import { formatBytes, formatDateTime } from '../../lib/format';
import { describeError } from '../../lib/ipc';
import type { VfsUri } from '../../lib/vfsUri';
import { asPath, copyPaths, useActions } from '../../store/fileActions';
import { nextStorageId } from '../../store/storage';
import { Panel } from './Panel';

type Totals = { entries: number; folders: number; bytes: number; skipped: number };
function count(n: number, name: string) {
  return `${n.toLocaleString()} ${name}${n === 1 ? '' : 's'}`;
}
function details(bytes: number) {
  return `${formatBytes(bytes)} (${count(bytes, 'byte')})`;
}

export function FolderContents({
  folders,
  fileBytes,
  unknownSize,
}: {
  folders: FileEntry[];
  fileBytes: number;
  unknownSize: boolean;
}) {
  const available = useMemo(
    () =>
      folders.filter(
        (file) => !file.is_symlink && !file.online_only && file.uri.scheme !== 'archive',
      ),
    [folders],
  );
  const excluded = folders.length - available.length;
  const live = useRef<number | null>(null);
  const [progress, setProgress] = useState<Totals | null>(null);
  const [finished, setFinished] = useState<Totals | null>(null);
  const [error, setError] = useState('');
  const cancel = useCallback(() => {
    const request = live.current;
    if (request === null) return;
    live.current = null;
    void invoke('storage_cancel', { request }).catch(() => {});
  }, []);
  useEffect(() => cancel, [cancel]);

  async function measure() {
    if (live.current != null) return;
    setError('');
    setFinished(null);
    setProgress({ entries: 0, bytes: 0, folders: 0, skipped: 0 });
    const request = nextStorageId();
    live.current = request;
    const onProgress = new Channel<Totals>();
    onProgress.onmessage = (next) => {
      if (live.current === request) setProgress(next);
    };
    try {
      const totals = await invoke<Totals>('storage_measure', {
        folders: available.map((file) => file.uri),
        request,
        onProgress,
      });
      if (live.current === request) setFinished(totals);
    } catch (e) {
      if (live.current === request) setError(describeError(e));
    } finally {
      if (live.current === request) {
        live.current = null;
        setProgress(null);
      }
    }
  }
  if (!folders.length) return null;
  const incomplete = !!(unknownSize || excluded || finished?.skipped);
  return (
    <div className="measure-folders">
      {finished && (
        <dl className="facts" role="status">
          <dt>{incomplete ? 'Known size' : 'Total size'}</dt>
          <dd>{details(finished.bytes + fileBytes)}</dd>
          <dt>Inside</dt>
          <dd>
            {count(finished.entries - finished.folders, 'file')} ·{' '}
            {count(finished.folders, 'folder')}
          </dd>
        </dl>
      )}
      {!!excluded && (
        <p>
          {count(excluded, 'folder')} excluded. Links, online-only folders and archived folders are
          not scanned.
        </p>
      )}
      {!!finished?.skipped && (
        <p>{count(finished.skipped, 'item')} skipped. The total may be incomplete.</p>
      )}
      {progress ? (
        <div className="measure-actions">
          <span role="status">
            Counting… {count(progress.entries, 'item')} · {formatBytes(progress.bytes)}
          </span>
          <button
            type="button"
            className="button"
            onClick={() => {
              cancel();
              setProgress(null);
            }}
          >
            Stop
          </button>
        </div>
      ) : (
        !!available.length && (
          <div className="measure-actions">
            <button type="button" className="button" onClick={() => void measure()}>
              {finished ? 'Recalculate' : 'Count folder contents'}
            </button>
            <span>
              {available[0].uri.scheme === 'cloud'
                ? 'Lists cloud metadata only'
                : 'Includes hidden items'}
            </span>
          </div>
        )
      )}
      {error && <span role="alert">{error}</span>}
    </div>
  );
}

function summarize(files: FileEntry[]) {
  const folders: FileEntry[] = [];
  let bytes = 0;
  let missing = 0;
  let links = 0;
  let online = 0;
  let hidden = 0;
  let readonly = 0;
  let last: number | null = null;
  let largest: FileEntry | null = null;
  for (const file of files) {
    if (file.hidden) hidden++;
    if (file.is_symlink) links++;
    if (file.readonly) readonly++;
    if (file.online_only) online++;
    if (file.modified_ms != null && (last === null || last < file.modified_ms))
      last = file.modified_ms;
    if (file.is_dir) folders.push(file);
    else if (file.size === null || file.is_symlink) missing++;
    else {
      bytes += file.size;
      if (!largest || file.size > (largest.size ?? 0)) largest = file;
    }
  }
  return {
    folders,
    bytes,
    missing,
    last,
    largest,
    attributes: [
      hidden && `${hidden.toLocaleString()} hidden`,
      readonly && `${readonly.toLocaleString()} read-only`,
      online && `${online.toLocaleString()} online only`,
      links && count(links, 'link'),
    ]
      .filter(Boolean)
      .join(' · '),
  };
}

export function SelectionProperties({ files, folder }: { files: FileEntry[]; folder: VfsUri }) {
  const { folders, bytes, missing, last, largest, attributes } = useMemo(
    () => summarize(files),
    [files],
  );
  const close = () => useActions.setState({ properties: null, hashOnOpen: false });
  const fileCount = files.length - folders.length;
  return (
    <Panel
      title="Properties"
      close={close}
      actions={
        <>
          <button className="button" onClick={() => void copyPaths(files)}>
            Copy paths
          </button>
          <button className="button button-primary" data-initial onClick={close}>
            Close
          </button>
        </>
      }
    >
      <h3>
        <Files size={19} />
        {count(files.length, 'item')} selected
      </h3>
      <dl className="facts">
        <dt>Selection</dt>
        <dd>
          {count(fileCount, 'file')} · {count(folders.length, 'folder')}
        </dd>
        <dt>Location</dt>
        <dd>
          <bdi>{asPath(folder)}</bdi>
        </dd>
        {fileCount > 0 && (
          <>
            <dt>{missing ? 'Known files' : 'Files only'}</dt>
            <dd>
              {missing === fileCount ? 'Size unavailable' : details(bytes)}
              {missing > 0 && ` · ${count(missing, 'size')} unknown`}
            </dd>
          </>
        )}
        {largest && fileCount > 1 && (
          <>
            <dt>Largest file</dt>
            <dd>
              <bdi>{largest.name}</bdi> · {formatBytes(largest.size)}
            </dd>
          </>
        )}
        {last != null && (
          <>
            <dt>Last modified</dt>
            <dd>{formatDateTime(last)}</dd>
          </>
        )}
        {attributes && (
          <>
            <dt>Attributes</dt>
            <dd>{attributes}</dd>
          </>
        )}
      </dl>
      <FolderContents folders={folders} fileBytes={bytes} unknownSize={!!missing} />
    </Panel>
  );
}
