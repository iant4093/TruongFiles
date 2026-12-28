import { defineConfig, type Plugin } from 'vite';
import react from '@vitejs/plugin-react';
import tailwindcss from '@tailwindcss/vite';
import { resolve } from 'node:path';
import { readFileSync, readdirSync } from 'node:fs';

// Keep PDF.js fonts and character maps offline. Vite packages the worker
// separately via ?url. No document or filename goes to a hosted PDF viewer.
const pdfAssets: Plugin = {
  name: 'offline-pdf-assets',
  apply: 'build',
  generateBundle() {
    this.emitFile({
      type: 'asset',
      fileName: 'pdf-assets/LICENSE',
      source: readFileSync(resolve(__dirname, 'node_modules/pdfjs-dist/LICENSE')),
    });
    for (const folder of ['cmaps', 'standard_fonts', 'iccs', 'wasm']) {
      const root = resolve(__dirname, 'node_modules/pdfjs-dist', folder);
      for (const entry of readdirSync(root, { withFileTypes: true })) {
        if (!entry.isFile()) continue;
        this.emitFile({
          type: 'asset',
          fileName: `pdf-assets/${folder}/${entry.name}`,
          source: readFileSync(resolve(root, entry.name)),
        });
      }
    }
  },
};

// Keep the heavy optional viewers out of the initial parse, even if a new
// static import bypasses a React.lazy boundary through a shared module.
const checkStartup: Plugin = {
  name: 'startup-bundle',
  apply: 'build',
  enforce: 'post',
  generateBundle(_, bundle) {
    const loaded = new Set<string>();
    let size = 0;
    function collect(file: string) {
      const part = bundle[file];
      if (!part || part.type !== 'chunk' || loaded.has(file)) return;
      loaded.add(file);
      size += Buffer.byteLength(part.code);
      const expensive = Object.keys(part.modules).find((id) =>
        /node_modules\/(?:pdfjs-dist|@codemirror|@xterm)\//.test(id),
      );
      if (expensive) throw new Error(`Load ${expensive} only when its viewer opens.`);
      part.imports.forEach(collect);
    }
    for (const part of Object.values(bundle)) {
      if (part.type === 'chunk' && part.isEntry) collect(part.fileName);
    }
    if (size > 600_000)
      this.warn(
        `Main and tray startup scripts have grown to ${Math.ceil(size / 1000)} kB combined.`,
      );
  },
};

export default defineConfig({
  plugins: [react(), tailwindcss(), pdfAssets, checkStartup],
  clearScreen: false,
  server: {
    port: 1740,
    strictPort: true,
    watch: {
      ignored: ['**/src-tauri/**', '**/crates/**', '**/target/**'],
    },
  },
  build: {
    target: ['es2022', 'chrome110', 'safari16'],
    // The on-demand PDF.js legacy reader is ~512 kB before gzip. Keep
    // its extra WebKit compatibility code available for offline previews.
    chunkSizeWarningLimit: 525,
    rollupOptions: {
      input: {
        main: resolve(__dirname, 'index.html'),
        tray: resolve(__dirname, 'tray.html'),
      },
    },
  },
});
