import { compareFile, compareSelection, reloadEditor } from '../src/store/editorStore';
import { useFeedback } from '../src/store/feedback';
import { closeFileTab, activateEditor } from '../src/store/editorStore';
import { editorMenu } from '../src/lib/editorMenu';
import { formatJson } from '../src/lib/formatJson';
import { closeEditor, patchEditor, useClosing } from '../src/store/editorStore';
import { UnsavedDialog } from '../src/components/modals/UnsavedDialog';
import { afterEach, expect, it } from 'vitest';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { EditorView } from '@codemirror/view';
import { mockCommands, resetTauriMock } from './tauriMock';
import { currentEditor, editFile, scratch, saveEditor, useEditors } from '../src/store/editorStore';
import { useWorkspace } from '../src/store/panesStore';
import { useShortcuts } from '../src/lib/shortcuts';
import Editor from '../src/components/editor/Editor';

const file = { scheme: 'local', path: 'C:\\fixture\\example.json' } as const;
const doc = {
  content: '{"hello":"there"}',
  encoding: 'utf8',
  eol: 'lf',
  mixed: false,
  size: 17,
  version: 'initial',
};
afterEach(async () => {
  await resetTauriMock();
  useClosing.setState({ request: null });
  useFeedback.setState(useFeedback.getInitialState(), true);
  useEditors.setState(useEditors.getInitialState(), true);
  useWorkspace.setState(useWorkspace.getInitialState(), true);
});
function Host() {
  const tab = useEditors((s) => currentEditor('left', s));
  useShortcuts();
  return tab ? <Editor tab={tab} /> : null;
}
it('loads a CodeMirror document, formats JSON, changes EOL and saves the expected revision', async () => {
  const calls = mockCommands({
    editor_read: () => doc,
    editor_write: () => ({ size: 25, version: 'saved' }),
  });
  await editFile('left', file);
  render(<Host />);
  expect((screen.getByLabelText('Language mode') as HTMLSelectElement).value).toBe('JSON');
  fireEvent.click(screen.getByLabelText('Format JSON'));
  fireEvent.change(screen.getByLabelText('Line endings'), { target: { value: 'crlf' } });
  expect(currentEditor('left')?.dirty).toBe(true);
  fireEvent.keyDown(screen.getByLabelText('Scratch editor'), { key: 's', ctrlKey: true });
  await waitFor(() => expect(currentEditor('left')?.dirty).toBe(false));
  expect(calls).toContainEqual([
    'editor_write',
    {
      request: {
        uri: file,
        content: '{\n  "hello": "there"\n}',
        eol: 'crlf',
        encoding: 'utf8',
        version: 'initial',
      },
    },
  ]);
  expect(currentEditor('left')?.version).toBe('saved');
});
it('keeps later edits dirty while a save completes, supports regex and a read-only comparison', async () => {
  let done: (result: unknown) => void = () => {};
  const wait = new Promise((resolve) => {
    done = resolve;
  });
  mockCommands({ editor_read: () => doc, editor_write: () => wait, select_path: () => file });
  await editFile('left', file);
  render(<Host />);
  const view = EditorView.findFromDOM(screen.getByLabelText('Scratch editor'))!;
  act(() => {
    view.dispatch({ changes: { from: 0, insert: 'before' } });
  });
  let saving: Promise<boolean>;
  act(() => {
    saving = saveEditor(currentEditor('left')!.id);
  });
  act(() => {
    view.dispatch({ changes: { from: 0, insert: 'after' } });
  });
  await act(async () => {
    done({ size: 26, version: 'b' });
    await saving;
  });
  expect(currentEditor('left')?.dirty).toBe(true);
  fireEvent.click(screen.getByLabelText('Find and replace'));
  const regex = screen.getByRole('checkbox', { name: 'regexp' }) as HTMLInputElement;
  fireEvent.click(regex);
  expect(regex.checked).toBe(true);
  fireEvent.click(screen.getByLabelText('Compare with file'));
  await screen.findByLabelText('Exit comparison');
  expect(
    document.querySelectorAll('.cm-mergeView .cm-content[contenteditable="false"]'),
  ).toHaveLength(2);
  fireEvent.click(screen.getByLabelText('Exit comparison'));
  expect(currentEditor('left')?.model.state?.doc.toString()).toBe('afterbefore' + doc.content);
});
it('does not turn a cancelled save-as into a write', async () => {
  const calls = mockCommands({ editor_save_as: () => null });
  const tab = scratch('left');
  expect(await saveEditor(tab.id)).toBe(false);
  expect(calls.some(([cmd]) => cmd === 'editor_write')).toBe(false);
  expect(currentEditor('left')?.saving).toBe(false);
});

it('offers save, discard and cancel without closing on a cancelled Save As dialog', async () => {
  const calls = mockCommands({ editor_save_as: () => null });
  const tab = scratch('left');
  patchEditor(tab.id, { dirty: true });
  closeEditor(tab.id);
  render(<UnsavedDialog />);
  fireEvent.click(screen.getByText('Save'));
  await waitFor(() => expect(calls.some(([cmd]) => cmd === 'editor_save_as')).toBe(true));
  await screen.findByRole('button', { name: 'Save' });
  expect(currentEditor('left')?.dirty).toBe(true);
  fireEvent.click(screen.getByText('Cancel'));
  expect(screen.queryByRole('dialog')).toBeNull();
  expect(currentEditor('left')?.dirty).toBe(true);
  act(() => closeEditor(tab.id));
  fireEvent.click(screen.getByText('Don’t save'));
  expect(currentEditor('left')).toBeUndefined();
});
it('reformats whitespace without rounding numbers, dropping repeated keys or changing escapes', () => {
  const value =
    '{"id":9007199254740993,"id":1.0000e+40,"literal":"a\\"{}\\\\u0000","list":[ {},[] ]}\n';
  expect(formatJson(value)).toBe(
    '{\n  "id": 9007199254740993,\n  "id": 1.0000e+40,\n  "literal": "a\\"{}\\\\u0000",\n  "list": [\n    {},\n    []\n  ]\n}\n',
  );
  expect(() => formatJson('[2,]')).toThrow();
});

it('keeps documents open when the last file tab closes and routes text undo to the editor', async () => {
  const calls = mockCommands({ editor_read: () => doc });
  await editFile('left', file);
  const open = currentEditor('left')!;
  activateEditor('left', null);
  closeFileTab('left', useWorkspace.getState().left.selected);
  expect(currentEditor('left')?.id).toBe(open.id);
  render(<Host />);
  fireEvent.click(screen.getByLabelText('Format JSON'));
  const actions = editorMenu(screen.getByLabelText('Scratch editor'));
  const undo = actions?.find((item) => item.label === 'Undo');
  expect(undo?.disabled).toBe(false);
  act(() => {
    void undo?.run?.();
  });
  expect(currentEditor('left')?.model.state?.doc.toString()).toBe(doc.content);
  expect(calls.some(([cmd]) => cmd === 'vfs_undo' || cmd === 'plugin:window|close')).toBe(false);
});

it('compares two selections without overwriting a modified document', async () => {
  const second = { scheme: 'local', path: 'C:\\fixture\\other.json' } as const;
  const calls = mockCommands({
    editor_read: ({ uri }) => (uri === file ? doc : { ...doc, content: '{"other":1}' }),
  });
  await editFile('left', file);
  const tab = currentEditor('left')!;
  patchEditor(tab.id, { dirty: true });
  await compareSelection('left', file, second);
  expect(currentEditor('left')?.dirty).toBe(true);
  expect(currentEditor('left')?.compare).toEqual({ content: '{"other":1}', name: 'other.json' });
  expect(calls.filter(([cmd]) => cmd === 'editor_read')).toHaveLength(2);
  expect(calls.some(([cmd]) => cmd === 'editor_write')).toBe(false);
});

it('keeps both versions available after a save conflict and offers a separate copy', async () => {
  const destination = { ...file, path: 'C:\\fixture\\copy.json' };
  let read = 0;
  const calls = mockCommands({
    editor_read: () => (read++ ? { ...doc, content: 'external text', version: 'outside' } : doc),
    editor_save_as: () => ({ uri: destination, version: null }),
    editor_write: async ({ request }) => {
      const edit = request as { uri: typeof file };
      if (edit.uri.path === file.path) throw { code: 'conflict', message: 'File changed.' };
      return { size: 24, version: 'saved' };
    },
  });
  await editFile('left', file);
  render(
    <>
      <Host />
      <UnsavedDialog />
    </>,
  );
  const view = EditorView.findFromDOM(screen.getByLabelText('Scratch editor'))!;
  act(() => view.dispatch({ changes: { from: 0, insert: 'mine ' } }));
  const id = currentEditor('left')!.id;
  act(() => closeEditor(id));
  fireEvent.click(screen.getByRole('dialog').querySelector('button.button-primary')!);
  fireEvent.click(await screen.findByRole('button', { name: 'Review changes' }));
  expect(screen.queryByRole('dialog')).toBeNull();
  expect(currentEditor('left')).toMatchObject({ dirty: true, version: 'initial', external: true });
  fireEvent.click(screen.getByRole('button', { name: 'Compare saved file' }));
  await screen.findByLabelText('Exit comparison');
  expect(currentEditor('left')?.compare?.content).toBe('external text');
  expect(currentEditor('left')?.model.state?.doc.toString()).toBe('mine ' + doc.content);
  fireEvent.click(screen.getByRole('button', { name: 'Save a copy…' }));
  await waitFor(() =>
    expect(currentEditor('left')).toMatchObject({
      uri: destination,
      dirty: false,
      external: false,
    }),
  );
  expect(calls.filter(([cmd]) => cmd === 'editor_write')).toHaveLength(2);
  expect(calls).toContainEqual([
    'editor_write',
    {
      request: expect.objectContaining({
        uri: destination,
        version: null,
        content: 'mine ' + doc.content,
      }),
    },
  ]);
});

it('cancels a reload without losing edits and only adopts the new revision after confirmation', async () => {
  let reads = 0;
  mockCommands({
    editor_read: () =>
      reads++ ? { ...doc, content: 'latest', eol: 'crlf', version: 'second' } : doc,
  });
  await editFile('left', file);
  render(<Host />);
  const view = EditorView.findFromDOM(screen.getByLabelText('Scratch editor'))!;
  act(() => view.dispatch({ changes: { from: 0, insert: 'mine' } }));
  const reload = async (answer: boolean) => {
    const work = reloadEditor(currentEditor('left')!.id);
    expect(useFeedback.getState().confirm?.confirmLabel).toBe('Discard and reload');
    useFeedback.getState().answer(answer);
    await work;
  };
  await act(async () => reload(false));
  expect(reads).toBe(1);
  expect(currentEditor('left')?.dirty).toBe(true);
  await act(async () => reload(true));
  expect(currentEditor('left')).toMatchObject({
    version: 'second',
    eol: 'crlf',
    dirty: false,
    reloading: false,
  });
  expect(currentEditor('left')?.model.state?.doc.toString()).toBe('latest');
});

it('keeps typing that arrives while a slow reload is in flight', async () => {
  let finish!: (value: unknown) => void;
  let reads = 0;
  mockCommands({
    editor_read: () =>
      reads++
        ? new Promise((resolve) => {
            finish = resolve;
          })
        : doc,
  });
  await editFile('left', file);
  render(<Host />);
  const view = EditorView.findFromDOM(screen.getByLabelText('Scratch editor'))!;
  let work!: Promise<void>;
  await act(async () => {
    work = reloadEditor(currentEditor('left')!.id);
  });
  act(() => view.dispatch({ changes: { from: 0, insert: 'after ' } }));
  await act(async () => {
    finish({ ...doc, content: 'other', version: 'updated' });
    await work;
  });
  expect(currentEditor('left')?.model.state?.doc.toString()).toBe('after ' + doc.content);
  expect(currentEditor('left')).toMatchObject({
    dirty: true,
    reloading: false,
    version: 'initial',
  });
});

it('respects a later selection when cloud reads and comparisons complete out of order', async () => {
  const remote = { scheme: 'cloud', remote: 'demo', path: 'slow.json' } as const;
  let finish!: (value: unknown) => void;
  mockCommands({
    editor_read: ({ uri }) =>
      (uri as { path: string }).path === remote.path
        ? new Promise((resolve) => {
            finish = resolve;
          })
        : doc,
  });
  const pending = editFile('left', remote);
  await editFile('left', file);
  finish({ ...doc, content: 'slow doc' });
  await pending;
  const selected = currentEditor('left')!;
  expect(selected.uri).toEqual(file);
  expect(useEditors.getState().tabs.map((t) => t.uri)).toEqual([file, remote]);
  const slow = compareFile(selected, remote);
  await compareFile(selected, file);
  finish({ ...doc, content: 'unwanted comparison' });
  await slow;
  expect(currentEditor('left')?.compare?.content).toBe(doc.content);
});

it('protects a different open tab from an accidental Save As overwrite', async () => {
  const calls = mockCommands({
    editor_read: () => doc,
    editor_save_as: () => ({ uri: file, version: 'initial' }),
  });
  await editFile('left', file);
  const newFile = scratch('left');
  expect(await saveEditor(newFile.id, true)).toBe(false);
  expect(useFeedback.getState().confirm).toBeNull();
  expect(calls.some(([cmd]) => cmd === 'editor_write')).toBe(false);
  expect(currentEditor('left')?.uri).toBeNull();
});
