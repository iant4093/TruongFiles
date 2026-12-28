import { useState } from 'react';
import { Panel } from './Panel';
import {
  useEditors,
  useClosing,
  saveEditor,
  finishClosing,
  activateEditor,
} from '../../store/editorStore';
import { useWorkspace } from '../../store/panesStore';
export function UnsavedDialog() {
  const request = useClosing((s) => s.request);
  const all = useEditors((s) => s.tabs);
  const [working, setWorking] = useState(false);
  if (!request) return null;
  const tabs = all.filter((t) => request.ids.includes(t.id) && t.dirty);
  const cancel = () => useClosing.setState({ request: null });
  async function save() {
    setWorking(true);
    try {
      for (const tab of tabs) if (!(await saveEditor(tab.id))) return;
      await finishClosing(false);
    } finally {
      setWorking(false);
    }
  }
  const many = tabs.length > 1;
  const conflict = tabs.find((t) => t.external);
  function review() {
    if (!conflict || working) return;
    cancel();
    const workspace = useWorkspace.getState();
    if (conflict.side === 'right' && !workspace.split) workspace.toggleSplit();
    if (workspace.settings) workspace.patch({ settings: false });
    activateEditor(conflict.side, conflict.id);
  }
  return (
    <Panel
      title={many ? 'Save changes to these documents?' : 'Save changes before closing?'}
      busy={working}
      close={cancel}
      actions={
        <>
          <button
            className="button button-quiet"
            disabled={working}
            onClick={() => void finishClosing(true)}
          >
            Don’t save
          </button>
          <button className="button button-quiet" disabled={working} onClick={cancel}>
            Cancel
          </button>
          <button
            data-initial
            className="button button-primary"
            disabled={working}
            onClick={() => (conflict ? review() : void save())}
          >
            {working ? 'Saving…' : conflict ? 'Review changes' : many ? 'Save all' : 'Save'}
          </button>
        </>
      }
    >
      {tabs.map((tab) => (
        <strong key={tab.id} className="tw:truncate">
          {tab.name}
        </strong>
      ))}
      {conflict && (
        <span role="alert">“{conflict.name}” changed or moved. Review it before saving.</span>
      )}
      <p>Closing without saving discards your edits.</p>
    </Panel>
  );
}
