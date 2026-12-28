import { afterEach, expect, it } from 'vitest';
import { cleanup, render } from '@testing-library/react';
import { terminalDocument, windowStyleNonce } from '../src/lib/styleNonce';
import { scratch, useEditors } from '../src/store/editorStore';

afterEach(() => {
  cleanup();
  document.getElementById('window-style')?.remove();
  useEditors.setState(useEditors.getInitialState(), true);
});
function productionWindow() {
  const marker = document.createElement('style');
  marker.id = 'window-style';
  marker.nonce = 'test-style-value';
  document.head.append(marker);
  return marker;
}
it('gives CodeMirror the per-window style nonce before its first stylesheet is mounted', async () => {
  const marker = productionWindow();
  const { default: Editor } = await import('../src/components/editor/Editor');
  const tab = scratch('left');
  const { container, rerender } = render(<Editor tab={tab} />);
  expect(container.querySelector('.cm-editor')).toBeTruthy();
  const style = () =>
    Array.from(document.head.querySelectorAll('style')).find((s) =>
      s.textContent?.includes('.cm-content'),
    );
  expect(style()?.nonce).toBe(marker.nonce);
  rerender(<Editor tab={{ ...tab, compare: { name: 'Compare', content: 'Other' } }} />);
  expect(container.querySelectorAll('.cm-mergeView .cm-content')).toHaveLength(2);
  expect(style()?.nonce).toBe(marker.nonce);
});
it('limits terminal style handling to the renderer and its owner document', () => {
  expect(terminalDocument()).toBe(document);
  const marker = productionWindow();
  const local = terminalDocument();
  expect(local).toBeInstanceOf(Document);
  expect(local.querySelector('body')).toBe(document.body);
  expect(local.createElement('style').nonce).toBe(marker.nonce);
  expect(local.createElement('span').nonce).toBe('');
  expect(document.createElement('style').nonce).toBe('');
  const other = document.implementation.createHTMLDocument('Other');
  expect(windowStyleNonce(other)).toBe('');
  expect(terminalDocument(other)).toBe(other);
});
