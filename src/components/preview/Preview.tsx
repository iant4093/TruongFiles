import { lazy, Suspense, useEffect, useState } from 'react';
import { convertFileSrc, invoke } from '@tauri-apps/api/core';
import {
  ArrowRightLeft,
  ChevronLeft,
  ChevronRight,
  CloudDownload,
  ExternalLink,
  FilePenLine,
  FolderOutput,
  Maximize2,
  Music,
  PanelRight,
  X,
} from 'lucide-react';
import { describeError } from '../../lib/ipc';
import { fileType, openDefault, type FileEntry } from '../../lib/files';
import { formatBytes, formatDateTime } from '../../lib/format';
import { formats } from '../../lib/media';
import {
  canEditText,
  canPreview,
  closePreview,
  openPreview,
  adjacent,
  previewId,
  stepPreview,
  togglePreviewPane,
  usePreview,
  type Viewing,
} from '../../store/preview';
import { extractSelected } from '../../store/archive';
import { readWithPassword, useArchiveAccess } from '../../store/archiveAccess';
import { downloadFiles } from '../../store/cloud';
import { editFile } from '../../store/editorStore';
import type { Side } from '../../store/panesStore';
import { useBrowser } from '../../store/browser';
import { convertTo } from '../../store/convert';
import { Panel } from '../modals/Panel';
import { Picture, Control } from './Picture';
import './preview.css';

const PdfPreview = lazy(() => import('./PdfPreview'));
const TextSnippet = lazy(() => import('./TextSnippet'));
type Payload = {
  kind: 'audio' | 'video' | 'image' | 'pdf' | 'text';
  token: string | null;
  length: number;
  raw: boolean;
  text: string | null;
  truncated: boolean;
};
const identity = (file: FileEntry) => JSON.stringify([file.uri, file.modified_ms, file.size]);
function Loading() {
  return (
    <div role="status" className="preview-message">
      Opening preview…
    </div>
  );
}
function Content({ data, name, modal }: { data: Payload; name: string; modal: boolean }) {
  const [failed, setFailed] = useState(false);
  if (data.kind === 'text')
    return <TextSnippet text={data.text ?? ''} name={name} truncated={data.truncated} />;
  if (!data.token) return null;
  if (data.kind === 'pdf')
    return <PdfPreview length={data.length} token={data.token} modal={modal} />;
  const url = convertFileSrc(data.token, 'tfmedia');
  if (data.kind === 'image')
    return (
      <>
        {data.raw && <span className="raw-preview-label">Embedded JPEG</span>}
        <Picture name={name} url={url} modal={modal} />
      </>
    );
  if (failed)
    return (
      <p className="preview-message">
        This format can’t play here. Open it in another app or convert a local copy.
      </p>
    );
  return data.kind === 'video' ? (
    <video
      className="preview-video"
      aria-label={name}
      controls
      playsInline
      preload="metadata"
      src={url}
      onError={() => setFailed(true)}
    />
  ) : (
    <div className="preview-audio">
      <Music size={55} strokeWidth={1.2} />
      <audio
        aria-label={name}
        controls
        preload="metadata"
        src={url}
        onError={() => setFailed(true)}
      />
    </div>
  );
}
function Viewer({ file, modal, side }: { file: FileEntry; modal: boolean; side: Side }) {
  const [uri] = useState(file.uri);
  const [data, setData] = useState<Payload | null>(null);
  const [error, setError] = useState('');
  // Explicitly open virtual content. A docked view should never trigger a
  // download or extract a large archive on a passing keyboard selection.
  const explicit = !modal && (file.uri.scheme !== 'local' || file.uri.path.startsWith('\\\\'));
  useEffect(() => {
    if (explicit) return;
    let ended = false;
    const controller = new AbortController();
    const request = previewId();
    let started = false;
    const release = () => {
      if (!started) return;
      started = false;
      void invoke('preview_cancel', { request }).catch(() => {});
    };
    const start = () => {
      void readWithPassword(
        uri,
        (password) => {
          started = true;
          return invoke<Payload>('preview_extract', { request, uri, password });
        },
        controller.signal,
      )
        .then((result) => {
          if (ended) release();
          else if (result) setData(result);
          else closePreview();
        })
        .catch((err) => {
          if (!ended) setError(describeError(err));
        });
    };
    if (modal) start();
    const delay = modal ? null : setTimeout(start, 110);
    return () => {
      ended = true;
      controller.abort();
      if (delay !== null) clearTimeout(delay);
      release();
    };
  }, [uri, modal, explicit]);
  return (
    <div className="preview-stage">
      {explicit ? (
        <div className="preview-message">
          <button className="button" onClick={() => openPreview(side, file)}>
            Open preview
          </button>
        </div>
      ) : error ? (
        <div className="preview-message" role="alert">
          {error}
        </div>
      ) : data ? (
        <Suspense fallback={<Loading />}>
          <Content data={data} name={file.name} modal={modal} />
        </Suspense>
      ) : (
        <Loading />
      )}
    </div>
  );
}
function Details({ file }: { file: FileEntry }) {
  return (
    <div className="preview-info">
      <span>{fileType(file)}</span>
      {file.size != null && <span>{formatBytes(file.size)}</span>}
      {file.modified_ms != null && <span>{formatDateTime(file.modified_ms)}</span>}
    </div>
  );
}
function OpenFile({ file }: { file: FileEntry }) {
  if (file.uri.scheme === 'cloud')
    return (
      <button
        className="button button-quiet"
        onClick={() => {
          closePreview();
          void downloadFiles([file.uri]);
        }}
      >
        <CloudDownload size={15} />
        Download…
      </button>
    );
  if (file.uri.scheme === 'archive')
    return (
      <button
        className="button button-quiet"
        onClick={() => {
          closePreview();
          extractSelected([file]);
        }}
      >
        <FolderOutput size={15} />
        Extract…
      </button>
    );
  return (
    <button
      className="button button-quiet"
      onClick={() => {
        closePreview();
        void openDefault(file.uri, file.name);
      }}
    >
      <ExternalLink size={15} />
      Open
    </button>
  );
}
export function PreviewOverlay({ viewing }: { viewing: Viewing }) {
  const { file, side, folder } = viewing;
  const table = useBrowser((s) => s[side]);
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.isComposing || e.defaultPrevented || useArchiveAccess.getState().challenge) return;
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'w') {
        e.preventDefault();
        closePreview();
        return;
      }
      if (e.target instanceof Element && e.target.closest('input,select,textarea,video,audio'))
        return;
      if (e.altKey || e.ctrlKey || e.metaKey) return;
      if (e.key === ' ' && !(e.target instanceof HTMLButtonElement)) {
        e.preventDefault();
        if (!e.repeat) closePreview();
      } else if (e.key === 'ArrowLeft' || e.key === 'ArrowRight') {
        e.preventDefault();
        stepPreview(e.key === 'ArrowLeft' ? -1 : 1);
      }
    };
    document.addEventListener('keydown', onKey);
    return () => document.removeEventListener('keydown', onKey);
  }, []);
  return (
    <Panel
      className="quick-preview"
      title={file.name}
      close={closePreview}
      actions={
        <>
          <Control
            label="Previous file"
            disabled={adjacent(viewing, table, -1) === null}
            onClick={() => stepPreview(-1)}
          >
            <ChevronLeft size={17} />
          </Control>
          <Control
            label="Next file"
            disabled={adjacent(viewing, table, 1) === null}
            onClick={() => stepPreview(1)}
          >
            <ChevronRight size={17} />
          </Control>
          <Details file={file} />
          {folder && formats([file]).length > 0 && (
            <button
              className="button button-quiet"
              onClick={() => {
                closePreview();
                convertTo([file], folder);
              }}
            >
              <ArrowRightLeft size={15} />
              Convert…
            </button>
          )}
          {canEditText(file) && (
            <Control
              label="Edit in Scratch Editor"
              onClick={() => {
                closePreview();
                void editFile(side, file.uri);
              }}
            >
              <FilePenLine size={16} />
            </Control>
          )}
          <OpenFile file={file} />
        </>
      }
    >
      <Viewer key={identity(file)} file={file} modal side={side} />
    </Panel>
  );
}
export function PreviewPane({ side, file }: { side: Side; file?: FileEntry }) {
  const overlay = usePreview((s) => !!s.current);
  const enabled = file && canPreview(file);
  return (
    <aside className="preview-dock" aria-label="Preview pane">
      <header>
        <span title={file?.name}>{file?.name || 'Preview'}</span>
        {enabled && (
          <Control label="Expand preview" onClick={() => openPreview(side, file)}>
            <Maximize2 size={14} />
          </Control>
        )}
        <Control label="Close preview pane" onClick={() => togglePreviewPane(side)}>
          <X size={15} />
        </Control>
      </header>
      {enabled ? (
        !overlay && <Viewer key={identity(file)} file={file} modal={false} side={side} />
      ) : (
        <div className="preview-message">
          <PanelRight size={28} strokeWidth={1.25} />
          {file?.online_only ? 'Download this file to preview it.' : 'Select a file to preview.'}
        </div>
      )}
      {file && <Details file={file} />}
    </aside>
  );
}
