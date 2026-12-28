import { terminalDocument } from '../../lib/styleNonce';
import { useEffect, useRef, useState } from 'react';
import { Channel, invoke } from '@tauri-apps/api/core';
import { Terminal } from '@xterm/xterm';
import { FitAddon } from '@xterm/addon-fit';
import { Link2, Plus, X } from 'lucide-react';
import { current, paneAt, useWorkspace } from '../../store/panesStore';
import { address, onMac, same, type Location, type VfsUri } from '../../lib/vfsUri';
import { toast, confirmAction } from '../../store/feedback';
import { describeError } from '../../lib/ipc';
import { copyText } from '../../lib/clipboard';
import '@xterm/xterm/css/xterm.css';
import './terminal.css';

type Shell = 'default' | 'powershell' | 'cmd' | 'zsh';
type Tab = { id: number; initial: VfsUri | null; shell: Shell };
type Spawned = { id: string; name: string };
function location(uri: Location): VfsUri | null {
  return uri.scheme === 'local' || uri.scheme === 'wsl' ? uri : null;
}
function atPane() {
  const s = useWorkspace.getState();
  return location(current(paneAt(s, s.focused)).uri);
}

function Session({
  tab,
  visible,
  sync,
  changed,
}: {
  tab: Tab;
  visible: boolean;
  sync: boolean;
  changed: (label: string, exited: boolean) => void;
}) {
  const element = useRef<HTMLDivElement>(null);
  const connected = useRef<{
    id: string;
    term: Terminal;
    fit: FitAddon;
    typing: boolean;
    cwd: VfsUri | null;
  } | null>(null);
  const source = useWorkspace((s) => location(current(paneAt(s, s.focused)).uri));
  const status = useRef(changed);
  useEffect(() => {
    status.current = changed;
  }, [changed]);
  useEffect(() => {
    const host = element.current;
    if (!host) return;
    let disposed = false,
      ended = false;
    let sessionId = '';
    const term = new Terminal({
      documentOverride: terminalDocument(),
      cursorBlink: true,
      scrollback: 6000,
      allowProposedApi: false,
      convertEol: false,
      fontFamily: 'Consolas, SFMono-Regular, Menlo, monospace',
      fontSize: 13,
      lineHeight: 1.12,
      allowTransparency: false,
      theme: {
        background: '#17191f',
        foreground: '#e7e7e7',
        cursor: '#eeeef0',
        selectionBackground: '#59637677',
      },
    });
    const fit = new FitAddon();
    term.loadAddon(fit);
    term.open(host);
    term.attachCustomKeyEventHandler((e) => {
      if (e.ctrlKey && e.code === 'Backquote') return false;
      if (
        e.type === 'keydown' &&
        e.key.toLowerCase() === 'c' &&
        ((e.ctrlKey && e.shiftKey) || e.metaKey) &&
        term.hasSelection()
      ) {
        e.preventDefault();
        void copyText(term.getSelection());
        return false;
      }
      return true;
    });
    function resize() {
      if (!disposed && host && host.clientWidth > 1 && host.clientHeight > 1) fit.fit();
    }
    const observer = new ResizeObserver(resize);
    observer.observe(host);
    resize();
    const output = new Channel<ArrayBuffer>();
    let unacknowledged = 0;
    function acknowledge() {
      if (!sessionId || unacknowledged < 32 * 1024 || disposed || ended) return;
      const count = unacknowledged;
      unacknowledged = 0;
      void invoke('pty_ack', { id: sessionId, count }).catch(() => {});
    }
    output.onmessage = (frame) => {
      if (disposed) return;
      const bytes = new Uint8Array(frame);
      if (!bytes.byteLength) {
        ended = true;
        connected.current = null;
        term.writeln('\r\n\x1b[90m[Session ended]\x1b[0m');
        status.current('Ended', true);
      } else
        term.write(bytes, () => {
          unacknowledged += bytes.length;
          acknowledge();
        });
    };
    const fail = (e: unknown) => {
      if (!disposed && !ended) toast.error(describeError(e), 'Terminal');
    };
    let input = Promise.resolve();
    // The first frame can arrive before the spawn promise. ConPTY waits for
    // xterm's cursor reply, so queue early output replies ahead of user input.
    let waiting = '';
    function writeInput(data: string) {
      if (disposed || ended) return;
      const active = connected.current;
      if (!active) {
        if (waiting.length + data.length <= 65536) waiting += data;
        return;
      }
      if (!data.startsWith('\x1b['))
        active.typing = !['\r', '\n', '\x03', '\x15'].includes(data.at(-1) ?? '');
      // Split large pastes on Unicode boundaries. A single ASCII or Unicode
      // code point fits in four UTF-8 bytes.
      for (const part of data.match(/[\s\S]{1,16384}/gu) ?? []) {
        input = input
          .then(async () => {
            if (!disposed && !ended) await invoke('pty_write', { id: sessionId, data: part });
          })
          .catch(fail);
      }
    }
    term.onData(writeInput);
    term.onResize(({ cols, rows }) => {
      if (sessionId && !ended) void invoke('pty_resize', { id: sessionId, cols, rows }).catch(fail);
    });
    function kill() {
      if (sessionId && !ended)
        void invoke('pty_kill', { id: sessionId }).catch((e) => toast.error(describeError(e)));
    }
    queueMicrotask(() => {
      if (disposed) return;
      void import('@xterm/addon-webgl')
        .then(({ WebglAddon }) => {
          if (disposed) return;
          const addon = new WebglAddon();
          addon.onContextLoss(() => addon.dispose());
          term.loadAddon(addon);
        })
        .catch(() => {
          /* xterm's standard renderer works without GPU access. */
        });
      void invoke<Spawned>('pty_spawn', {
        cwd: tab.initial,
        shell: tab.shell,
        cols: term.cols,
        rows: term.rows,
        onOutput: output,
      })
        .then(({ id, name }) => {
          sessionId = id;
          if (disposed) {
            kill();
            return;
          }
          if (ended) return;
          connected.current = { id, term, fit, typing: false, cwd: tab.initial };
          if (waiting) {
            writeInput(waiting);
            waiting = '';
          }
          acknowledge();
          status.current(name, false);
          resize();
          if (host.offsetWidth) term.focus();
        })
        .catch((e) => {
          if (disposed) return;
          ended = true;
          term.writeln(describeError(e));
          status.current('Unavailable', true);
        });
    });
    return () => {
      disposed = true;
      connected.current = null;
      observer.disconnect();
      kill();
      term.dispose();
    };
  }, [tab]);
  useEffect(() => {
    const active = connected.current;
    if (!visible || !active) return;
    active.fit.fit();
    active.term.focus();
  }, [visible]);
  useEffect(() => {
    const active = connected.current;
    if (!visible || !sync || !source || !active || (active.cwd && same(source, active.cwd))) return;
    const buffer = active.term.buffer.active;
    const line = buffer.getLine(buffer.baseY + buffer.cursorY)?.translateToString(true) ?? '';
    if (active.typing || buffer.type !== 'normal' || !/[>$#%❯]$/.test(line.trimEnd())) {
      toast.info('Directory sync skipped while the shell was busy.');
      return;
    }
    void invoke('pty_cwd', { id: active.id, cwd: source })
      .then(() => {
        active.cwd = source;
      })
      .catch((e) => toast.info(describeError(e)));
  }, [source, sync, visible]);
  return <div className="terminal-view" ref={element} hidden={!visible} />;
}

let next = 0;
function make(shell: Shell): Tab {
  return { id: ++next, initial: atPane(), shell };
}

export default function TerminalTabs({ visible }: { visible: boolean }) {
  const [tabs, setTabs] = useState<Tab[]>(() => [make('default')]);
  const [currentId, select] = useState(tabs[0]?.id ?? 0);
  const [sync, setSync] = useState<number[]>([]);
  const [labels, setLabels] = useState<Record<number, { name: string; exited: boolean }>>({});
  const places = useWorkspace((s) => s.places);
  function add(shell: Shell) {
    const tab = make(shell);
    setTabs((s) => [...s, tab]);
    select(tab.id);
  }
  async function close(id: number) {
    if (
      !labels[id]?.exited &&
      !(await confirmAction(
        'Close this terminal?',
        'Close terminal',
        'The shell and any running commands in this session will stop.',
      ))
    )
      return;
    const left = tabs.filter((t) => t.id !== id);
    if (currentId === id) select(left.at(-1)?.id ?? 0);
    setTabs(left);
    setSync((s) => s.filter((key) => key !== id));
  }
  return (
    <div className="terminal-area" hidden={!visible}>
      <div className="terminal-bar">
        <div role="tablist" aria-label="Shell sessions">
          {tabs.map(({ id, initial }) => (
            <div key={id} className="shell-tab">
              <button
                role="tab"
                aria-selected={currentId === id}
                onClick={() => select(id)}
                title={initial ? address(initial, places) : 'Home folder'}
              >
                {labels[id]?.name ?? 'Starting…'}
              </button>
              <button
                className="icon-button"
                aria-label="Close terminal"
                onClick={() => void close(id)}
              >
                <X size={13} />
              </button>
            </div>
          ))}
        </div>
        <button
          className="icon-button"
          title="New terminal in current folder"
          aria-label="New terminal"
          onClick={() => add('default')}
        >
          <Plus size={16} />
        </button>
        <select
          aria-label="Choose shell for a new terminal"
          value=""
          onChange={(e) => add(e.target.value as Shell)}
        >
          <option value="" disabled>
            Shell
          </option>
          {onMac ? (
            <option value="zsh">zsh</option>
          ) : (
            <>
              <option value="powershell">PowerShell</option>
              <option value="cmd">Command Prompt</option>
            </>
          )}
        </select>
        <button
          className="button button-quiet"
          title="Follow folders when the terminal is at an empty prompt"
          aria-label="Sync working directory"
          aria-pressed={sync.includes(currentId)}
          disabled={!currentId || labels[currentId]?.exited}
          onClick={() =>
            setSync((s) =>
              s.includes(currentId) ? s.filter((key) => key !== currentId) : [...s, currentId],
            )
          }
        >
          <Link2 size={15} />
          Sync CWD
        </button>
      </div>
      {tabs.map((tab) => (
        <Session
          key={tab.id}
          tab={tab}
          visible={visible && currentId === tab.id}
          sync={sync.includes(tab.id)}
          changed={(name, exited) => setLabels((s) => ({ ...s, [tab.id]: { name, exited } }))}
        />
      ))}
      {!tabs.length && (
        <div className="drawer-empty">
          <button className="button" onClick={() => add('default')}>
            Start terminal
          </button>
        </div>
      )}
    </div>
  );
}
