import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { mockCommands, resetTauriMock } from './tauriMock';
import { useWorkspace } from '../src/store/panesStore';
import TerminalTabs from '../src/components/terminal/TerminalTabs';

const fake = vi.hoisted(() => ({
  input: (_s: string) => {},
  resize: (_s: unknown) => {},
  dispose: vi.fn(),
  write: vi.fn(),
}));
vi.mock('@xterm/xterm', () => ({
  Terminal: class {
    cols = 83;
    rows = 28;
    buffer = {
      active: {
        baseY: 0,
        cursorY: 0,
        type: 'normal',
        getLine: () => ({ translateToString: () => 'PS C:\\fixture> ' }),
      },
    };
    open() {}
    focus() {}
    loadAddon() {}
    onResize(listener: typeof fake.resize) {
      fake.resize = listener;
    }
    onData(listener: typeof fake.input) {
      fake.input = listener;
    }
    write(bytes: Uint8Array, done: () => void) {
      fake.write(bytes);
      done();
    }
    writeln() {}
    dispose() {
      fake.dispose();
    }
    attachCustomKeyEventHandler() {}
  },
}));
vi.mock('@xterm/addon-webgl', () => ({
  WebglAddon: class {
    onContextLoss() {}
    dispose() {}
  },
}));
vi.mock('@xterm/addon-fit', () => ({
  FitAddon: class {
    fit() {}
  },
}));
vi.mock('../src/store/feedback', () => ({
  toast: { error: vi.fn(), info: vi.fn() },
  confirmAction: async () => true,
}));
beforeEach(() => {
  vi.stubGlobal(
    'ResizeObserver',
    class {
      observe() {}
      disconnect() {}
    },
  );
});
afterEach(async () => {
  await resetTauriMock();
  vi.unstubAllGlobals();
  vi.clearAllMocks();
  useWorkspace.setState(useWorkspace.getInitialState(), true);
});
it('keeps shells on hide, flows binary data, follows only on request and kills each tab on disposal', async () => {
  const initial = { scheme: 'local', path: 'C:\\fixture' } as const;
  useWorkspace.getState().navigate('left', initial);
  let count = 0;
  let output: { onmessage: (bytes: ArrayBuffer) => void } | undefined;
  const calls = mockCommands({
    pty_spawn: (args) => {
      output = args.onOutput as typeof output;
      return { id: String(++count), name: 'Shell ' + count };
    },
    pty_kill: () => null,
    pty_resize: () => null,
    pty_write: () => null,
    pty_cwd: () => null,
    pty_ack: () => null,
  });
  const view = render(<TerminalTabs visible />);
  await screen.findByText('Shell 1');
  expect(calls).toContainEqual([
    'pty_spawn',
    expect.objectContaining({ cwd: initial, shell: 'default', cols: 83, rows: 28 }),
  ]);
  act(() => {
    output!.onmessage(new ArrayBuffer(65536));
  });
  expect(fake.write).toHaveBeenCalledOnce();
  expect(calls).toContainEqual(['pty_ack', { id: '1', count: 65536 }]);
  fake.resize({ cols: 89, rows: 31 });
  expect(calls).toContainEqual(['pty_resize', { id: '1', cols: 89, rows: 31 }]);
  fake.input('hello\r');
  await waitFor(() => expect(calls).toContainEqual(['pty_write', { id: '1', data: 'hello\r' }]));
  const dest = { scheme: 'local', path: 'C:\\another' } as const;
  act(() => useWorkspace.getState().navigate('left', dest));
  expect(calls.some(([cmd]) => cmd === 'pty_cwd')).toBe(false);
  fireEvent.click(screen.getByLabelText('Sync working directory'));
  expect(calls).toContainEqual(['pty_cwd', { id: '1', cwd: dest }]);
  view.rerender(<TerminalTabs visible={false} />);
  expect(calls.some(([cmd]) => cmd === 'pty_kill')).toBe(false);
  view.rerender(<TerminalTabs visible />);
  fireEvent.click(screen.getByLabelText('New terminal'));
  await screen.findByText('Shell 2');
  fireEvent.click(screen.getAllByLabelText('Close terminal')[0]);
  await waitFor(() => expect(calls).toContainEqual(['pty_kill', { id: '1' }]));
  view.unmount();
  expect(calls).toContainEqual(['pty_kill', { id: '2' }]);
  expect(fake.dispose).toHaveBeenCalledTimes(2);
});
it('starts directly in WSL and kills a late spawn after closing', async () => {
  const cwd = { scheme: 'wsl', distro: 'Debian', linux_path: '/home/tmp' } as const;
  useWorkspace.getState().navigate('left', cwd);
  let finish: (result: unknown) => void = () => {};
  const pending = new Promise((resolve) => {
    finish = resolve;
  });
  const calls = mockCommands({ pty_spawn: () => pending, pty_kill: () => null });
  const view = render(<TerminalTabs visible />);
  await waitFor(() =>
    expect(calls).toContainEqual(['pty_spawn', expect.objectContaining({ cwd })]),
  );
  view.unmount();
  await act(async () => {
    finish({ id: '9', name: 'Debian' });
    await pending;
  });
  expect(calls).toContainEqual(['pty_kill', { id: '9' }]);
});

it('buffers the initial Windows cursor report until a shell ID is available', async () => {
  let finish: (result: unknown) => void = () => {};
  const pending = new Promise((resolve) => {
    finish = resolve;
  });
  const calls = mockCommands({
    pty_spawn: () => pending,
    pty_write: () => null,
    pty_kill: () => null,
  });
  render(<TerminalTabs visible />);
  await waitFor(() => expect(calls.some(([cmd]) => cmd === 'pty_spawn')).toBe(true));
  fake.input('\x1b[1;1R');
  expect(calls.some(([cmd]) => cmd === 'pty_write')).toBe(false);
  await act(async () => {
    finish({ id: 'late-shell', name: 'Shell' });
    await pending;
  });
  await waitFor(() =>
    expect(calls).toContainEqual(['pty_write', { id: 'late-shell', data: '\x1b[1;1R' }]),
  );
});
