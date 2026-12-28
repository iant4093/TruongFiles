import { afterEach, expect, it } from 'vitest';
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { App } from '../src/App';
import { useWorkspace } from '../src/store/panesStore';
import { patchEditor, scratch, useEditors, useClosing } from '../src/store/editorStore';
import { useUI } from '../src/store/uiStore';
import { mockCommands, resetTauriMock } from './tauriMock';

afterEach(async () => {
  await act(async () => {});
  await resetTauriMock();
  useWorkspace.setState(useWorkspace.getInitialState(), true);
  useEditors.setState(useEditors.getInitialState(), true);
  useClosing.setState({ request: null });
  useUI.setState(useUI.getInitialState(), true);
});

function mount() {
  mockCommands({
    'plugin:window|set_title': () => null,
    editor_dirty: () => null,
  });
  render(<App />);
}
const press = (key: string, opts: KeyboardEventInit = {}) =>
  fireEvent.keyDown(document.activeElement!, { key, ...opts });
function checkTab(tab: HTMLElement) {
  expect(document.activeElement).toBe(tab);
  expect(tab.getAttribute('aria-selected')).toBe('true');
  const track = tab.closest('[role="tablist"]')!;
  expect(Array.from(track.querySelectorAll('button')).filter((t) => t.tabIndex === 0)).toEqual([
    tab,
  ]);
  const panel = document.getElementById(tab.getAttribute('aria-controls')!);
  expect(panel?.getAttribute('aria-labelledby')).toBe(tab.id);
}
it('moves through folders and editors as a single tab strip, with one keyboard stop', async () => {
  useWorkspace.getState().open('left', { scheme: 'local', path: 'C:\\Books' });
  const buffer = scratch('left');
  mount();
  await screen.findByLabelText('Scratch editor');
  expect(screen.getByText('3 tabs')).toBeTruthy();
  const [home, folder, text] = screen.getAllByRole('tab');
  act(() => text.focus());
  checkTab(text);
  press('ArrowRight');
  checkTab(home);
  press('ArrowRight');
  checkTab(folder);
  press('ArrowRight');
  checkTab(text);
  press('Home');
  checkTab(home);
  press('End');
  checkTab(text);
  press('Tab', { ctrlKey: true, shiftKey: true });
  checkTab(folder);
  press('ArrowLeft', { altKey: true });
  checkTab(folder);
  press('Delete', { shiftKey: true });
  expect(screen.getAllByRole('tab')).toHaveLength(3);
  press('Delete');
  checkTab(home);
  expect(screen.getByText('2 tabs')).toBeTruthy();
  press('ArrowLeft');
  checkTab(text);
  press('Enter');
  expect(document.activeElement).toBe(screen.getByLabelText('Scratch editor'));
  act(() => text.focus());
  act(() => patchEditor(buffer.id, { dirty: true }));
  press('Delete');
  const dialog = screen.getByRole('dialog');
  fireEvent.click(within(dialog).getByRole('button', { name: 'Cancel' }));
  checkTab(text);
  press('w', { ctrlKey: true });
  fireEvent.click(screen.getByRole('button', { name: 'Don’t save' }));
  expect(screen.getAllByRole('tab')).toHaveLength(1);
  expect(screen.getByText('1 tab')).toBeTruthy();
});
it('keeps independent editor focus in a split view and routes F6 to the other content', async () => {
  const s = useWorkspace.getState();
  s.toggleSplit();
  scratch('left');
  scratch('right');
  s.focus('left');
  mount();
  const left = within(screen.getByRole('region', { name: 'Left pane' }));
  const right = within(screen.getByRole('region', { name: 'Right pane' }));
  await waitFor(() => expect(document.activeElement).toBe(left.getByLabelText('Scratch editor')));
  press('F6');
  expect(document.activeElement).toBe(right.getByLabelText('Scratch editor'));
  press('F6');
  expect(document.activeElement).toBe(left.getByLabelText('Scratch editor'));
  act(() => left.getByRole('tab', { selected: true }).focus());
  press('Home');
  checkTab(left.getByRole('tab', { name: 'Home' }));
  expect(right.getByRole('tab', { selected: true }).textContent).toContain('Untitled');
  expect(useWorkspace.getState().focused).toBe('left');
});

it('moves a pointer click into the editor but lets the keyboard browse past it', async () => {
  scratch('left');
  mount();
  await screen.findByLabelText('Scratch editor');
  const [home, text] = screen.getAllByRole('tab');
  act(() => text.focus());
  press('ArrowLeft');
  checkTab(home);
  press('End');
  checkTab(text);
  press(' ');
  expect(document.activeElement).toBe(screen.getByLabelText('Scratch editor'));
  act(() => text.focus());
  fireEvent.click(text, { detail: 1 });
  expect(document.activeElement).toBe(screen.getByLabelText('Scratch editor'));
  act(() => text.focus());
  press('Home');
  checkTab(home);
  act(() => text.focus());
  fireEvent.click(text, { detail: 1 });
  await waitFor(() => expect(document.activeElement).toBe(screen.getByLabelText('Scratch editor')));
});
