import { windowStyleNonce } from '../../lib/styleNonce';
import { useEffect, useRef } from 'react';
import { Compartment, EditorState } from '@codemirror/state';
import { EditorView, lineNumbers } from '@codemirror/view';
import { syntaxHighlighting } from '@codemirror/language';
import { oneDarkHighlightStyle } from '@codemirror/theme-one-dark';
import { languageFor } from '../../store/editorStore';
import { modes } from '../editor/modes';

export default function TextSnippet({
  text,
  name,
  truncated,
}: {
  text: string;
  name: string;
  truncated: boolean;
}) {
  const host = useRef<HTMLDivElement>(null);
  const mode = languageFor(name);
  useEffect(() => {
    if (!host.current) return;
    const syntax = new Compartment();
    let live = true;
    const view = new EditorView({
      parent: host.current,
      doc: text,
      extensions: [
        EditorView.cspNonce.of(windowStyleNonce()),
        EditorState.readOnly.of(true),
        EditorView.editable.of(false),
        EditorView.contentAttributes.of({ 'aria-label': 'Preview text', tabindex: '0' }),
        lineNumbers(),
        EditorView.lineWrapping,
        syntax.of([]),
        syntaxHighlighting(oneDarkHighlightStyle),
        EditorView.theme(
          {
            '&': { height: '100%' },
            '.cm-scroller': { overflow: 'auto' },
            '.cm-gutters': { backgroundColor: 'transparent', border: 'none' },
          },
          { dark: true },
        ),
      ],
    });
    void modes[mode]?.()
      .then((language) => {
        if (live) view.dispatch({ effects: syntax.reconfigure(language) });
      })
      .catch(() => {
        /* The original, unformatted text is still available. */
      });
    return () => {
      live = false;
      view.destroy();
    };
  }, [text, mode]);
  return (
    <>
      <div ref={host} className="preview-code" />
      <div className="preview-controls">
        {mode}
        {truncated && ' · First 64 KiB'}
      </div>
    </>
  );
}
