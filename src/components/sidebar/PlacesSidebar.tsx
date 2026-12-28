import { useCloud, cloudRoot } from '../../store/cloud';
import { activateEditor } from '../../store/editorStore';
import { Branch, SavedWorkspaces } from './Library';
import { useLibrary } from '../../store/library';
import { Keyboard, Settings, PanelLeftClose } from 'lucide-react';
import {
  address,
  folders,
  locationName,
  modifier,
  onMac,
  place,
  same,
  type Location,
} from '../../lib/vfsUri';
import { current, paneAt, useWorkspace } from '../../store/panesStore';
import { useUI } from '../../store/uiStore';
import { Fold, locationIcon } from '../browser/Locations';
import { StatusBanner } from '../Feedback';
import { useBrowser } from '../../store/browser';

export function PlacesSidebar() {
  const s = useWorkspace();
  const accounts = useCloud((state) => state.accounts);
  const pins = useLibrary((state) => state.favorites);
  const drives = useBrowser((state) => state.volumes);
  const show = useUI((state) => state.show);
  const active = current(paneAt(s, s.focused)).uri;
  const row = (uri: Location, label = locationName(uri, s.places)) => {
    const Icon = locationIcon(uri, s.places);
    const selected = !s.settings && same(active, uri);
    const path = address(uri, s.places);
    return (
      <button
        key={label}
        type="button"
        className={`nav-item${selected ? ' is-active' : ''}`}
        aria-current={selected ? 'page' : undefined}
        title={path}
        data-location={path}
        onAuxClick={(e) => {
          if (e.button === 1) s.open(s.focused, uri);
        }}
        onClick={(e) => {
          activateEditor(s.focused, null);
          if (e.ctrlKey || e.metaKey) s.open(s.focused, uri);
          else s.navigate(s.focused, uri);
        }}
      >
        <Icon size={16} strokeWidth={1.65} />
        <span>{label}</span>
      </button>
    );
  };
  return (
    <aside className="app-sidebar files-sidebar">
      {onMac && <div className="sidebar-titlebar" data-tauri-drag-region />}
      <div className="app-brand" data-tauri-drag-region>
        <img src="/app-icon.png" width="26" height="26" alt="" />
        <span data-tauri-drag-region>TruongFiles</span>
        <button
          type="button"
          className="icon-button tw:ml-auto"
          title={`Hide sidebar (${modifier}B)`}
          aria-label="Hide sidebar"
          onClick={() => s.patch({ sidebar: false })}
        >
          <PanelLeftClose size={16} />
        </button>
      </div>
      <nav className="sidebar-nav" aria-label="File navigation">
        <div className="sidebar-scroll">
          {row(place('home'))}
          <Fold id="favorites" title="Favorites" />
          {!s.folded.includes('favorites') &&
            pins.map((pin) => <Branch key={pin.id} uri={pin.uri} label={pin.label} />)}
          {!s.folded.includes('favorites') &&
            s.places.shortcuts
              .filter((x) => !pins.some((pin) => same(pin.uri, x.uri)))
              .map(({ id, uri }) => row(uri, folders[id]))}
          <Fold id="locations" title="Locations" />
          {!s.folded.includes('locations') && (
            <>
              {row(place('computer'))}
              <div className="drive-links">
                {drives.map((d) => (
                  <Branch key={address(d.uri, s.places)} drive uri={d.uri} label={d.name} />
                ))}
              </div>
              {row(place('network'))}
              {row(place('cloud'))}
              {accounts.length > 0 && (
                <div className="drive-links">
                  {accounts.map((account) => (
                    <Branch key={account.name} uri={cloudRoot(account.name)} label={account.name} />
                  ))}
                </div>
              )}
              {s.places.computer === 'This PC' && row(place('linux'))}
            </>
          )}
          <SavedWorkspaces />
        </div>
        <StatusBanner />
        <div className="sidebar-foot">
          <button
            type="button"
            className={`nav-item${s.settings ? ' is-active' : ''}`}
            aria-current={s.settings ? 'page' : undefined}
            onClick={() => s.patch({ settings: !s.settings })}
            title={`Settings (${modifier},)`}
          >
            <Settings size={16} strokeWidth={1.65} />
            <span>Settings</span>
          </button>
          <button
            type="button"
            className="icon-button"
            aria-label="Keyboard shortcuts"
            title={`Keyboard shortcuts (${modifier}/)`}
            onClick={() => show('shortcuts')}
          >
            <Keyboard size={17} />
          </button>
        </div>
      </nav>
    </aside>
  );
}
