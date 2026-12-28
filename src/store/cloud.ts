import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { useEffect } from 'react';
import { create } from 'zustand';
import { copyText } from '../lib/clipboard';
import { describeError, native } from '../lib/ipc';
import type { VfsUri } from '../lib/vfsUri';
import { confirmAction, toast } from './feedback';
import type { Side } from './panesStore';
import { choosePath } from './search';
import { pasteFiles } from './fileActions';

export const providers = {
  drive: 'Google Drive',
  onedrive: 'OneDrive',
  dropbox: 'Dropbox',
  s3: 'S3 & compatible',
  sftp: 'SFTP',
  webdav: 'WebDAV',
  smb: 'SMB',
  ftp: 'FTP over TLS',
} as const;
export type Provider = keyof typeof providers;
export type Account = { name: string; kind: Provider };
export type CloudUri = Extract<VfsUri, { scheme: 'cloud' }>;
export const cloudRoot = (remote: string): CloudUri => ({ scheme: 'cloud', remote, path: '' });
type CloudState = { accounts: Account[]; loading: boolean; error: string; wizard: Side | null };
export const useCloud = create<CloudState>(() => ({
  accounts: [],
  loading: false,
  error: '',
  wizard: null,
}));
let generation = 0;
export async function reloadAccounts() {
  const ticket = ++generation;
  useCloud.setState({ loading: true, error: '' });
  try {
    const accounts = await invoke<Account[]>('cloud_accounts');
    if (generation === ticket) useCloud.setState({ accounts, loading: false });
  } catch (e) {
    if (generation === ticket) useCloud.setState({ error: describeError(e), loading: false });
  }
}
export function useCloudEvents() {
  useEffect(() => {
    if (!native()) return;
    let active = true;
    const stop = listen('cloud:changed', () => {
      if (active) void reloadAccounts();
    });
    void stop
      .then(() => {
        if (active) void reloadAccounts();
      })
      .catch((e) => useCloud.setState({ error: describeError(e) }));
    return () => {
      active = false;
      void stop.then((f) => f()).catch(() => {});
    };
  }, []);
}
export async function disconnectAccount(name: string) {
  if (
    !(await confirmAction(
      `Disconnect “${name}”?`,
      'Disconnect',
      'This removes saved sign-in details and the local search index for this account. Files on the service stay where they are.',
    ))
  )
    return;
  try {
    await invoke('cloud_disconnect', { name });
    await reloadAccounts();
    toast.success(`Disconnected ${name}.`);
  } catch (e) {
    toast.error(describeError(e), 'Could not disconnect');
  }
}
export async function shareCloud(uri: VfsUri, unlink = false) {
  const question = unlink ? 'Turn off link sharing?' : 'Create or copy a public link?';
  const detail = unlink
    ? 'The current shared link may stop working for anyone using it.'
    : 'Anyone with the link may be able to access this item. The sharing settings of your provider apply.';
  if (
    !(await confirmAction(
      question,
      unlink ? 'Turn off sharing' : 'Create and copy',
      detail,
      unlink ? 'danger' : 'primary',
    ))
  )
    return;
  try {
    const url = await invoke<string>('cloud_share', { uri, unlink });
    if (unlink) toast.success('Link sharing turned off.');
    else if (await copyText(url)) toast.success('Cloud link copied.');
    else
      toast.error('The link was created, but the clipboard was unavailable. Try copying it again.');
  } catch (e) {
    toast.error(describeError(e), 'Cloud sharing');
  }
}
export async function downloadFiles(sources: VfsUri[]) {
  try {
    const folder = await choosePath();
    if (folder) await pasteFiles(folder, { sources, mode: 'copy' });
  } catch (e) {
    toast.error(describeError(e), 'Could not download');
  }
}
