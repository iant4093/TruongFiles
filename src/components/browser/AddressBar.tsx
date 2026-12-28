import { Dropdown } from '../Dropdown';
import { addressSuggestions, directoryAddress, resolveAddress } from '../../lib/address';
import { describeError } from '../../lib/ipc';
import { useBrowser } from '../../store/browser';
import { stat, type FileEntry } from '../../lib/files';
import { useLibrary } from '../../store/library';
import { search } from '../../store/search';
import { useId, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { ArrowLeft, ArrowRight, ArrowUp, ChevronRight, Search } from 'lucide-react';
import { address, breadcrumbs, modifier, parentOf, same, type Location } from '../../lib/vfsUri';
import { useUI } from '../../store/uiStore';
import { useWorkspace, type Side, type Tab } from '../../store/panesStore';
import { locationIcon } from './Locations';

function Editor({ uri, side }: { uri: Location; side: Side }) {
  const { places, navigate, recent } = useWorkspace();
  const edit = useUI((s) => s.edit);
  const [error, setError] = useState('');
  const invalid = !!error;
  const [checking, setChecking] = useState(false);
  const check = useRef(0);
  function cancelCheck() {
    check.current++;
    setChecking(false);
  }
  const [value, setValue] = useState(() => address(uri, places));
  const [opened, setOpened] = useState(false);
  const [active, setActive] = useState(-1);
  const ref = useRef<HTMLInputElement>(null);
  const id = useId();
  const favorites = useLibrary((s) => s.favorites);
  const volumes = useBrowser((s) => s.volumes);
  const entries = useBrowser((s) => s[side]?.items);
  const options = useMemo(
    () =>
      opened && !invalid
        ? addressSuggestions(value, {
            current: uri,
            places,
            favorites,
            recent,
            volumes,
            visible: entries ?? [],
          })
        : [],
    [value, uri, places, favorites, recent, volumes, entries, opened, invalid],
  );
  const index = Math.min(options.length - 1, active);
  const selected = options[index];
  useLayoutEffect(() => {
    ref.current?.focus();
    ref.current?.select();
  }, []);
  useLayoutEffect(() => {
    if (selected) document.getElementById(`${id}-${index}`)?.scrollIntoView?.({ block: 'nearest' });
  }, [selected, index, id]);
  function jump(destination: Location | null, knownFolder = false) {
    if (!destination) {
      setError('Enter a path or a location such as Home.');
      return;
    }
    const table = useBrowser.getState()[side];
    if (same(destination, uri)) {
      edit(null);
      table?.focus();
      return;
    }
    const parent = parentOf(destination, places);
    function finish(target: Location, item?: FileEntry) {
      edit(null);
      if (item && !item.is_dir && parent && parent.scheme !== 'place') {
        if (
          !item.online_only &&
          item.is_archive &&
          (item.uri.scheme === 'local' || item.uri.scheme === 'wsl')
        ) {
          navigate(side, { scheme: 'archive', outer: item.uri, inner_path: '' });
        } else {
          // Pasting a path must never launch a document or execute a program.
          useBrowser.setState({ reveal: { side, uri: parent, name: item.name } });
          navigate(side, parent);
        }
        return;
      }
      navigate(side, target);
    }
    if (knownFolder || destination.scheme === 'place' || !parent || parent.scheme === 'place') {
      finish(destination);
      return;
    }
    const cached =
      table && same(table.uri, parent)
        ? table.items.find((file) => same(file.uri, destination))
        : undefined;
    if (cached) {
      finish(destination, cached);
      return;
    }
    // Probe an uncached path only on submission. A slow filesystem may
    // reply after the user has edited the text or switched tabs.
    if (checking) return;
    const request = ++check.current;
    const input = ref.current;
    setError('');
    setChecking(true);
    setOpened(false);
    const live = () => input && ref.current === input && request === check.current;
    void stat(destination).then(
      (item) => {
        if (live()) finish(destination, item);
      },
      (problem: unknown) => {
        if (!live()) return;
        setChecking(false);
        const code =
          problem && typeof problem === 'object' && 'code' in problem ? problem.code : null;
        if (code === 'password_required' && destination.scheme === 'archive') {
          finish(destination);
          return;
        }
        setError(
          code === 'not_found'
            ? 'Path not found. Check the spelling or choose another folder.'
            : code === 'permission_denied'
              ? 'Access denied. Choose a folder you can open.'
              : describeError(problem) || 'This path is unavailable.',
        );
      },
    );
  }
  return (
    <form
      className="address-form"
      onSubmit={(e) => {
        e.preventDefault();
        jump(selected?.uri ?? resolveAddress(value, uri, places), !!selected);
      }}
    >
      <input
        ref={ref}
        className="address-input"
        data-address-input
        role="combobox"
        aria-label="Address"
        autoComplete="off"
        spellCheck={false}
        aria-autocomplete="list"
        aria-expanded={options.length > 0}
        aria-controls={options.length ? id : undefined}
        aria-activedescendant={selected ? `${id}-${index}` : undefined}
        aria-busy={checking}
        aria-invalid={invalid}
        aria-describedby={invalid ? id + '-error' : undefined}
        value={value}
        onChange={(e) => {
          cancelCheck();
          setValue(e.target.value);
          setError('');
          setOpened(true);
          setActive(-1);
        }}
        onKeyDown={(e) => {
          if (e.nativeEvent.isComposing) return;
          if (e.key !== 'Enter' && checking) cancelCheck();
          if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
            e.preventDefault();
            e.stopPropagation();
            setError('');
            setOpened(true);
            if (!options.length) setActive(e.key === 'ArrowDown' ? 0 : 7);
            else if (e.key === 'ArrowDown') setActive((index + 1) % options.length);
            else setActive(index <= 0 ? options.length - 1 : index - 1);
          } else if (e.key === 'Tab' && !e.shiftKey && !e.ctrlKey && options.length) {
            const path = directoryAddress((selected ?? options[0]).uri, places);
            if (path !== value) {
              e.preventDefault();
              setValue(path);
              setActive(-1);
              setOpened(false);
            }
          } else if (e.key === 'Enter' && selected) {
            e.preventDefault();
            jump(selected.uri, true);
          } else if (e.key === 'Escape') {
            e.preventDefault();
            e.stopPropagation();
            edit(null);
            useBrowser.getState()[side]?.focus();
          } else if (
            (e.key.toLowerCase() === 'l' && (e.ctrlKey || e.metaKey)) ||
            (e.key.toLowerCase() === 'd' && e.altKey)
          ) {
            e.preventDefault();
            setOpened(false);
            ref.current?.select();
          }
        }}
        onBlur={() => {
          cancelCheck();
          edit(null);
        }}
      />
      {checking && (
        <span role="status" aria-label="Checking path" className="spinner address-spinner" />
      )}
      {options.length > 0 && (
        <ul id={id} className="address-suggestions" role="listbox" aria-label="Suggested folders">
          {options.map((option, i) => {
            const Icon = locationIcon(option.uri, places);
            return (
              <li
                key={option.path}
                id={`${id}-${i}`}
                role="option"
                title={option.path}
                aria-selected={i === index}
                onMouseDown={(e) => e.preventDefault()}
                onClick={() => jump(option.uri, true)}
              >
                <Icon size={15} aria-hidden />
                <span>{option.label}</span>
                {option.path !== option.label && <small>{option.path}</small>}
              </li>
            );
          })}
        </ul>
      )}
      {invalid && (
        <span id={id + '-error'} className="address-error" role="alert">
          {error}
        </span>
      )}
    </form>
  );
}

function Crumbs({ uri, side }: { uri: Location; side: Side }) {
  const { places, navigate } = useWorkspace();
  const edit = useUI((s) => s.edit);
  const items = breadcrumbs(uri, places);
  const Icon = locationIcon(items[0].uri, places);
  const track = useRef<HTMLDivElement>(null);
  const [first, setFirst] = useState(0);
  useLayoutEffect(() => {
    const el = track.current;
    if (!el) return;
    // Keep full folder names at both ends. Clipped parents remain available
    // through one dropdown instead of leaving a partial word at the edge.
    const showEnd = () => {
      if (!el.clientWidth) return;
      const crumbs = el.querySelectorAll<HTMLElement>('.crumb');
      const available = el.clientWidth - 14 - 26;
      const widths = Array.from(crumbs, (c) => c.getBoundingClientRect().width);
      if (widths.reduce((a, b) => a + b, 0) + 20 <= available) {
        setFirst(0);
        return;
      }
      let remaining = available - 28;
      let start = widths.length - 1;
      remaining -= widths[start];
      while (start > 1 && remaining >= widths[start - 1]) remaining -= widths[--start];
      setFirst(Math.max(0, start));
    };
    showEnd();
    if (typeof ResizeObserver === 'undefined') return;
    const observer = new ResizeObserver(showEnd);
    observer.observe(el);
    return () => observer.disconnect();
  }, [uri, places]);
  return (
    <div className="address-track" ref={track}>
      {first > 0 ? (
        <Dropdown<number>
          className="ancestor-list"
          label="Parent folders"
          placeholder="…"
          value={-1}
          options={items
            .slice(0, first)
            .map(({ label }, i) => [i, label] as const)
            .reverse()}
          onChange={(i) => navigate(side, items[i].uri)}
        />
      ) : (
        <Icon size={15} strokeWidth={1.65} className="address-icon" />
      )}
      {items.map(({ label, uri: target }, i) => {
        const last = i === items.length - 1;
        return (
          <span
            className="crumb"
            data-folded={i < first || undefined}
            data-only={(i === first && last) || undefined}
            inert={i < first}
            key={i}
          >
            {i > 0 && <ChevronRight size={13} strokeWidth={1.6} />}
            <button
              type="button"
              onClick={() => (last ? edit(side) : navigate(side, target))}
              title={last ? `Edit address (${modifier}L)` : address(target, places)}
              aria-current={last ? 'location' : undefined}
              data-location={address(target, places)}
            >
              {label}
            </button>
          </span>
        );
      })}
      <button
        type="button"
        className="address-space"
        data-location={address(uri, places)}
        onClick={() => edit(side)}
        title={address(uri, places)}
        aria-label="Edit address"
      />
    </div>
  );
}

export function AddressBar({ tab, side }: { tab: Tab; side: Side }) {
  const { go, navigate, places } = useWorkspace();
  const { editing } = useUI();
  const parent = parentOf(tab.uri, places);
  return (
    <div className="address-toolbar">
      <div className="history-buttons">
        <button
          type="button"
          className="icon-button"
          aria-label="Back"
          title="Back"
          disabled={!tab.past.length}
          onClick={() => go(side, 'past')}
        >
          <ArrowLeft size={17} />
        </button>
        <button
          type="button"
          className="icon-button"
          aria-label="Forward"
          title="Forward"
          disabled={!tab.future.length}
          onClick={() => go(side, 'future')}
        >
          <ArrowRight size={17} />
        </button>
        <button
          type="button"
          className="icon-button"
          aria-label="Up"
          title="Parent folder"
          disabled={!parent}
          onClick={() => parent && navigate(side, parent)}
        >
          <ArrowUp size={17} />
        </button>
      </div>
      <div className="address-box">
        {editing === side ? (
          <Editor key={tab.id + address(tab.uri, places)} side={side} uri={tab.uri} />
        ) : (
          <Crumbs uri={tab.uri} side={side} />
        )}
      </div>
      <button
        type="button"
        className="location-search"
        onClick={() => search()}
        title={`Find location (${modifier}K)`}
        aria-label="Find location"
      >
        <Search size={15} />
        <span>Search files</span>
        <kbd>{modifier}K</kbd>
      </button>
    </div>
  );
}
