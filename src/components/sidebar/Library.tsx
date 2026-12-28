import { useEditors } from '../../store/editorStore';
import { useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { ChevronDown, ChevronRight, Folder, HardDrive, PanelsTopLeft, Plus, X } from 'lucide-react';
import { current, paneAt, restore, snapshot, useWorkspace } from '../../store/panesStore';
import { useLibrary, editLibrary, saveLibrary } from '../../store/library';
import { address, locationName, same, type VfsUri } from '../../lib/vfsUri';
import { describeError } from '../../lib/ipc';
import { localLike } from '../../store/fileActions';
import { confirmAction } from '../../store/feedback';
import { Panel } from '../modals/Panel';
import { Fold } from '../browser/Locations';

export function Branch({
  uri,
  label,
  drive = false,
  depth = 0,
}: {
  uri: VfsUri;
  label?: string;
  drive?: boolean;
  depth?: number;
}) {
  const s = useWorkspace();
  const path = address(uri, s.places);
  const name = label ?? locationName(uri, s.places);
  const active = same(current(paneAt(s, s.focused)).uri, uri) && !s.settings;
  const [expanded, setExpanded] = useState(false);
  const [children, setChildren] = useState<VfsUri[] | null>(null);
  const [error, setError] = useState('');
  const Icon = drive ? HardDrive : Folder;
  const Arrow = expanded ? ChevronDown : ChevronRight;
  function toggle() {
    setExpanded(!expanded);
    if (expanded) return;
    setError('');
    void invoke<VfsUri[]>('folder_children', { uri })
      .then((rows) =>
        setChildren(
          rows.sort((a, b) =>
            locationName(a, s.places).localeCompare(locationName(b, s.places), undefined, {
              numeric: true,
            }),
          ),
        ),
      )
      .catch((e) => setError(describeError(e)));
  }
  const canExpand = (localLike(uri) || uri.scheme === 'cloud') && depth < 32;
  return (
    <>
      <div
        className="tree-line"
        style={{ paddingLeft: Math.min(60, depth * 13) + 'px' }}
        data-location={path}
      >
        {canExpand && (
          <button
            className="icon-button"
            title={expanded ? 'Collapse' : 'Expand'}
            aria-label={`${expanded ? 'Collapse' : 'Expand'} ${name}`}
            aria-expanded={expanded}
            onClick={toggle}
          >
            <Arrow size={13} />
          </button>
        )}
        <button
          type="button"
          className={`nav-item${active ? ' is-active' : ''}`}
          title={path}
          aria-current={active ? 'page' : undefined}
          onClick={(e) =>
            e.ctrlKey || e.metaKey ? s.open(s.focused, uri) : s.navigate(s.focused, uri)
          }
          onAuxClick={(e) => {
            if (e.button === 1) s.open(s.focused, uri);
          }}
        >
          <Icon size={15} />
          <span>{name}</span>
        </button>
      </div>
      {expanded &&
        (error ? (
          <span className="tree-hint" title={error}>
            Can’t read this folder
          </span>
        ) : !children ? (
          <span className="tree-hint">Loading…</span>
        ) : children.length === 0 ? (
          <span className="tree-hint">No subfolders</span>
        ) : (
          <>
            {children.slice(0, 512).map((child) => (
              <Branch key={address(child, s.places)} uri={child} depth={depth + 1} />
            ))}
            {children.length > 512 && (
              <button className="button button-quiet" onClick={() => s.navigate(s.focused, uri)}>
                See all folders
              </button>
            )}
          </>
        ))}
    </>
  );
}

export function SavedWorkspaces() {
  const s = useWorkspace();
  const saved = useLibrary((state) => state.workspaces);
  return (
    <>
      <div className="saved-heading">
        <Fold id="workspaces" title="Workspaces" />
        <button
          type="button"
          className="icon-button"
          title="Save workspace"
          aria-label="Save workspace"
          onClick={() => useLibrary.setState({ dialog: 'save' })}
        >
          <Plus size={14} />
        </button>
      </div>
      {!s.folded.includes('workspaces') &&
        (saved.length ? (
          saved.map((item) => (
            <div key={item.id} className="saved-layout">
              <button
                className="nav-item"
                title={item.name}
                onClick={() => {
                  const layout = restore(item.layout, s.places);
                  // Keep unsaved buffers open while bringing the saved file tabs forward.
                  useEditors.setState({ left: null, right: null });
                  useWorkspace.setState({
                    ...layout,
                    settings: false,
                    closed: [],
                    recent: s.recent,
                  });
                }}
              >
                <PanelsTopLeft size={15} />
                <span>{item.name}</span>
              </button>
              <button
                className="icon-button"
                title="Remove workspace"
                aria-label={`Remove ${item.name}`}
                onClick={async () => {
                  if (
                    await confirmAction(
                      `Remove “${item.name}”?`,
                      'Remove',
                      'Your files and current tabs won’t be changed.',
                    )
                  )
                    void editLibrary({ kind: 'forget', id: item.id });
                }}
              >
                <X size={13} />
              </button>
            </div>
          ))
        ) : (
          <button
            className="button button-quiet save-empty"
            onClick={() => useLibrary.setState({ dialog: 'save' })}
          >
            Save current tabs
          </button>
        ))}
    </>
  );
}
export function LibraryDialog() {
  const editing = useLibrary((s) => s.dialog);
  const [name, setName] = useState(editing && editing !== 'save' ? editing.label : '');
  const [error, setError] = useState('');
  if (!editing) return null;
  const close = () => useLibrary.setState({ dialog: null });
  const submit = async () => {
    if (!name.trim()) return;
    try {
      await saveLibrary(
        editing === 'save'
          ? { kind: 'save', name, layout: snapshot({ ...useWorkspace.getState(), recent: [] }) }
          : { kind: 'label', id: editing.id, label: name },
      );
      close();
    } catch (e) {
      setError(describeError(e));
    }
  };
  return (
    <Panel
      title={editing === 'save' ? 'Save workspace' : 'Rename favorite'}
      close={close}
      actions={
        <>
          <button className="button button-quiet" onClick={close}>
            Cancel
          </button>
          <button
            className="button button-primary"
            disabled={!name.trim()}
            onClick={() => void submit()}
          >
            Save
          </button>
        </>
      }
    >
      {editing === 'save' && (
        <p>Save the current tabs, split view, preview panes and pane widths for later.</p>
      )}
      <input
        data-initial
        value={name}
        aria-label="Name"
        placeholder="Name"
        onKeyDown={(e) => {
          if (e.key === 'Enter') void submit();
        }}
        onChange={(e) => setName(e.target.value)}
      />
      {error && <span role="alert">{error}</span>}
    </Panel>
  );
}
