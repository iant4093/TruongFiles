import { create } from 'zustand';
import type { VfsUri } from '../lib/vfsUri';

type Challenge = {
  id: number;
  uri: VfsUri;
  rejected: boolean;
  complete: (value: string | null) => void;
};

// Never put a password on a tab, dialog model, job history or clipboard.
// Changing folders and redrawing the file list must not extend the timeout.
export const useArchiveAccess = create<{
  available: ReadonlySet<string>;
  challenge: Challenge | null;
}>(() => ({ available: new Set(), challenge: null }));
const idle = 15 * 60_000;
const passwords = new Map<
  string,
  { value: string; expires: number; timer: ReturnType<typeof setTimeout> }
>();
function key(uri: VfsUri) {
  const file = uri.scheme === 'archive' ? uri.outer : uri;
  switch (file.scheme) {
    case 'wsl':
      return JSON.stringify(['wsl', file.distro, file.linux_path]);
    case 'local':
      return JSON.stringify(['local', file.path]);
    case 'cloud':
      return JSON.stringify(['cloud', file.remote, file.path]);
    case 'archive':
      return JSON.stringify(file);
  }
}

export function useHasArchivePassword(uri?: VfsUri) {
  const id = uri && key(uri);
  return useArchiveAccess((state) => !!id && state.available.has(id));
}

function remove(id: string) {
  const entry = passwords.get(id);
  if (!entry) return;
  clearTimeout(entry.timer);
  passwords.delete(id);
  useArchiveAccess.setState({ available: new Set(passwords.keys()) });
}

function keep(id: string, value: string) {
  const old = passwords.get(id);
  if (old) {
    clearTimeout(old.timer);
    passwords.delete(id);
  } else if (passwords.size >= 12) {
    const oldest = passwords.keys().next();
    if (!oldest.done) remove(oldest.value);
  }
  const timer = setTimeout(() => {
    if (passwords.get(id)?.timer === timer) remove(id);
  }, idle);
  passwords.set(id, { value, timer, expires: Date.now() + idle });
  if (!old) useArchiveAccess.setState({ available: new Set(passwords.keys()) });
}

export function archivePassword(uri: VfsUri) {
  const id = key(uri);
  const entry = passwords.get(id);
  if (!entry) return null;
  // Timers can be suspended while the machine sleeps.
  if (entry.expires <= Date.now()) {
    remove(id);
    return null;
  }
  keep(id, entry.value);
  return entry.value;
}
export function rememberPassword(uri: VfsUri, value: string) {
  if (value) keep(key(uri), value);
  else remove(key(uri));
}
export function passwordRequired(reason: unknown) {
  return (
    !!reason &&
    typeof reason === 'object' &&
    'code' in reason &&
    reason.code === 'password_required'
  );
}
export function rejectPassword(uri: VfsUri, value: string | null) {
  const id = key(uri);
  if (value && passwords.get(id)?.value === value) remove(id);
}

let serial = 0;
export function askPassword(uri: VfsUri, rejected = false, signal?: AbortSignal) {
  return new Promise<string | null>((resolve) => {
    if (signal?.aborted) return resolve(null);
    useArchiveAccess.getState().challenge?.complete(null);
    const id = ++serial;
    const cancel = () => complete(null);
    function complete(value: string | null) {
      if (useArchiveAccess.getState().challenge?.id !== id) return;
      signal?.removeEventListener('abort', cancel);
      useArchiveAccess.setState({ challenge: null });
      resolve(value || null);
    }
    signal?.addEventListener('abort', cancel, { once: true });
    useArchiveAccess.setState({ challenge: { id, uri, rejected, complete } });
  });
}

// Only successful, explicitly unlocked reads may introduce a remembered
// password. An outstanding request must not undo Forget or a timeout.
export async function readWithPassword<T>(
  uri: VfsUri,
  read: (password: string | null) => Promise<T>,
  signal?: AbortSignal,
): Promise<T | null> {
  if (signal?.aborted) return null;
  if (uri.scheme !== 'archive') return read(null);
  let password = archivePassword(uri);
  let entered = false;
  for (;;) {
    try {
      const result = await read(password);
      if (entered && password && result != null && !signal?.aborted && !passwords.has(key(uri)))
        rememberPassword(uri, password);
      return result;
    } catch (error) {
      if (!passwordRequired(error)) throw error;
      if (signal?.aborted) return null;
      rejectPassword(uri, password);
      password = await askPassword(uri, password !== null, signal);
      if (!password || signal?.aborted) return null;
      entered = true;
    }
  }
}
