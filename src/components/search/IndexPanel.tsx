import { useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { FolderPlus, Pause, RefreshCw, Search, Settings2, X } from 'lucide-react';
import {
  useIndex,
  choosePath,
  dismissIndex,
  indexFolders,
  startIndex,
  identity,
  type Source,
} from '../../store/search';
import { address, folders, same, type VfsUri } from '../../lib/vfsUri';
import { useWorkspace } from '../../store/panesStore';
import { confirmAction } from '../../store/feedback';
import { describeError } from '../../lib/ipc';
import { Panel } from '../modals/Panel';

export function IndexPrompt() {
  const { ready, dismissed, sources } = useIndex();
  if (!ready || dismissed || sources.length) return null;
  return (
    <div className="index-prompt">
      <Search size={17} />
      <div>
        <strong>Find files with instant search</strong>
        <span>Choose which folders to index on this device.</span>
      </div>
      <button className="button" onClick={indexFolders}>
        Choose folders
      </button>
      <button className="icon-button" title="Dismiss" onClick={dismissIndex}>
        <X size={15} />
      </button>
    </div>
  );
}

export function IndexPanel() {
  const sources = useIndex((s) => s.sources);
  const places = useWorkspace((s) => s.places);
  const [pending, setPending] = useState<VfsUri[]>([]);
  const [editing, setEditing] = useState<Source | null>(null);
  const [ignore, setIgnore] = useState('');
  const [content, setContent] = useState(false);
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(false);
  const close = () => useIndex.setState({ dialog: false });
  function resetOptions() {
    setEditing(null);
    setPending([]);
    setIgnore('');
    setContent(false);
    setError('');
  }
  function toggle(uri: VfsUri) {
    if (pending.length === 1 && same(pending[0], uri)) {
      resetOptions();
      return;
    }
    setPending((old) =>
      old.some((u) => same(u, uri)) ? old.filter((u) => !same(u, uri)) : [...old, uri],
    );
  }
  const act = async (fn: () => Promise<unknown>) => {
    setBusy(true);
    setError('');
    try {
      await fn();
    } catch (e) {
      setError(describeError(e));
    } finally {
      setBusy(false);
    }
  };
  function edit(src: Source) {
    setError('');
    setEditing(src);
    setPending([src.uri]);
    setContent(src.content);
    setIgnore(src.ignore.join('\n'));
  }
  async function apply() {
    for (const uri of pending) {
      if (!editing && sources.some((source) => same(source.uri, uri))) {
        throw new Error('This folder is already indexed. Change its indexing options instead.');
      }
      await startIndex(
        uri,
        ignore
          .split('\n')
          .map((w) => w.trim())
          .filter(Boolean),
        uri.scheme === 'cloud' ? false : content,
        editing ?? undefined,
      );
      setPending((old) => old.filter((item) => !same(uri, item)));
    }
    resetOptions();
    dismissIndex();
  }
  return (
    <Panel
      title="Search folders"
      close={close}
      className="index-panel"
      busy={busy}
      actions={
        <>
          <button className="button button-quiet" disabled={busy} onClick={close}>
            Done
          </button>
          <button
            className="button button-primary"
            disabled={busy || !pending.length}
            onClick={() => void act(apply)}
          >
            {editing
              ? 'Save and rescan'
              : `Start indexing${pending.length ? ` (${pending.length})` : ''}`}
          </button>
        </>
      }
    >
      <p>
        TruongFiles keeps a searchable list of names, sizes and dates on this device. Removing an
        index leaves the original files alone.
      </p>
      {sources.length > 0 && (
        <div className="source-list">
          {sources.map((src) => (
            <div key={src.generation} className="source-row">
              <div>
                <strong title={src.label}>{src.label}</strong>
                <span>
                  {src.count.toLocaleString()} entries ·{' '}
                  {src.scanning
                    ? 'Indexing…'
                    : src.watching
                      ? 'Watching for changes'
                      : src.uri.scheme === 'cloud' && !src.error
                        ? 'Refreshes every 30 minutes'
                        : 'Saved'}
                  {src.content ? ' · Text included' : ''}
                </span>
                {src.error && <small className="warning">{src.error}</small>}
              </div>
              {(src.uri.scheme === 'local' || src.uri.scheme === 'cloud') && (
                <>
                  <button
                    className="icon-button"
                    title="Change indexing options"
                    aria-label={`Change indexing options for ${src.label}`}
                    disabled={busy || !!pending.length}
                    onClick={() => edit(src)}
                  >
                    <Settings2 size={15} />
                  </button>
                  <button
                    className="icon-button"
                    title={src.scanning ? 'Stop indexing' : 'Refresh index'}
                    aria-label={`${src.scanning ? 'Stop indexing' : 'Refresh index for'} ${src.label}`}
                    disabled={busy || editing?.id === src.id}
                    onClick={() =>
                      void act(() =>
                        src.scanning
                          ? invoke('index_cancel', identity(src))
                          : startIndex(src.uri, src.ignore, src.content, src),
                      )
                    }
                  >
                    {src.scanning ? <Pause size={15} /> : <RefreshCw size={15} />}
                  </button>
                </>
              )}
              <button
                className="icon-button"
                title="Remove index"
                aria-label={`Remove index for ${src.label}`}
                disabled={busy || editing?.id === src.id}
                onClick={async () => {
                  if (await confirmAction('Remove this search index?', 'Remove', src.label))
                    void act(() => invoke('index_remove', identity(src)));
                }}
              >
                <X size={15} />
              </button>
            </div>
          ))}
        </div>
      )}
      {!editing && (
        <>
          <div className="index-choices">
            {places.shortcuts.map(
              ({ id, uri }) =>
                uri.scheme === 'local' &&
                !sources.some((s) => same(uri, s.uri)) && (
                  <label key={id}>
                    <input
                      type="checkbox"
                      disabled={busy}
                      checked={pending.some((u) => same(u, uri))}
                      onChange={() => toggle(uri)}
                    />
                    {folders[id]}
                  </label>
                ),
            )}
          </div>
          <button
            className="button"
            disabled={busy}
            onClick={() =>
              void act(async () => {
                const uri = await choosePath();
                if (!uri) return;
                const current = sources.find((source) => same(source.uri, uri));
                if (current) {
                  if (pending.length)
                    throw new Error(
                      'This folder is already indexed. Finish the current selection before editing it.',
                    );
                  edit(current);
                } else if (!pending.some((item) => same(item, uri))) toggle(uri);
              })
            }
          >
            <FolderPlus size={16} /> Choose another folder
          </button>
        </>
      )}
      {pending.length > 0 && (
        <>
          {pending.map((uri) => (
            <div key={address(uri, places)} className="source-row">
              <span>{address(uri, places)}</span>
              {editing ? (
                <button className="button" disabled={busy} onClick={resetOptions}>
                  Cancel edits
                </button>
              ) : (
                <button
                  className="icon-button"
                  disabled={busy}
                  title="Remove selection"
                  onClick={() => toggle(uri)}
                >
                  <X size={14} />
                </button>
              )}
            </div>
          ))}
          <label className="field">
            Additional ignore patterns, one per line
            <textarea
              rows={3}
              disabled={busy}
              placeholder={'target\n*.tmp'}
              value={ignore}
              onChange={(e) => setIgnore(e.target.value)}
            />
          </label>
          <label>
            <input
              type="checkbox"
              disabled={busy || pending.some((uri) => uri.scheme === 'cloud')}
              checked={content}
              onChange={(e) => setContent(e.target.checked)}
            />
            Include text from supported files up to 128 KB
          </label>
          {content && (
            <p>
              Searchable text is stored in the local index. Leave this off for sensitive documents.
            </p>
          )}
        </>
      )}
      {error && <span role="alert">{error}</span>}
    </Panel>
  );
}
