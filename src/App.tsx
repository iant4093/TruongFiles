import { ReviewDialog } from './components/modals/ReviewDialog';
import { useReview } from './store/review';
import { useBatch } from './store/batchRename';
import { BatchRename } from './components/modals/BatchRename';
import { usePreview } from './store/preview';
import { PreviewOverlay } from './components/preview/Preview';
import { useConvert } from './store/convert';
import { ConvertDialog } from './components/modals/ConvertDialog';
import { useStorage } from './store/storage';
import { StorageView } from './components/storage/StorageView';
import { useCloud, useCloudEvents } from './store/cloud';
import { CloudWizard } from './components/cloud/Cloud';
import { UnsavedDialog } from './components/modals/UnsavedDialog';
import { useEditorEvents, currentEditor, useEditors } from './store/editorStore';
import { useArchive } from './store/archive';
import { ArchivePasswordDialog } from './components/modals/ArchivePasswordDialog';
import { ArchiveDialog } from './components/modals/ArchiveDialog';
import { useIndex, useIndexEvents } from './store/search';
import { IndexPanel } from './components/search/IndexPanel';
import { useFileDrops } from './lib/fileDrag';
import { LibraryDialog } from './components/sidebar/Library';
import { useLibrary, useLibraryEvents } from './store/library';
import { useEffect, type CSSProperties } from 'react';
import { ArrowLeft } from 'lucide-react';
import { BrowserPane } from './components/browser/BrowserPane';
import { PlacesSidebar } from './components/sidebar/PlacesSidebar';
import { ResizeHandle } from './components/ResizeHandle';
import { ToolDrawer } from './components/drawer/ToolDrawer';
import { WorkspaceDialog } from './components/browser/WorkspaceDialog';
import { workspaceMenu } from './components/browser/workspaceMenu';
import { FeedbackHost } from './components/Feedback';
import { ContextMenuHost } from './components/ContextMenu';
import { UpdateNotice } from './components/UpdateNotice';
import { WhatsNewNotice } from './components/WhatsNewNotice';
import {
  WindowsCaptionButtons,
  ensureWindowStateWatcher,
  isWindowsPlatform,
} from './components/WindowControls';
import { SettingsPage } from './pages/SettingsPage';
import { toast } from './store/feedback';
import { useWorkspace, current, paneAt } from './store/panesStore';
import { useUI } from './store/uiStore';
import { useShortcuts } from './lib/shortcuts';
import { locationName, onMac } from './lib/vfsUri';
import { checkUpdate, native, setTitle } from './lib/ipc';
import { useBrowser } from './store/browser';
import { useJobEvents } from './store/jobsStore';
import { FileDialogs } from './components/modals/FileDialogs';
import { useCutSelection } from './store/fileActions';

export function App() {
  const s = useWorkspace();
  const overlay = useUI((u) => u.overlay);
  const caption = native() && isWindowsPlatform();
  const editorTitle = useEditors((e) => {
    const editor = currentEditor(s.focused, e);
    return editor ? (editor.dirty ? '● ' : '') + editor.name : null;
  });
  const title = s.settings
    ? 'Settings'
    : (editorTitle ?? locationName(current(paneAt(s, s.focused)).uri, s.places));
  useShortcuts();
  useEditorEvents();
  const review = useReview((s) => s.start);
  const batch = useBatch((s) => s.files);
  const viewing = usePreview((s) => s.current);
  const conversion = useConvert((s) => !!s.plan);
  const archivePlan = useArchive((s) => s.plan);
  const libraryDialog = useLibrary((state) => state.dialog);
  useLibraryEvents();
  useCloudEvents();
  const storage = useStorage((st) => !!st.request);
  const wizard = useCloud((st) => st.wizard);
  useFileDrops();
  useIndexEvents();
  const indexOpen = useIndex((st) => st.dialog);
  useJobEvents();
  useCutSelection();
  useEffect(() => {
    if (native()) void useBrowser.getState().load();
  }, []);
  useEffect(() => {
    if (!native()) return;
    ensureWindowStateWatcher();
    if (caption) {
      document.documentElement.classList.add('tauri-frameless');
      document.body.classList.add('tauri-transparent');
    }
  }, [caption]);
  useEffect(() => {
    setTitle(title + ' · TruongFiles');
  }, [title]);
  const frame = [
    'app-window-frame studio-shell file-shell',
    onMac ? 'native-titlebar' : '',
    caption ? 'windows-caption' : '',
    s.sidebar ? 'with-sidebar' : 'no-sidebar',
    s.split && !s.settings ? 'is-split' : '',
  ].join(' ');
  return (
    <div
      className={frame}
      style={{ '--nav-width': s.width + 'px', '--split-at': s.ratio + '%' } as CSSProperties}
    >
      {s.sidebar && (
        <>
          <PlacesSidebar />
          <ResizeHandle
            label="Sidebar width"
            value={s.width}
            min={168}
            max={340}
            reset={212}
            onChange={(width) => s.patch({ width })}
          />
        </>
      )}
      <main className="workspace">
        {s.settings ? (
          <>
            <header className="file-titlebar settings-bar" data-tauri-drag-region>
              <button
                type="button"
                className="button button-quiet"
                onClick={() => s.patch({ settings: false })}
              >
                <ArrowLeft size={15} />
                Back to files
              </button>
              {caption && <WindowsCaptionButtons />}
            </header>
            <div className="content-viewport">
              <SettingsPage />
            </div>
          </>
        ) : (
          <>
            <div className="files-stage">
              <BrowserPane side="left" />
              {s.split && (
                <>
                  <ResizeHandle
                    label="Pane divider"
                    percent
                    value={s.ratio}
                    min={25}
                    max={75}
                    reset={50}
                    onChange={(ratio) => s.patch({ ratio })}
                  />
                  <BrowserPane side="right" />
                </>
              )}
            </div>
          </>
        )}
        <ToolDrawer />
      </main>
      <FeedbackHost floatingToasts={!s.sidebar} />
      <ContextMenuHost appItems={workspaceMenu} onError={(err, title) => toast.error(err, title)} />
      {overlay && <WorkspaceDialog />}
      <FileDialogs />
      {storage && <StorageView />}
      {wizard && <CloudWizard side={wizard} />}
      <UnsavedDialog />
      {archivePlan && <ArchiveDialog />}
      {conversion && <ConvertDialog />}
      {batch && <BatchRename files={batch} />}
      {review && <ReviewDialog start={review} />}
      {viewing && <PreviewOverlay viewing={viewing} />}
      {indexOpen && <IndexPanel />}
      {libraryDialog && <LibraryDialog />}
      <ArchivePasswordDialog />
      <WhatsNewNotice appName="TruongFiles" />
      <UpdateNotice
        appName="TruongFiles"
        enabled={s.updates}
        hidden={s.settings}
        check={checkUpdate}
        onView={() => s.patch({ settings: true })}
      />
    </div>
  );
}
