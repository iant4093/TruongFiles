import { afterEach, expect, it, vi } from 'vitest';
import { act, fireEvent, render, screen } from '@testing-library/react';
import { SettingsPage } from '../src/pages/SettingsPage';
import { FileTable } from '../src/components/browser/FileTable';
import { fileMenu } from '../src/components/browser/fileMenu';
import { useBrowser } from '../src/store/browser';
import {
  folderDisplay,
  loadFolderOptions,
  rememberDisplay,
  setFolderOptions,
  useFolderOptions,
} from '../src/store/folderOptions';
import { defaults } from '../src/lib/files';
import { loadAppSettings } from '../src/lib/appSettings';
import { mockCommands, resetTauriMock } from './tauriMock';
const uri = { scheme: 'local', path: 'C:\\Example' } as const;
let close: (() => void) | undefined;
afterEach(async () => {
  close?.();
  close = undefined;
  vi.unstubAllGlobals();
  await resetTauriMock();
  useFolderOptions.setState(useFolderOptions.getInitialState(), true);
});

it('leaves visited paths and filter text out of settings until a view is customized', async () => {
  const calls = mockCommands({});
  render(<FileTable uri={uri} side="left" tabId={345} />);
  await act(async () => {
    useBrowser.getState().left?.change({ filter: 'private query' });
  });
  expect(useFolderOptions.getState().saved).toEqual([]);
  expect(calls.some(([cmd]) => cmd === 'settings_set')).toBe(false);
  const menu = fileMenu(screen.getByRole('listbox'), 'left');
  const action = menu
    ?.find((row) => row.label === 'Sort by')
    ?.children?.find((row) => row.label === 'Mix files and folders');
  expect(action).toBeDefined();
  await act(async () => {
    await action?.run?.();
  });
  expect(folderDisplay(uri)).toEqual({ ...defaults, foldersFirst: false });
  expect(JSON.stringify(calls.filter(([cmd]) => cmd === 'settings_set'))).not.toContain(
    'private query',
  );
});

it('changes defaults for new folders, disables thumbnails, and clears local views on opt-out', async () => {
  mockCommands({});
  rememberDisplay(uri, { ...defaults, view: 'small' });
  render(<SettingsPage />);
  await act(async () => {});
  fireEvent.click(screen.getByRole('combobox', { name: 'Default folder view' }));
  fireEvent.click(screen.getByRole('option', { name: 'Large icons' }));
  expect(folderDisplay({ ...uri, path: 'C:\\Other' }).view).toBe('large');
  expect(folderDisplay(uri).view).toBe('small');
  fireEvent.click(screen.getByRole('checkbox', { name: /Show thumbnails/ }));
  expect(useFolderOptions.getState().thumbnails).toBe(false);
  fireEvent.click(screen.getByRole('checkbox', { name: /Remember folder views/ }));
  rememberDisplay(uri, { ...defaults, view: 'medium' });
  expect(useFolderOptions.getState().saved).toHaveLength(0);
  expect(folderDisplay(uri)).toEqual({ ...defaults, view: 'large' });
});

it('bounds history and validates saved settings and changes from another window', async () => {
  const id = JSON.stringify(uri);
  mockCommands({
    settings_all: () => ({
      browsing: {
        view: 'unknown',
        saved: [[id, { ...defaults, sort: 'invalid' }], null, [5, true]],
      },
    }),
  });
  let broadcast: ((msg: { data: unknown }) => void) | undefined;
  const post = vi.fn();
  vi.stubGlobal(
    'BroadcastChannel',
    class {
      set onmessage(next: typeof broadcast) {
        broadcast = next;
      }
      postMessage = post;
      close() {}
    },
  );
  await loadAppSettings();
  close = loadFolderOptions();
  expect(folderDisplay(uri)).toEqual(defaults);
  for (let index = 0; index < 65; index++)
    rememberDisplay({ ...uri, path: uri.path + index }, { ...defaults, view: 'list' });
  expect(useFolderOptions.getState().saved).toHaveLength(40);
  for (let i = 0; i < 9; i++)
    rememberDisplay({ ...uri, path: uri.path + '界'.repeat(1200) + i }, defaults);
  expect(new TextEncoder().encode(JSON.stringify(useFolderOptions.getState())).length).toBeLessThan(
    16 * 1024,
  );
  setFolderOptions({ view: 'list' });
  expect(post).toHaveBeenCalled();
  post.mockClear();
  broadcast?.({ data: { view: 'gallery', remember: false, saved: [[id, defaults]] } });
  expect(folderDisplay(uri).view).toBe('gallery');
  expect(useFolderOptions.getState().saved).toEqual([]);
  expect(post).not.toHaveBeenCalled();
});
