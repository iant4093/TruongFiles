import { nameKey, plainSearch } from '../../lib/ordering';
import { useEffect, useMemo, useRef, useState } from 'react';
import { Channel, invoke } from '@tauri-apps/api/core';
import { formatBytes, formatDateTime, plural } from '../../lib/format';
import { File, FolderSearch, Search, Settings2, X, RefreshCw } from 'lucide-react';
import { useWorkspace } from '../../store/panesStore';
import { useUI } from '../../store/uiStore';
import { useLibrary } from '../../store/library';
import { useIndex, indexFolders, type Hit } from '../../store/search';
import { address, locationName, parentOf, place, same, type Location } from '../../lib/vfsUri';
import { describeError } from '../../lib/ipc';
import { locationIcon } from '../browser/Locations';
import { useBrowser } from '../../store/browser';
import { readWithPassword } from '../../store/archiveAccess';

// A subfolder of an indexed root can use the same fast path as the root.
// This only controls input delay. The provider determines the actual scope.
function covered(root: Location, target: Location) {
  if (same(root, target)) return true;
  if (root.scheme === 'cloud' && target.scheme === 'cloud' && root.remote === target.remote)
    return !root.path || target.path.startsWith(root.path + '/');
  if (root.scheme !== 'local' || target.scheme !== 'local') return false;
  const normalize = (value: string) =>
    (value.startsWith('/') ? value : value.replaceAll('\\', '/')).replace(/\/+$/, '');
  return normalize(target.path).startsWith(normalize(root.path) + '/');
}

let searchSession = Date.now() * 1000;

type Result = { uri: Location; name: string; file?: Hit };

function choose(result: Result, tab: boolean) {
  const s = useWorkspace.getState();
  const { uri, file } = result;
  const openingFile = file && !file.is_dir;
  const target = openingFile ? (parentOf(uri, s.places) ?? uri) : uri;
  if (openingFile)
    useBrowser.setState({ reveal: { side: s.focused, uri: target, name: file.name } });
  if (tab) s.open(s.focused, target);
  else s.navigate(s.focused, target);
  useUI.getState().show(null);
}

export function FindLocation() {
  const s = useWorkspace();
  const scope = useIndex((st) => st.scope);
  const sources = useIndex((st) => st.sources);
  const pins = useLibrary((st) => st.favorites);
  const show = useUI((st) => st.show);
  const [text, setText] = useState('');
  const [index, setIndex] = useState(0);
  const [hits, setHits] = useState<Hit[]>([]);
  const [busy, setBusy] = useState(false);
  const [stopped, setStopped] = useState(false);
  const [progress, setProgress] = useState<{ session: number; count: number } | null>(null);
  const [error, setError] = useState('');
  const active = useRef<HTMLButtonElement>(null);
  const input = useRef<HTMLInputElement>(null);
  const [session, setSession] = useState(() => ++searchSession);
  const issued = useRef(0);
  const request = useRef(0);
  const pendingEnter = useRef<{ tab: boolean; until: number } | null>(null);
  const term = text.trim().toLowerCase().normalize('NFC');
  const plain = plainSearch(term);
  const choices = useMemo(() => {
    const candidates = scope
      ? []
      : [
          place('home'),
          ...pins.map((p) => p.uri),
          ...s.recent,
          ...s.places.shortcuts.map((x) => x.uri),
          place('computer'),
          place('network'),
          place('cloud'),
          ...(s.places.computer === 'This PC' ? [place('linux')] : []),
          ...s.left.tabs.map((t) => t.uri),
          ...(s.right?.tabs.map((t) => t.uri) ?? []),
        ];
    return candidates
      .filter((uri, i) => candidates.findIndex((other) => same(uri, other)) === i)
      .map((uri) => ({
        uri,
        name: pins.find((pin) => same(uri, pin.uri))?.label ?? locationName(uri, s.places),
      }));
  }, [scope, pins, s.recent, s.places, s.left.tabs, s.right]);
  const locations: Result[] = choices.filter((item) =>
    nameKey(item.name + ' ' + address(item.uri, s.places), plain).includes(term),
  );
  const found: Result[] = [
    ...locations,
    ...hits
      .filter((hit) => !locations.some((other) => same(other.uri, hit.uri)))
      .map((hit) => ({ uri: hit.uri, name: hit.name, file: hit })),
  ];
  // A changing term only cancels the previous ranking. Closing or
  // refreshing the dialog releases the shared in-memory folder scan.
  useEffect(
    () => () => {
      if (issued.current === session) {
        issued.current = 0;
        void invoke('search_cancel', { session }).catch(() => {});
      }
    },
    [session],
  );
  useEffect(() => {
    let cancelled = false;
    if (!term || stopped) return;
    const controller = new AbortController();
    function search() {
      issued.current = session;
      async function run(password: string | null) {
        const progress = scope ? new Channel<number>() : null;
        if (progress) {
          // A shared folder walk outlives the first ranking request.
          progress.onmessage = (count) => {
            if (issued.current === session) setProgress({ session, count });
          };
        }
        return invoke<Hit[]>('search_query', {
          query: text,
          request: ++request.current,
          scope,
          limit: 100,
          session,
          ...(progress && { scan: { progress, password } }),
        });
      }
      const result = scope ? readWithPassword(scope, run, controller.signal) : run(null);
      void result
        .then((rows) => {
          if (cancelled) return;
          if (!rows) {
            pendingEnter.current = null;
            setStopped(true);
            return;
          }
          const early = pendingEnter.current;
          pendingEnter.current = null;
          if (
            early &&
            performance.now() < early.until &&
            rows.length &&
            document.activeElement === input.current
          ) {
            const file = rows[0];
            choose({ uri: file.uri, name: file.name, file }, early.tab);
            return;
          }
          setHits(rows);
        })
        .catch((e) => {
          if (!cancelled) setError(describeError(e));
        })
        .finally(() => {
          if (!cancelled) setBusy(false);
        });
    }
    // Avoid launching a walk or querying the full-text database for every
    // character. Cached filename searches can run immediately.
    const scan =
      scope &&
      issued.current !== session &&
      !useIndex.getState().sources.some((source) => covered(source.uri, scope));
    const defer = scan || /(?:^|\s)content:/.test(term);
    const timer = defer ? setTimeout(search, 115) : undefined;
    if (!defer) search();
    return () => {
      cancelled = true;
      controller.abort();
      clearTimeout(timer);
    };
  }, [text, term, scope, session, stopped]);
  useEffect(() => {
    active.current?.scrollIntoView?.({ block: 'nearest' });
  }, [index, text, hits]);
  function change(value: string) {
    pendingEnter.current = null;
    setStopped(false);
    if (!value.trim() && term) setSession(++searchSession);
    setText(value);
    setHits([]);
    setBusy(Boolean(value.trim()));
    setError('');
    setIndex(0);
  }
  function stop() {
    pendingEnter.current = null;
    setStopped(true);
    setBusy(false);
    setSession(++searchSession);
    input.current?.focus();
  }
  function refresh() {
    change(text);
    setSession(++searchSession);
    input.current?.focus();
  }
  return (
    <>
      <div className="finder-input">
        <Search size={18} />
        <input
          type="search"
          ref={input}
          autoFocus
          aria-label="Find location"
          aria-controls="location-results"
          aria-activedescendant={found[index] ? `location-result-${index}` : undefined}
          onBlur={() => {
            pendingEnter.current = null;
          }}
          placeholder={
            scope ? 'Search in this folder and subfolders' : 'Find files, folders and open tabs'
          }
          value={text}
          onChange={(e) => change(e.target.value)}
          onKeyDown={(e) => {
            if (e.nativeEvent.isComposing) return;
            if (e.key === 'F5' && scope) {
              e.preventDefault();
              e.stopPropagation();
              refresh();
              return;
            }
            if (e.key === 'Enter') {
              e.preventDefault();
              if (stopped) {
                refresh();
                return;
              }
              const tab = e.ctrlKey || e.metaKey;
              if (found[index]) choose(found[index], tab);
              else if (busy && !found.length) {
                // Honor a quick Enter, without navigating unexpectedly if
                // an initial scan takes a long time or focus has moved.
                pendingEnter.current = { tab, until: performance.now() + 1000 };
              }
              return;
            }
            if (found.length && (e.key === 'PageDown' || e.key === 'PageUp')) {
              e.preventDefault();
              const height = active.current?.closest('.finder-results')?.clientHeight || 410;
              const page = Math.max(1, Math.floor(height / (active.current?.offsetHeight || 50)));
              setIndex((i) =>
                Math.min(found.length - 1, Math.max(0, i + (e.key === 'PageUp' ? -page : page))),
              );
              return;
            }
            if (!found.length || !['ArrowUp', 'ArrowDown'].includes(e.key)) return;
            e.preventDefault();
            setIndex((i) => (i + (e.key === 'ArrowUp' ? -1 : 1) + found.length) % found.length);
          }}
        />
        {term && !busy && !error && found.length > 0 && (
          <span className="finder-count" role="status">
            {hits.length === 100 ? 'Top matches' : plural(found.length, 'result')}
          </span>
        )}
        {text && (
          <button
            type="button"
            className="icon-button"
            aria-label="Clear search"
            onClick={() => {
              change('');
              input.current?.focus();
            }}
          >
            <X size={14} />
          </button>
        )}
      </div>
      {scope && (
        <div className="finder-scope">
          <FolderSearch size={14} />
          <span className="tw:truncate path-tail" title={address(scope, s.places)}>
            <bdi dir="ltr">{address(scope, s.places)}</bdi>
          </span>
          {busy && (
            <button className="button button-quiet" onClick={stop}>
              Stop search
            </button>
          )}
          <button
            className="icon-button"
            type="button"
            title="Refresh search (F5)"
            aria-label="Refresh search"
            onClick={refresh}
            disabled={!term}
          >
            <RefreshCw size={14} />
          </button>
          <button
            className="button button-quiet"
            onClick={() => {
              useIndex.setState({ scope: null });
              refresh();
            }}
          >
            Everywhere
          </button>
        </div>
      )}
      <div className="finder-results">
        {(error || busy || !found.length) && (
          <div className="finder-missing" role="status">
            {error ||
              (busy
                ? progress?.session === session
                  ? 'Searching… ' + plural(progress.count, 'item') + ' checked'
                  : 'Searching…'
                : stopped
                  ? 'Search stopped. Press Enter to search again.'
                  : !term
                    ? 'Search by name, type, date or size'
                    : 'No matches')}
          </div>
        )}
        <div id="location-results" role="listbox" aria-label="Locations and files" aria-busy={busy}>
          {found.map((result, i) => {
            const { uri, name, file } = result;
            const Icon = file && !file.is_dir ? File : locationIcon(uri, s.places);
            const path = address(uri, s.places);
            const parent = file ? parentOf(uri, s.places) : null;
            return (
              <button
                key={JSON.stringify(uri)}
                id={`location-result-${i}`}
                role="option"
                aria-selected={i === index}
                tabIndex={-1}
                type="button"
                ref={i === index ? active : undefined}
                className={`nav-item${i === index ? ' is-active' : ''}`}
                onFocus={() => setIndex(i)}
                onClick={(e) => choose(result, e.ctrlKey || e.metaKey)}
                title={path}
              >
                <Icon size={16} />
                {file ? (
                  <>
                    <span className="finder-name">
                      <span className="tw:truncate" dir="auto">
                        {name}
                      </span>
                      <span className="location-detail tw:truncate path-tail">
                        <bdi dir="ltr">{parent ? address(parent, s.places) : path}</bdi>
                      </span>
                    </span>
                    <span className="finder-meta">
                      <span>{file.is_dir ? 'Folder' : formatBytes(file.size)}</span>
                      {file.modified_ms != null && <span>{formatDateTime(file.modified_ms)}</span>}
                    </span>
                  </>
                ) : (
                  <>
                    <span className="tw:truncate">{name}</span>
                    {uri.scheme !== 'place' && (
                      <span className="location-detail tw:truncate path-tail">
                        <bdi dir="ltr">{path}</bdi>
                      </span>
                    )}
                  </>
                )}
              </button>
            );
          })}
        </div>
      </div>
      <div className="finder-foot">
        <span className="tw:truncate">
          {sources.length || scope
            ? 'ext:png  ·  type:folder  ·  size:>1mb  ·  after:2026-01-01'
            : 'Choose folders to search filenames'}
        </span>
        <button
          className="button button-quiet"
          onClick={() => {
            show(null);
            indexFolders();
          }}
        >
          <Settings2 size={14} /> Search folders
        </button>
      </div>
    </>
  );
}
