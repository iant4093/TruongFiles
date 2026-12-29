<div align="center">

<img src="public/app-icon.png" width="96" alt="TruongFiles app icon">

# TruongFiles

A file manager for Mac and Windows with split panes, tabs, fast search and built-in tools for archives, previews and conversions.

[![CI](https://github.com/iant4093/TruongFiles/actions/workflows/ci.yml/badge.svg)](https://github.com/iant4093/TruongFiles/actions/workflows/ci.yml)
![Platforms](https://img.shields.io/badge/macOS_(Apple_Silicon)_%7C_Windows_x64-555555)

</div>

TruongFiles browses local folders, network shares, WSL, archives and cloud accounts in one window. Files stay on your computer, no account is needed, and it checks what is about to be replaced or deleted before it touches anything. The first installers aren't published yet; until then, build it from source below.

## Screenshots

<table>
  <tr>
    <td width="50%"><img src="docs/screenshots/1-split-panes.webp" alt="Two folders side by side with tabs and details"><p align="center"><sub><b>Split Panes</b></sub></p></td>
    <td width="50%"><img src="docs/screenshots/2-quick-preview.webp" alt="Full-size photo preview opened with the space bar"><p align="center"><sub><b>Quick Preview</b></sub></p></td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/screenshots/3-storage.webp" alt="Treemap showing which folders use the most space"><p align="center"><sub><b>Storage Usage</b></sub></p></td>
    <td width="50%"><img src="docs/screenshots/4-editor-terminal.webp" alt="Markdown file in the editor above a PowerShell terminal"><p align="center"><sub><b>Editor and Terminal</b></sub></p></td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/screenshots/5-convert.webp" alt="Converting a photo to WebP with quality and size options"><p align="center"><sub><b>Convert Files</b></sub></p></td>
    <td width="50%"><img src="docs/screenshots/6-settings.webp" alt="Browsing, search, window and theme settings"><p align="center"><sub><b>Settings</b></sub></p></td>
  </tr>
</table>

## Features

- **Panes and tabs:** split the window, drag tabs and files between panes, pin a workspace, and get everything back on the next launch.
- **Search:** find names, sizes, dates and text (`ext:pdf`, `size:>5mb`, `content:receipt`) in folders you choose to index, or scan any folder on demand (SQLite, `*` patterns, accents ignored).
- **Safe file operations:** compare both files before a replace, undo renames and moves, batch rename with a preview, and delete to the Trash or Recycle Bin.
- **Folder tools:** compare and copy changes between two folders, find duplicates by SHA-256, and see what fills a drive as a list or treemap.
- **Preview and convert:** press Space for pictures, camera RAW, PDF, text, audio and video; convert pictures, video, audio, tables and Markdown offline (`FFmpeg`).
- **Archives:** open ZIP, 7z, RAR and TAR like folders, extract only what you need, and make password-protected ZIP and 7z files (`7-Zip`).
- **Editor and terminal:** a scratch editor with find, compare and JSON formatting, and terminal tabs that open in the current folder.
- **Cloud:** Google Drive, OneDrive, Dropbox, S3, SFTP, WebDAV, SMB and FTPS through a private `rclone`, with its settings encrypted by a key in your Keychain or Credential Manager.

Press **Ctrl+/** (**⌘/** on Mac) in the app for every shortcut.

## Tech

| Area | Stack |
|---|---|
| App | Tauri 2 (Rust), React 19, TypeScript, Vite, Zustand, Tailwind CSS |
| Data | SQLite, with separate session and search databases |
| Bundled tools | 7-Zip, `rclone`, FFmpeg and FFprobe, each checked against a pinned SHA-256 |
| Delivery | GitHub Actions, `.dmg` and NSIS installers, signed updater (`latest.json`), `SHA256SUMS` |

## Build and test

Needs Node 22.18+ or 24, Rust through rustup and the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/).

```bash
npm ci
npm run prepare:tools  # download and check 7-Zip, rclone and FFmpeg
npm run app:dev        # run with hot reload
npm test               # Vitest
cargo clippy --workspace --all-targets --locked -- -D warnings && cargo test --workspace --locked
```

For an installer without automatic updates, run `npm run app:build -- --bundles nsis` on Windows or `npm run app:build -- --bundles app` on Mac. The result is in `target/release/bundle`. To keep test runs away from your own settings, point `TRUONGFILES_DATA_DIR` at an empty folder.

CI runs the same checks and builds both installers on every push. Releases are published by running **CI** on `main` with **publish** on; installed apps update from that release.

TruongFiles is licensed under the [MIT License](LICENSE). Bundled tools and fonts, including 7-Zip, rclone, FFmpeg, Noto Sans and PDF.js, keep their own licenses.
