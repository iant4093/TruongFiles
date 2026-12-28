import './theme/themes';
import React from 'react';
import ReactDOM from 'react-dom/client';
import { App } from './App';
import { ErrorBoundary } from './components/ErrorBoundary';
import './styles/theme.css';
import './styles/motion.css';
import './styles/files.css';
import './styles/browser.css';
import './styles/tools.css';
import './blockPrint';
import { installMotion } from './lib/motion';
import { installAppShell } from './lib/appShell';
import { loadFolderOptions } from './store/folderOptions';
import { loadAppSettings } from './lib/appSettings';
import { bootstrap, describeError } from './lib/ipc';
import { persistLayout, restore, useWorkspace } from './store/panesStore';
import { toast } from './store/feedback';

installMotion();
// The workspace owns Ctrl+W, search, tab selection and the window title.
installAppShell({ appName: 'TruongFiles', workspace: true });

async function start() {
  try {
    const [, { layout, places, updates }] = await Promise.all([loadAppSettings(), bootstrap()]);
    const stopOptions = loadFolderOptions();
    if (import.meta.hot) import.meta.hot.dispose(stopOptions);
    useWorkspace.setState({ ...restore(layout, places), places, updates });
    const unsubscribe = persistLayout();
    if (import.meta.hot) import.meta.hot.dispose(unsubscribe);
  } catch (e) {
    // Keep the shell usable, but don't overwrite a session we couldn't read.
    toast.error(describeError(e), 'Could not restore this window');
  }
  ReactDOM.createRoot(document.getElementById('root')!).render(
    <React.StrictMode>
      <ErrorBoundary>
        <App />
      </ErrorBoundary>
    </React.StrictMode>,
  );
}

void start();
