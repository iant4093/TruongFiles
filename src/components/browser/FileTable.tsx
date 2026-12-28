import { entryIndex, nameAt, pickedBytes } from '../../lib/selection';
import { prefixIndex } from '../../lib/ordering';
import { toast } from '../../store/feedback';
import {
  columns,
  views,
  folderDisplay,
  rememberDisplay,
  useFolderOptions,
} from '../../store/folderOptions';
import { useMarquee, stepView, shortcutView } from '../../lib/marquee';
import { FolderSync } from 'lucide-react';
import { folderReview } from '../../store/review';
import { PanelRight } from 'lucide-react';
import { Thumbnail, thumbnailCandidate } from '../preview/Thumbnail';
import { PreviewPane } from '../preview/Preview';
import { openPreview, canPreview, togglePreviewPane } from '../../store/preview';
import { FolderOutput, LockKeyhole } from 'lucide-react';
import { extractAll, extractSelected } from '../../store/archive';
import { rememberPassword, useHasArchivePassword } from '../../store/archiveAccess';
import { useDragSelection } from '../../lib/fileDrag';
import {
  memo,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
} from 'react';
import { useVirtualizer } from '@tanstack/react-virtual';
import {
  ArrowDown,
  ArrowUp,
  Cloud,
  Eye,
  EyeOff,
  File,
  FileArchive,
  FileAudio,
  FileCode2,
  FileImage,
  FileText,
  FileVideo,
  Folder,
  FolderOpen,
  Link2,
  RefreshCw,
  Search,
  X,
} from 'lucide-react';
import {
  extension,
  fileType,
  listFiles,
  openEntry,
  type Display,
  type FileEntry,
  type Listing,
  type Sort,
  type View,
} from '../../lib/files';
import { useOrderedFiles } from './useOrderedFiles';
import { formatBytes, formatDateTime, plural } from '../../lib/format';
import { address, modifier, onMac, same, type VfsUri } from '../../lib/vfsUri';
import { useWorkspace, type Side } from '../../store/panesStore';
import { cleared, pick, useBrowser, type Selection, type Table } from '../../store/browser';
import { Dropdown } from '../Dropdown';
import { FolderPlus, Scissors, ClipboardPaste, Copy, Trash2 } from 'lucide-react';
import { NameField } from '../modals/FileDialogs';
import { selected } from '../../store/browser';
import {
  asPath,
  cancelCut,
  cancelPasteCheck,
  clip,
  pasteFiles,
  removeFiles,
  showProperties,
  startName,
  useActions,
} from '../../store/fileActions';

const gridWidths = { small: 94, medium: 134, large: 188, extra: 250, gallery: 220 };

export function iconFor(item: FileEntry) {
  if (item.is_dir) return Folder;
  if (item.is_archive) return FileArchive;
  const ext = extension(item.name);
  if (/^(jpe?g|png|gif|bmp|webp|svg|avif|tiff?|heic|ico|cr[23]|arw|dng|raf|nef)$/.test(ext))
    return FileImage;
  if (/^(mp3|flac|m4a|wav|ogg|aac)$/.test(ext)) return FileAudio;
  if (/^(mp4|mkv|mov|avi|webm|m4v)$/.test(ext)) return FileVideo;
  if (/^(py|rs|jsx?|tsx?|json|css|html|xml|toml|yml|yaml|sh|cpp|cs)$/.test(ext)) return FileCode2;
  if (/^(txt|md|docx?|pdf|csv|rtf|log|xlsx?)$/.test(ext)) return FileText;
  return File;
}

interface Props {
  uri: VfsUri;
  side: Side;
  tabId: number;
}

function useDirectory(side: Side, uri: VfsUri, display: Display) {
  const [entries, setEntries] = useState<FileEntry[]>([]);
  const [info, setInfo] = useState<Listing>();
  const [error, setError] = useState('');
  const [locked, setLocked] = useState(false);
  const [epoch, setEpoch] = useState(0);
  const [dirty, setDirty] = useState(false);
  const { items, ordering } = useOrderedFiles(entries, display);
  const revealNext = useRef<string | null>(null);
  const revealOnRefresh = useCallback((name: string) => {
    revealNext.current = name;
  }, []);
  const refresh = useCallback(() => {
    setDirty(false);
    setInfo(undefined);
    setError('');
    setLocked(false);
    setEpoch((v) => v + 1);
  }, []);
  // A writer can emit more changes while a big folder is still sorting.
  // Coalesce those notifications and let the current snapshot finish first.
  useEffect(() => {
    if (!dirty || ordering || (!info && !error)) return;
    const timer = setTimeout(refresh, 80);
    return () => clearTimeout(timer);
  }, [dirty, ordering, info, error, refresh]);
  useEffect(() => {
    const dispose = listFiles(
      side,
      uri,
      (rows, report) => {
        if (report) {
          setEntries(rows);
          setInfo(report);
          const name = revealNext.current;
          revealNext.current = null;
          if (name && useBrowser.getState()[side]?.selection.active === name)
            useBrowser.setState({ reveal: { side, uri, name } });
        } else {
          setEntries((previous) => (previous.length ? previous : rows));
        }
      },
      (message, requiresPassword) => {
        setLocked(!!requiresPassword);
        setEntries([]);
        setError(message);
        revealNext.current = null;
      },
      () => setDirty(true),
    );
    return dispose;
  }, [uri, side, epoch]);
  return { entries, error, locked, info, refresh, items, ordering, revealOnRefresh };
}

// Key by both tab and location. Visiting a child must not erase the
// parent's scroll offset, range anchor or active file.
const positions = new Map<string, { top: number; selection: Selection }>();
function rememberPosition(id: string, top: number, selection: Selection) {
  positions.delete(id);
  if (positions.size >= 128) positions.delete(positions.keys().next().value!);
  positions.set(id, { top, selection: selection.names.size <= 256 ? selection : cleared() });
}

function allItems(items: FileEntry[], active: string | null): Selection {
  const names = new Set<string>();
  for (const item of items) names.add(item.name);
  const first = items[0]?.name ?? null;
  return { names, active: active && names.has(active) ? active : first, anchor: first };
}

function retainSelection(items: FileEntry[], old: Selection) {
  if (!old.names.size && !old.active && !old.anchor) return old;
  const names = new Set<string>();
  let active = false,
    anchor = false;
  for (const item of items) {
    if (old.names.has(item.name)) names.add(item.name);
    if (old.active === item.name) active = true;
    if (old.anchor === item.name) anchor = true;
    if (
      names.size === old.names.size &&
      (active || old.active === null) &&
      (anchor || old.anchor === null)
    )
      return old;
  }
  const first = names.values().next().value ?? null;
  return { names, active: active ? old.active : first, anchor: anchor ? old.anchor : first };
}

export const FileTable = memo(function FileTable({ uri, side, tabId }: Props) {
  const places = useWorkspace((s) => s.places);
  const key = address(uri, places);
  const cut = useActions((s) => s.cut);
  const naming = useActions((s) => (s.naming?.side === side ? s.naming : null));
  useEffect(
    () => () => {
      if (useActions.getState().naming?.side === side) useActions.setState({ naming: null });
    },
    [side, uri],
  );
  const positionId = JSON.stringify([tabId, key]);
  const saved = useRef(positions.get(positionId));
  const [display, setDisplay] = useState(() => folderDisplay(uri));
  const remembered = useHasArchivePassword(uri.scheme === 'archive' ? uri : undefined);
  const { entries, error, locked, info, refresh, items, ordering, revealOnRefresh } = useDirectory(
    side,
    uri,
    display,
  );
  const ambiguous = info?.ambiguous ?? 0;
  const unreadable = (info?.skipped ?? 0) - ambiguous;
  const thumbnails = useFolderOptions((s) => s.thumbnails);
  const [selection, setSelection] = useState(() => saved.current?.selection ?? cleared());
  const [waitingForAll, setWaitingForAll] = useState(false);
  const [tileCount, setTileCount] = useState(1);
  const scroller = useRef<HTMLDivElement>(null);
  const filter = useRef<HTMLInputElement>(null);
  const [finding, setFinding] = useState(false);
  const { view, sort, desc } = display;
  const preview = useWorkspace((s) => s.previewDock[side]) ?? view === 'gallery';
  const grid = view !== 'details' && view !== 'list';
  const tileWidth = grid ? gridWidths[view] : 0;
  const across = grid ? tileCount : 1;
  useLayoutEffect(() => {
    const el = scroller.current;
    if (!el || !tileWidth) return;
    const measure = () => setTileCount(Math.max(1, Math.floor(el.clientWidth / tileWidth)));
    measure();
    if (typeof ResizeObserver === 'undefined') return;
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    return () => observer.disconnect();
  }, [tileWidth]);
  const rowHeight = grid ? Math.round(tileWidth * 0.8 + 40) : view === 'details' ? 32 : 27;
  const virtual = useVirtualizer({
    count: Math.ceil(items.length / across),
    getScrollElement: () => scroller.current,
    estimateSize: () => rowHeight,
    // Image grids can put dozens of decoders in the queue per extra row.
    overscan: grid ? 2 : 5,
    initialRect: { width: 700, height: 500 },
  });
  const selectRef = useRef(selection);
  useLayoutEffect(() => {
    selectRef.current = selection;
  }, [selection]);
  useLayoutEffect(() => {
    const el = scroller.current;
    if (!el) return;
    if (
      useWorkspace.getState().focused === side &&
      !document.querySelector('[role="dialog"],[role="alertdialog"]') &&
      (document.activeElement === document.body ||
        document.activeElement?.closest('.address-toolbar'))
    ) {
      el.focus({ preventScroll: true });
    }
    return () => {
      rememberPosition(positionId, el.scrollTop, selectRef.current);
    };
  }, [positionId, side]);
  useEffect(() => {
    if (!info || ordering) return;
    if (waitingForAll) {
      setSelection((old) => allItems(items, old.active));
      setWaitingForAll(false);
    } else {
      setSelection((old) => retainSelection(items, old));
    }
    if (saved.current) {
      const top = saved.current.top;
      saved.current = undefined;
      if (scroller.current) scroller.current.scrollTop = top;
    }
  }, [info, items, ordering, waitingForAll]);
  useEffect(() => {
    virtual.measure();
  }, [virtual, rowHeight, across]);
  const change = useCallback((patch: Partial<Display>) => {
    setDisplay((d) => ({ ...d, ...patch }));
    if ('filter' in patch || 'hidden' in patch) {
      setWaitingForAll(false);
      setSelection(cleared());
    }
    if (scroller.current) scroller.current.scrollTop = 0;
  }, []);
  // Opening a folder or typing in the filter is not a customization.
  const { hidden, foldersFirst } = display;
  const lastStyle = useRef({ sort, desc, view, hidden, foldersFirst });
  useEffect(() => {
    const before = lastStyle.current;
    if (
      before.sort === sort &&
      before.desc === desc &&
      before.view === view &&
      before.hidden === hidden &&
      before.foldersFirst === foldersFirst
    )
      return;
    lastStyle.current = { sort, desc, view, hidden, foldersFirst };
    rememberDisplay(uri, lastStyle.current);
  }, [uri, sort, desc, view, hidden, foldersFirst]);
  const table = useMemo<Table>(
    () => ({
      uri,
      items,
      count: entries.length,
      selection,
      setSelection,
      display,
      change,
      refresh,
      revealOnRefresh,
      scrollToItem: (i: number) => virtual.scrollToIndex(Math.floor(i / across), { align: 'auto' }),
      focus: () => scroller.current?.focus(),
    }),
    [
      uri,
      items,
      entries.length,
      selection,
      display,
      change,
      refresh,
      revealOnRefresh,
      across,
      virtual,
    ],
  );
  useLayoutEffect(() => {
    useBrowser.getState().setTable(side, table);
  }, [side, table]);
  useLayoutEffect(() => () => useBrowser.getState().setTable(side, null), [side]);
  useEffect(() => {
    function focusFilter(e: Event) {
      if ((e as CustomEvent).detail !== side) return;
      setFinding(true);
      requestAnimationFrame(() => {
        filter.current?.focus();
        filter.current?.select();
      });
    }
    window.addEventListener('filter-folder', focusFilter);
    return () => window.removeEventListener('filter-folder', focusFilter);
  }, [side]);
  const marquee = useMarquee(table, across, rowHeight);
  const drag = useDragSelection(table);
  const activeIndex = useMemo(() => entryIndex(items, selection.active), [selection.active, items]);
  const virtualRows = virtual.getVirtualItems();
  const activeVisible =
    activeIndex >= 0 && virtualRows.some((row) => row.index === Math.floor(activeIndex / across));
  const selectionBytes = useMemo(
    () => pickedBytes(items, selection.names),
    [items, selection.names],
  );
  const layoutKey = [view, sort, desc, foldersFirst, across].join('/');
  const lastLayout = useRef(layoutKey);
  useEffect(() => {
    if (lastLayout.current === layoutKey || ordering || !info) return;
    lastLayout.current = layoutKey;
    if (activeIndex >= 0)
      virtual.scrollToIndex(Math.floor(activeIndex / across), { align: 'auto' });
  }, [layoutKey, activeIndex, info, ordering, virtual, across]);
  const wheelTime = useRef(-Infinity);
  useEffect(() => {
    const list = scroller.current;
    if (!list) return;
    const wheel = (event: WheelEvent) => {
      if (!(event.ctrlKey || event.metaKey) || !event.deltaY) return;
      event.preventDefault();
      const now = performance.now();
      if (now - wheelTime.current < 130) return;
      wheelTime.current = now;
      const next = stepView(view, event.deltaY < 0);
      if (next !== view) change({ view: next });
    };
    list.addEventListener('wheel', wheel, { passive: false });
    return () => list.removeEventListener('wheel', wheel);
  }, [view, change]);
  const reveal = useBrowser((state) => state.reveal);
  useEffect(() => {
    if (!reveal || reveal.side !== side || !same(uri, reveal.uri) || !info || ordering) return;
    const hiddenMatch = !display.hidden && entries.some((e) => e.name === reveal.name && e.hidden);
    if (display.filter || hiddenMatch) {
      change({ filter: '', ...(hiddenMatch && { hidden: true }) });
      return;
    }
    let index = entryIndex(items, reveal.name);
    // A pasted path may have different casing on Windows. Use a folded
    // match only when unambiguous. WSL paths remain case sensitive.
    if (index < 0 && uri.scheme === 'local' && !uri.path.startsWith('/')) {
      const lower = reveal.name.toLowerCase();
      for (let i = 0; i < items.length; i++) {
        if (items[i].name.toLowerCase() !== lower) continue;
        if (index !== -1) {
          index = -1;
          break;
        }
        index = i;
      }
    }
    useBrowser.setState({ reveal: null });
    if (index < 0) return;
    setSelection(pick(items, cleared(), index));
    virtual.scrollToIndex(Math.floor(index / across), { align: 'center' });
    scroller.current?.focus({ preventScroll: true });
  }, [reveal, side, uri, info, ordering, display, entries, items, change, across, virtual]);
  const typeAhead = useRef({ key: '', time: 0 });
  function keyboard(e: KeyboardEvent<HTMLDivElement>) {
    if (
      e.nativeEvent.isComposing ||
      e.altKey ||
      e.defaultPrevented ||
      e.target instanceof HTMLInputElement
    )
      return;
    if (onMac && e.metaKey && e.key === 'ArrowUp') return;
    const mod = e.ctrlKey || e.metaKey;
    if (mod || (e.key.length !== 1 && e.key !== 'Shift')) typeAhead.current.key = '';
    if (mod && e.shiftKey && (e.key === 'PageUp' || e.key === 'PageDown')) return;
    const shortcut = mod && e.shiftKey && shortcutView(e);
    if (shortcut) {
      e.preventDefault();
      change({ view: shortcut });
      return;
    }
    if (mod && (e.key === '+' || e.key === '=' || e.key === '-')) {
      e.preventDefault();
      change({ view: stepView(view, e.key !== '-') });
      return;
    }
    const i = activeIndex;
    const item = items[i];
    if (e.key === 'ContextMenu' || (e.key === 'F10' && e.shiftKey)) {
      e.preventDefault();
      if (e.repeat) return;
      const list = e.currentTarget;
      const menu = () => {
        if (!list.isConnected) return;
        const row = i >= 0 ? document.getElementById(`file-${side}-${i}`) : null;
        const target = row ?? list;
        const rect = target.getBoundingClientRect();
        target.dispatchEvent(
          new MouseEvent('contextmenu', {
            bubbles: true,
            cancelable: true,
            clientX: rect.left + 24,
            clientY: rect.top + Math.min(rect.height, 32),
          }),
        );
      };
      if (i >= 0 && !activeVisible) {
        virtual.scrollToIndex(Math.floor(i / across), { align: 'auto' });
        requestAnimationFrame(menu);
      } else menu();
      return;
    }
    if (mod && e.key.toLowerCase() === 'a') {
      e.preventDefault();
      if (!info || ordering) {
        setSelection(cleared());
        setWaitingForAll(true);
      } else setSelection(allItems(items, selection.active));
      return;
    }
    if (waitingForAll) setWaitingForAll(false);
    if ((e.key === 'Enter' || (onMac && e.metaKey && e.key === 'ArrowDown')) && item) {
      e.preventDefault();
      openEntry(side, item, mod && e.key === 'Enter');
      return;
    }
    if (e.key === 'Escape' && (cancelPasteCheck() || cancelCut())) {
      e.preventDefault();
      e.stopPropagation();
      return;
    }
    if (e.key === 'Escape' && (selection.names.size || waitingForAll || selection.active)) {
      e.preventDefault();
      e.stopPropagation();
      setSelection(cleared());
      return;
    }
    if (e.key === ' ' && !mod && item && canPreview(item)) {
      e.preventDefault();
      if (!e.repeat) openPreview(side, item);
      return;
    }
    if (e.key === ' ' && mod && item) {
      e.preventDefault();
      setSelection(pick(items, selection, i, true));
      return;
    }
    if (!items.length) return;
    const page = across * Math.max(1, Math.floor(e.currentTarget.clientHeight / rowHeight));
    const commands: Record<string, number> = {
      Home: 0,
      End: items.length - 1,
      ArrowDown: i < 0 ? 0 : i + across,
      ArrowUp: i - across,
      PageDown: i + page,
      PageUp: i - page,
    };
    if (grid) {
      commands.ArrowLeft = i - 1;
      commands.ArrowRight = i + 1;
    }
    let index = commands[e.key];
    if (index === undefined && !mod && e.key.length === 1 && e.key !== ' ') {
      const now = performance.now();
      const previous = now - typeAhead.current.time > 800 ? '' : typeAhead.current.key;
      const letter = e.key.toLowerCase();
      const cycling = previous === letter;
      const text = (cycling ? letter : previous + letter).normalize('NFC');
      typeAhead.current = { key: text, time: now };
      index = prefixIndex(items, text, cycling ? i + 1 : 0);
      if (index < 0) return;
    }
    if (index === undefined) return;
    e.preventDefault();
    index = Math.max(0, Math.min(items.length - 1, index));
    if (mod && !e.shiftKey) setSelection({ ...selection, active: nameAt(items, index) ?? null });
    else setSelection(pick(items, selection, index, mod && e.shiftKey, e.shiftKey));
    virtual.scrollToIndex(Math.floor(index / across), { align: 'auto' });
  }

  function by(field: Sort) {
    change({ sort: field, desc: sort === field ? !desc : field === 'modified_ms' });
  }
  function clearFilter() {
    setFinding(false);
    change({ filter: '' });
    scroller.current?.focus();
  }
  return (
    <div className={preview ? 'folder-pair with-preview' : 'folder-pair'}>
      <div className="directory" data-directory={side}>
        <div className="file-tools">
          {uri.scheme === 'archive' ? (
            <>
              <button
                className="button button-quiet extract-tools"
                aria-label={selection.names.size ? 'Extract selected' : 'Extract all'}
                title={selection.names.size ? 'Extract selected…' : 'Extract all…'}
                onClick={() =>
                  selection.names.size ? extractSelected(selected(table)) : extractAll(uri)
                }
              >
                <FolderOutput size={16} />
                <span>{selection.names.size ? 'Extract selected' : 'Extract all'}</span>
              </button>
              <button
                className="icon-button file-action"
                title="Copy"
                aria-label="Copy"
                disabled={!selection.names.size}
                onClick={() => void clip(selected(table), false)}
              >
                <Copy size={15} />
              </button>
            </>
          ) : (
            <>
              <button
                className="icon-button"
                title="New folder"
                aria-label="New folder"
                onClick={() => startName(side, table, 'mkdir')}
              >
                <FolderPlus size={16} />
              </button>
              <button
                className="icon-button file-action"
                title="Cut"
                aria-label="Cut"
                disabled={!selection.names.size}
                onClick={() => void clip(selected(table), true)}
              >
                <Scissors size={15} />
              </button>
              <button
                className="icon-button file-action"
                title="Copy"
                aria-label="Copy"
                disabled={!selection.names.size}
                onClick={() => void clip(selected(table), false)}
              >
                <Copy size={15} />
              </button>
              <button
                className="icon-button file-action"
                title="Paste"
                aria-label="Paste"
                onClick={() => void pasteFiles(uri)}
              >
                <ClipboardPaste size={15} />
              </button>
              <button
                className="icon-button file-action"
                title="Move to Trash"
                aria-label="Move to Trash"
                disabled={!selection.names.size}
                onClick={() => void removeFiles(selected(table))}
              >
                <Trash2 size={15} />
              </button>
            </>
          )}
          <span className="status-divider file-action" />
          <button
            type="button"
            className="icon-button"
            title="Refresh (F5)"
            aria-label="Refresh"
            onClick={refresh}
          >
            <RefreshCw size={15} />
          </button>
          <button
            type="button"
            className="icon-button"
            title={`Filter folder (${modifier}Shift+F)`}
            aria-label="Filter folder"
            aria-pressed={finding}
            onClick={() => {
              if (finding) clearFilter();
              else window.dispatchEvent(new CustomEvent('filter-folder', { detail: side }));
            }}
          >
            <Search size={15} />
          </button>
          <button
            type="button"
            className="icon-button"
            title={display.hidden ? 'Hide hidden items' : 'Show hidden items'}
            aria-label="Show hidden items"
            aria-pressed={display.hidden}
            onClick={() => change({ hidden: !display.hidden })}
          >
            {display.hidden ? <Eye size={15} /> : <EyeOff size={15} />}
          </button>
          <div className="file-tools-spacer" />
          {(uri.scheme === 'local' || uri.scheme === 'wsl') && (
            <button
              className="icon-button"
              type="button"
              title="Compare folders or find duplicates"
              aria-label="Folder tools"
              onClick={() => folderReview('compare', side, uri)}
            >
              <FolderSync size={15} />
            </button>
          )}
          <button
            type="button"
            aria-label="Toggle preview pane"
            aria-pressed={preview}
            className="icon-button"
            title="Preview pane (Alt+P)"
            onClick={() => togglePreviewPane(side)}
          >
            <PanelRight size={15} />
          </button>
          {view !== 'details' && (
            <>
              <Dropdown<Sort>
                label="Sort by"
                className="sort-choice"
                value={sort}
                options={columns}
                onChange={by}
              />
              <button
                type="button"
                className="icon-button sort-choice"
                title={desc ? 'Sort ascending' : 'Sort descending'}
                aria-label={desc ? 'Sort ascending' : 'Sort descending'}
                onClick={() => change({ desc: !desc })}
              >
                {desc ? <ArrowDown size={15} /> : <ArrowUp size={15} />}
              </button>
            </>
          )}
          <Dropdown<View>
            label="View"
            value={view}
            options={views}
            onChange={(v) => change({ view: v })}
          />
        </div>
        {finding && (
          <div className="directory-filter">
            <Search size={14} />
            <input
              ref={filter}
              type="search"
              placeholder="Filter names in this folder"
              aria-label="Filter names"
              value={display.filter}
              onChange={(e) => change({ filter: e.target.value })}
              onKeyDown={(e) => {
                if (e.key === 'Escape') {
                  e.stopPropagation();
                  clearFilter();
                }
                if (e.key === 'Enter') scroller.current?.focus();
              }}
            />
            <button
              type="button"
              className="icon-button"
              aria-label="Clear filter"
              onClick={clearFilter}
            >
              <X size={14} />
            </button>
          </div>
        )}
        {view === 'details' && (
          <div className="details-fields file-columns">
            {columns.map(([field, label]) => (
              <button
                type="button"
                key={field}
                onClick={() => by(field)}
                aria-pressed={field === sort}
              >
                {label}
                {field === sort && (desc ? <ArrowDown size={12} /> : <ArrowUp size={12} />)}
              </button>
            ))}
          </div>
        )}
        {naming && (
          <div className="file-name-bar">
            <span>
              {naming.kind === 'mkdir'
                ? 'New folder'
                : naming.kind === 'create'
                  ? 'New file'
                  : 'Rename'}
            </span>
            <NameField key={naming.id} request={naming} />
          </div>
        )}
        <div
          className="file-scroll"
          tabIndex={0}
          ref={scroller}
          role="listbox"
          aria-label={key}
          aria-multiselectable="true"
          onMouseMove={drag.move}
          onMouseUp={drag.up}
          onBlur={() => {
            typeAhead.current.key = '';
          }}
          onMouseDownCapture={() => {
            typeAhead.current.key = '';
            if (waitingForAll) setWaitingForAll(false);
          }}
          onMouseDown={marquee}
          aria-activedescendant={activeVisible ? `file-${side}-${activeIndex}` : undefined}
          onKeyDown={keyboard}
          aria-busy={ordering || (!info && !error)}
        >
          {error ? (
            <div role="alert" className="files-empty">
              <FolderOpen size={28} />
              <strong>{locked ? 'Unlock archive' : 'Can’t read this folder'}</strong>
              <span>{error}</span>
              {locked && uri.scheme === 'archive' && (
                <form
                  className="unlock-archive"
                  onSubmit={(event) => {
                    event.preventDefault();
                    const form = event.currentTarget;
                    rememberPassword(uri, String(new FormData(form).get('password') ?? ''));
                    form.reset();
                    refresh();
                  }}
                >
                  <input
                    type="password"
                    name="password"
                    aria-label="Archive password"
                    placeholder="Archive password"
                    autoComplete="off"
                    required
                  />
                  <button className="button button-primary" type="submit">
                    Unlock
                  </button>
                </form>
              )}
              <button className="button" onClick={refresh}>
                Try again
              </button>
            </div>
          ) : items.length === 0 ? (
            <div role="status" className="files-empty">
              <FolderOpen size={28} />
              <strong>
                {ordering || !info
                  ? 'Loading…'
                  : display.filter
                    ? 'No matching names'
                    : entries.length || info.skipped
                      ? 'No visible items'
                      : 'This folder is empty'}
              </strong>
            </div>
          ) : (
            <div data-file-surface style={{ height: virtual.getTotalSize(), position: 'relative' }}>
              {virtualRows.map((row) => (
                <div
                  className="file-line"
                  key={row.key}
                  style={{
                    height: rowHeight,
                    transform: `translateY(${row.start}px)`,
                    gridTemplateColumns: `repeat(${across},minmax(0,1fr))`,
                  }}
                >
                  {items.slice(row.index * across, (row.index + 1) * across).map((file, offset) => {
                    const index = row.index * across + offset;
                    const Icon = iconFor(file);
                    const icon = (
                      <Icon
                        size={grid ? Math.round(tileWidth * 0.44) : 17}
                        strokeWidth={grid ? 1.15 : 1.55}
                      />
                    );
                    const chosen = selection.names.has(file.name);
                    return (
                      <div
                        key={file.name}
                        id={`file-${side}-${index}`}
                        data-file={index}
                        data-active={index === activeIndex || undefined}
                        data-cut={(cut.size > 0 && cut.has(asPath(file.uri))) || undefined}
                        role="option"
                        aria-selected={chosen}
                        aria-label={file.encrypted ? file.name + ', password protected' : file.name}
                        aria-posinset={index + 1}
                        aria-setsize={items.length}
                        className={`file-item ${grid ? 'file-tile' : view === 'details' ? 'details-fields' : 'file-compact'}${file.hidden ? ' is-hidden' : ''}${file.is_dir ? ' folder' : ''}`}
                        title={file.name}
                        onMouseDown={(e) => {
                          if (e.button === 2 && chosen) return;
                          if (e.button !== 0 && e.button !== 2) return;
                          scroller.current?.focus({ preventScroll: true });
                          if (drag.down(e, index, file)) return;
                          setSelection(
                            pick(items, selection, index, e.ctrlKey || e.metaKey, e.shiftKey),
                          );
                        }}
                        onDoubleClick={(e) =>
                          e.altKey ? showProperties([file], uri) : openEntry(side, file)
                        }
                        onAuxClick={(e) => {
                          if (e.button === 1 && file.is_dir) openEntry(side, file, true);
                        }}
                      >
                        <span className="item-primary">
                          {grid && thumbnails && thumbnailCandidate(file) ? (
                            <Thumbnail file={file} width={tileWidth}>
                              {icon}
                            </Thumbnail>
                          ) : (
                            icon
                          )}
                          <span>{file.name}</span>
                          {file.is_symlink && <Link2 size={12} />}
                          {file.online_only && <Cloud size={13} />}
                          {file.encrypted && <LockKeyhole size={13} aria-hidden />}
                        </span>
                        {view === 'details' && (
                          <>
                            <span>{formatDateTime(file.modified_ms)}</span>
                            <span>{fileType(file)}</span>
                            <span>{file.is_dir ? '' : formatBytes(file.size)}</span>
                          </>
                        )}
                      </div>
                    );
                  })}
                </div>
              ))}
            </div>
          )}
        </div>
        {!error && (
          <div className="folder-count" role="status">
            {uri.scheme === 'archive' && remembered && (
              <button
                type="button"
                className="button button-quiet"
                onClick={() => {
                  rememberPassword(uri, '');
                  refresh();
                }}
              >
                Forget password
              </button>
            )}
            <span>{ordering ? 'Sorting…' : info ? plural(items.length, 'item') : 'Loading…'}</span>
            {info && !ordering && entries.length > items.length && (
              <span>{plural(entries.length - items.length, 'item')} hidden</span>
            )}
            {ambiguous > 0 && (
              <button
                type="button"
                className="button button-quiet"
                title="Give items with the same name distinct names in the cloud service, then refresh."
                onClick={() =>
                  toast.info(
                    'Some cloud items share a path. Give them distinct names in the provider’s app, then refresh this folder.',
                  )
                }
              >
                {plural(ambiguous, 'item')} hidden · duplicate names
              </button>
            )}
            {unreadable > 0 && <span>{unreadable} unreadable</span>}
            {waitingForAll && !error && <span>Selecting all…</span>}
            {selection.names.size > 0 && (
              <button
                type="button"
                className="selection-details"
                title="Show selection properties"
                onClick={() => showProperties(selected(table), uri)}
              >
                {selection.names.size.toLocaleString()} selected
                {selectionBytes != null && ` · ${formatBytes(selectionBytes)}`}
              </button>
            )}
          </div>
        )}
      </div>
      {preview && <PreviewPane side={side} file={items[activeIndex]} />}
    </div>
  );
});
