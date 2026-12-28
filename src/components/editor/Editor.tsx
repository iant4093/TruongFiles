import { windowStyleNonce } from '../../lib/styleNonce';
import { useWorkspace } from '../../store/panesStore';
import { registerEditorMenu } from './commands';
import { formatJson } from '../../lib/formatJson';
import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { Compartment, EditorState, StateEffect } from '@codemirror/state';
import { modes } from './modes';
import {
  EditorView,
  drawSelection,
  dropCursor,
  highlightActiveLine,
  highlightActiveLineGutter,
  keymap,
  lineNumbers,
  rectangularSelection,
} from '@codemirror/view';
import {
  bracketMatching,
  foldGutter,
  foldKeymap,
  indentOnInput,
  syntaxHighlighting,
} from '@codemirror/language';
import { defaultKeymap, history, historyKeymap, indentWithTab } from '@codemirror/commands';
import {
  openSearchPanel,
  search,
  searchKeymap,
  highlightSelectionMatches,
} from '@codemirror/search';
import { closeBrackets, closeBracketsKeymap } from '@codemirror/autocomplete';
import { oneDarkHighlightStyle } from '@codemirror/theme-one-dark';
import { MergeView } from '@codemirror/merge';
import {
  Braces,
  Columns2,
  FolderOpen,
  RefreshCw,
  Save,
  SaveAll,
  Search,
  WrapText,
  X,
} from 'lucide-react';
import {
  type BufferTab,
  compareFile,
  editFile,
  isDirty,
  patchEditor,
  reloadEditor,
  saveEditor,
  useEditors,
} from '../../store/editorStore';
import { choosePath } from '../../store/search';
import { toast } from '../../store/feedback';
import { describeError } from '../../lib/ipc';
import { modifier } from '../../lib/vfsUri';
import './editor.css';

const mode = new Compartment(),
  wrapping = new Compartment();
const shared = [
  EditorView.cspNonce.of(windowStyleNonce()),
  lineNumbers(),
  drawSelection(),
  bracketMatching(),
  syntaxHighlighting(oneDarkHighlightStyle),
  EditorView.theme(
    {
      '&': { height: '100%' },
      '.cm-scroller': { overflow: 'auto' },
      '.cm-content': { caretColor: 'var(--text-primary)' },
    },
    { dark: true },
  ),
];
const formats = {
  utf8: 'UTF-8',
  utf8_bom: 'UTF-8 BOM',
  utf16_le: 'UTF-16 LE',
  utf16_be: 'UTF-16 BE',
};
export default function Editor({ tab }: { tab: BufferTab }) {
  const { id, model, compare, language, wrap } = tab;
  const busy = tab.saving || tab.reloading;
  const parent = useRef<HTMLDivElement>(null);
  const edit = useRef<EditorView | null>(null);
  const [position, setPosition] = useState('');
  useLayoutEffect(() => {
    if (!parent.current) return;
    if (compare) {
      const instance = new MergeView({
        parent: parent.current,
        a: {
          doc: model.state?.doc ?? model.initial,
          extensions: [
            ...shared,
            EditorView.lineWrapping,
            EditorState.readOnly.of(true),
            EditorView.editable.of(false),
          ],
        },
        b: {
          doc: compare.content,
          extensions: [
            ...shared,
            EditorView.lineWrapping,
            EditorState.readOnly.of(true),
            EditorView.editable.of(false),
          ],
        },
        gutter: true,
        highlightChanges: true,
        collapseUnchanged: { margin: 4, minSize: 12 },
        diffConfig: { scanLimit: 500, timeout: 250 },
      });
      return () => instance.destroy();
    }
    const status = (state: EditorState) => {
      const { head, from, to } = state.selection.main;
      const line = state.doc.lineAt(head);
      setPosition(
        `Ln ${line.number}, Col ${head - line.from + 1}${from === to ? '' : ' · ' + (to - from) + ' selected'}`,
      );
    };
    const extensions = [
      ...shared,
      highlightActiveLine(),
      highlightActiveLineGutter(),
      rectangularSelection(),
      history(),
      foldGutter(),
      dropCursor(),
      indentOnInput(),
      closeBrackets(),
      search({ top: true }),
      highlightSelectionMatches(),
      keymap.of([
        ...searchKeymap,
        ...closeBracketsKeymap,
        ...defaultKeymap,
        ...historyKeymap,
        ...foldKeymap,
        indentWithTab,
      ]),
      EditorView.contentAttributes.of({ 'aria-label': 'Scratch editor', spellcheck: 'false' }),
      mode.of([]),
      wrapping.of([]),
      EditorView.updateListener.of((update) => {
        model.state = update.state;
        if (update.docChanged) {
          const latest = useEditors.getState().tabs.find((t) => t.id === id);
          if (latest) {
            const dirty = isDirty(latest);
            if (dirty !== latest.dirty) patchEditor(id, { dirty });
          }
        }
        if (update.docChanged || update.selectionSet) status(update.state);
      }),
    ];
    const state = model.state
      ? model.state.update({ effects: StateEffect.reconfigure.of(extensions) }).state
      : EditorState.create({ doc: model.initial, extensions });
    model.state = state;
    model.initial = '';
    model.baseline ??= state.doc;
    const view = new EditorView({ state, parent: parent.current });
    edit.current = view;
    const unbind = registerEditorMenu(view);
    view.scrollDOM.scrollTop = model.scroll;
    // A lazy editor can mount after a keyboard tab switch, pane change or confirmation.
    // Don't take focus from the tab strip, a dialog or the other pane in that case.
    if (
      useWorkspace.getState().focused === tab.side &&
      !document.activeElement?.closest('.tab-main:focus-visible') &&
      !document.querySelector('[role="dialog"],[role="alertdialog"],[role="menu"]')
    )
      view.focus();
    status(state);
    return () => {
      unbind();
      edit.current = null;
      model.scroll = view.scrollDOM.scrollTop;
      model.state = view.state;
      view.destroy();
    };
  }, [id, model, compare, tab.side]);
  useEffect(() => {
    const view = edit.current;
    if (!view) return;
    let cancelled = false;
    void (modes[language] ?? modes['Plain text'])()
      .then((syntax) => {
        if (!cancelled) view.dispatch({ effects: mode.reconfigure(syntax) });
      })
      .catch((e) => {
        if (!cancelled) toast.error(describeError(e));
      });
    return () => {
      cancelled = true;
    };
  }, [id, model, language, compare]);
  useEffect(() => {
    edit.current?.dispatch({ effects: wrapping.reconfigure(wrap ? EditorView.lineWrapping : []) });
  }, [id, model, wrap, compare]);
  const open = async () => {
    try {
      const file = await choosePath(false);
      if (file) await editFile(tab.side, file);
    } catch (e) {
      toast.error(describeError(e));
    }
  };
  const formatter = useRef<Worker | null>(null);
  useEffect(
    () => () => {
      formatter.current?.terminate();
    },
    [id, model, compare],
  );
  const format = () => {
    const view = edit.current;
    if (!view) return;
    try {
      const doc = view.state.doc;
      function apply(value: string) {
        if (!view || edit.current !== view) return;
        if (view.state.doc !== doc) {
          toast.info('Document changed during formatting. Try again.');
          return;
        }
        view.dispatch({ changes: { from: 0, to: doc.length, insert: value } });
        view.focus();
      }
      if (doc.length < 262144 || typeof Worker === 'undefined') {
        apply(formatJson(doc.toString()));
        return;
      }
      formatter.current?.terminate();
      const worker = new Worker(new URL('./format.worker.ts', import.meta.url), { type: 'module' });
      formatter.current = worker;
      worker.onmessage = ({ data }) => {
        worker.terminate();
        if (data.error) toast.error(data.error, 'Invalid JSON');
        else apply(data.text);
      };
      worker.onerror = () => {
        worker.terminate();
        toast.error('Formatting could not finish.');
      };
      worker.postMessage(doc.toString());
    } catch (e) {
      toast.error(describeError(e), 'Invalid JSON');
    }
  };
  const change = (patch: Partial<BufferTab>) =>
    patchEditor(id, { ...patch, dirty: isDirty({ ...tab, ...patch }) });
  return (
    <div className="editor-area">
      {compare ? (
        <div className="editor-controls compare-titles">
          <strong title={tab.name}>{tab.name} · current</strong>
          <strong title={compare.name}>{compare.name}</strong>
          <button
            className="icon-button"
            title="Exit comparison"
            aria-label="Exit comparison"
            onClick={() => patchEditor(id, { compare: null })}
          >
            <X size={16} />
          </button>
        </div>
      ) : (
        <div className="editor-controls" role="toolbar" aria-label="Editor actions">
          <button
            className="icon-button"
            aria-label="Open text file"
            title="Open text file"
            onClick={() => void open()}
          >
            <FolderOpen size={15} />
          </button>
          <button
            className="icon-button"
            title={`Save (${modifier}S)`}
            aria-label="Save"
            disabled={busy}
            onClick={() => void saveEditor(id)}
          >
            <Save size={15} />
          </button>
          <button
            className="icon-button"
            title="Save as…"
            aria-label="Save as"
            disabled={busy}
            onClick={() => void saveEditor(id, true)}
          >
            <SaveAll size={15} />
          </button>
          {tab.uri && !tab.external && (
            <button
              className="icon-button"
              aria-label="Reload file"
              title="Reload file"
              disabled={busy}
              onClick={() => void reloadEditor(id)}
            >
              <RefreshCw size={15} />
            </button>
          )}
          <span className="status-divider" />
          <button
            className="icon-button"
            title="Find and replace"
            aria-label="Find and replace"
            onClick={() => {
              if (edit.current) openSearchPanel(edit.current);
            }}
          >
            <Search size={15} />
          </button>
          <button
            className="icon-button"
            title="Word wrap"
            aria-label="Word wrap"
            aria-pressed={wrap}
            onClick={() => patchEditor(id, { wrap: !wrap })}
          >
            <WrapText size={15} />
          </button>
          <button
            className="icon-button"
            title="Format JSON"
            aria-label="Format JSON"
            onClick={format}
          >
            <Braces size={15} />
          </button>
          <button
            className="button button-quiet"
            title="Compare with file…"
            aria-label="Compare with file"
            onClick={() => void compareFile(tab)}
          >
            <Columns2 size={15} />
            <span>Compare</span>
          </button>
          <select
            aria-label="Language mode"
            value={language}
            onChange={(e) => patchEditor(id, { language: e.target.value })}
          >
            {Object.keys(modes).map((k) => (
              <option key={k}>{k}</option>
            ))}
          </select>
        </div>
      )}
      {tab.external && tab.uri && (
        <div className="editor-conflict">
          <span role="alert">
            The saved file changed or was moved. Your edits are still in this tab.
          </span>
          <div>
            {!compare && (
              <button
                className="button"
                disabled={busy}
                onClick={() => void compareFile(tab, tab.uri!)}
              >
                Compare saved file
              </button>
            )}
            <button className="button" disabled={busy} onClick={() => void saveEditor(id, true)}>
              Save a copy…
            </button>
            <button
              className="button button-quiet"
              disabled={busy}
              onClick={() => void reloadEditor(id)}
            >
              Reload…
            </button>
          </div>
        </div>
      )}
      <div className={compare ? 'editor-content is-comparing' : 'editor-content'} ref={parent} />
      <div className="editor-status">
        <span>{compare ? 'Read-only comparison' : position}</span>
        <span>
          {tab.reloading
            ? 'Reloading…'
            : tab.saving
              ? 'Saving…'
              : tab.dirty
                ? 'Modified'
                : tab.mixed
                  ? 'Mixed line endings'
                  : ''}
        </span>
        <select
          aria-label="Encoding"
          disabled={!!compare}
          value={tab.encoding}
          onChange={(e) => change({ encoding: e.target.value as BufferTab['encoding'] })}
        >
          {Object.entries(formats).map(([k, label]) => (
            <option value={k} key={k}>
              {label}
            </option>
          ))}
        </select>
        <select
          aria-label="Line endings"
          disabled={!!compare}
          value={tab.eol}
          onChange={(e) => change({ eol: e.target.value as BufferTab['eol'] })}
        >
          <option value="lf">LF</option>
          <option value="crlf">CRLF</option>
          <option value="cr">CR</option>
        </select>
      </div>
    </div>
  );
}
