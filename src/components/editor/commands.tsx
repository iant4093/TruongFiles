import { undo, redo, selectAll, undoDepth, redoDepth } from '@codemirror/commands';
import { openSearchPanel } from '@codemirror/search';
import type { EditorView } from '@codemirror/view';
import { Search, Undo2, Redo2, ClipboardPaste, Scissors, Copy, TextSelect } from 'lucide-react';
import { bindEditorMenu } from '../../lib/editorMenu';
import { copyText } from '../../lib/clipboard';
import { toast } from '../../store/feedback';

export function registerEditorMenu(view: EditorView) {
  return bindEditorMenu(view.dom, () => {
    const state = view.state;
    const range = state.selection.main;
    const unchanged = () =>
      view.dom.isConnected &&
      view.state.doc === state.doc &&
      view.state.selection.eq(state.selection);
    const copy = async (cut: boolean) => {
      if (!(await copyText(state.sliceDoc(range.from, range.to)))) {
        toast.error('Could not copy text.');
        return;
      }
      if (cut && unchanged()) view.dispatch(state.replaceSelection(''));
      view.focus();
    };
    return [
      {
        label: 'Undo',
        icon: <Undo2 size={14} />,
        disabled: !undoDepth(state),
        run: () => {
          undo(view);
          view.focus();
        },
      },
      {
        label: 'Redo',
        icon: <Redo2 size={14} />,
        disabled: !redoDepth(state),
        run: () => {
          redo(view);
          view.focus();
        },
      },
      { label: 'Cut', icon: <Scissors size={14} />, disabled: range.empty, run: () => copy(true) },
      { label: 'Copy', icon: <Copy size={14} />, disabled: range.empty, run: () => copy(false) },
      {
        label: 'Paste',
        icon: <ClipboardPaste size={14} />,
        run: async () => {
          const text = await navigator.clipboard.readText();
          if (text && unchanged()) view.dispatch(state.replaceSelection(text));
          view.focus();
        },
      },
      {
        label: 'Select all',
        icon: <TextSelect size={14} />,
        run: () => {
          selectAll(view);
          view.focus();
        },
      },
      {
        label: 'Find and replace',
        icon: <Search size={14} />,
        run: () => {
          openSearchPanel(view);
        },
      },
    ];
  });
}
