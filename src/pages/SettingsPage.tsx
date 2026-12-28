import { indexFolders, useIndex } from '../store/search';
import React from 'react';
import { getVersion } from '@tauri-apps/api/app';
import { setFolderOptions, useFolderOptions, views } from '../store/folderOptions';
import { SectionTitle, ToggleRow, ViewHeader } from '../components/ui';
import { Dropdown } from '../components/Dropdown';
import { getSetting, setSetting } from '../lib/appSettings';
import { useWorkspace } from '../store/panesStore';
import { onMac } from '../lib/vfsUri';
import { useUI } from '../store/uiStore';
import { Keyboard } from 'lucide-react';
import { ThemePicker } from '../theme/ThemePicker';
import { UpdateSettingsCard } from '../components/UpdateSettingsCard';
import { AboutCard } from '../components/AboutCard';
import { toast } from '../store/feedback';

type CloseBehavior = 'automatic' | 'tray' | 'quit';

export const SettingsPage: React.FC = () => {
  const browsing = useFolderOptions();
  const sources = useIndex((s) => s.sources);
  const updates = useWorkspace((s) => s.updates);
  const show = useUI((s) => s.show);
  const [behavior, setBehavior] = React.useState<CloseBehavior>(() =>
    getSetting('closeBehavior', 'automatic'),
  );
  const [version, setVersion] = React.useState('');
  React.useEffect(() => {
    if ('__TAURI_INTERNALS__' in window) void getVersion().then(setVersion);
  }, []);
  const onError = (err: unknown, title: string) => toast.error(err, title);
  return (
    <div className="view settings-view">
      <ViewHeader
        title="Settings"
        actions={
          <button type="button" className="button" onClick={() => show('shortcuts')}>
            <Keyboard size={16} />
            Keyboard shortcuts
          </button>
        }
      />
      <SectionTitle>Browsing</SectionTitle>
      <div className="card card-body">
        <div className="row-between" style={{ marginBottom: 16 }}>
          <div>
            Default folder view
            <div className="toggle-description">
              Applies when you open a folder without a saved view.
            </div>
          </div>
          <Dropdown
            label="Default folder view"
            value={browsing.view}
            options={views}
            onChange={(view) => setFolderOptions({ view })}
          />
        </div>
        <ToggleRow
          label="Show thumbnails"
          description="Preview local pictures and videos in icon and gallery views."
          checked={browsing.thumbnails}
          onChange={(thumbnails) => setFolderOptions({ thumbnails })}
        />
        <ToggleRow
          label="Remember folder views"
          description="Save layout, sorting and hidden items for up to 40 folders you customize. Turning this off clears saved views."
          checked={browsing.remember}
          onChange={(remember) => setFolderOptions({ remember })}
        />
        {browsing.saved.length > 0 && (
          <button className="button" onClick={() => setFolderOptions({ saved: [] })}>
            Clear saved views ({browsing.saved.length})
          </button>
        )}
      </div>
      <SectionTitle>File search</SectionTitle>
      <div className="card card-body row-between">
        <div>
          Indexed folders
          <div className="toggle-description">
            {sources.reduce((n, s) => n + s.count, 0).toLocaleString()} entries ·{' '}
            {sources.filter((s) => s.scanning).length} scanning
          </div>
        </div>
        <button className="button" onClick={indexFolders}>
          Search folders
        </button>
      </div>
      <SectionTitle>Window behavior</SectionTitle>
      <div className="card card-body row-between">
        <div>
          <div>When the last window closes</div>
          <div className="toggle-description">
            {behavior === 'automatic'
              ? onMac
                ? 'Keep the app available in the menu bar.'
                : 'Quit when idle. Keep running during transfers and updates.'
              : behavior === 'tray'
                ? 'Keep the app open in the background.'
                : 'Ask before interrupting active work.'}
          </div>
        </div>
        <Dropdown<CloseBehavior>
          label="When the last window closes"
          value={behavior}
          options={[
            ['automatic', 'Automatic'],
            ['tray', onMac ? 'Stay in menu bar' : 'Stay in tray'],
            ['quit', 'Quit'],
          ]}
          onChange={(next) => {
            setBehavior(next);
            setSetting('closeBehavior', next, { now: true });
          }}
        />
      </div>
      <SectionTitle>Theme</SectionTitle>
      <ThemePicker />
      <SectionTitle>Updates</SectionTitle>
      {updates ? (
        <UpdateSettingsCard
          appName="TruongFiles"
          currentVersion={version}
          releasesUrl="https://github.com/iant4093/TruongFiles/releases"
          onError={onError}
          autoUpdate
        />
      ) : (
        <div className="card card-body muted">Updates are disabled for this development build.</div>
      )}
      <SectionTitle>About</SectionTitle>
      <AboutCard onError={onError} />
    </div>
  );
};
