<div align="center">

<img src="public/app-icon.png" width="96" alt="TruongFiles folder icon">

# TruongFiles

A local-first file manager for Windows and macOS 13 or later with Explorer-style controls and optional split panes.

</div>

Browse local folders, network shares, WSL distributions, archives and cloud accounts. Preview files, compare folders and run conversions in the same workspace. TruongFiles runs independently of the other Truong apps. The app starts in Home with a single pane. It restores the last workspace on subsequent launches.

## Try the workspace

- Open multiple windows with **Ctrl+N** and tabs with **Ctrl+T**. Reopen the last closed tab with **Ctrl+Shift+T**. **Ctrl+1–8** selects a tab and **Ctrl+9** goes to the last one.
- Drag a folder tab to reorder it or move it between panes. Right-click it to duplicate its navigation history or close the other folder tabs. You can drop files on a folder tab without switching to it.
- Edit a path with **Ctrl+L**, **Alt+D** or **F4** on Windows. Use **Tab** to complete a suggested folder or **↑**, **↓** and **Enter** to choose one. Relative paths, quoted paths and file URLs work here. Type `~` for your local home folder. On Windows, `%USERPROFILE%`, `%TEMP%` and `%TMP%` also work, including with a subfolder. Paste a file path to select it in its folder. A supported local archive opens in the pane. Jump to a favorite, recent location or open tab with **Ctrl+K**. In search results, use **↑** and **↓** or **Page Up** and **Page Down** to choose a match, then **Enter** to reveal it or **Ctrl+Enter** to reveal it in a new tab. Selecting a file here highlights it in its folder.
- Split the window with **Ctrl+Shift+E**. Press **F6** to switch panes, or right-click a location to open it in the other pane.
- Drag the sidebar, pane or drawer divider to resize it. Double-click to reset. **Ctrl+Shift+D** pins the current workspace, including tabs, pane sizes and preview panes.
- Type a name to jump to it, drag a selection rectangle or combine **Shift** and **Ctrl** with mouse or keyboard selection. Use **Ctrl+wheel** or **Ctrl+Shift+1–6** for different icon sizes, List and Details. **Ctrl+H** shows hidden entries. **Shift+F10** opens the context menu. Right-click a folder background for view and sort options, including whether to show folders first.
- In Settings, choose a default folder view and whether to show local thumbnails. Customized views remember layout, sorting and hidden items for up to 40 folders. **Clear saved views** removes those choices and their paths.
- Open Settings with **Ctrl+,** to choose a theme or change what happens when the last window closes. The default uses TruongTemplate’s neutral grays. Choose **Midnight** for dark slate.
- Press **Ctrl+/** for the full shortcut list. On macOS, use the shortcuts shown in the app.

TruongFiles saves open tabs, layouts and up to 12 recent locations per window locally. Use **Clear history** on Home to clear that window’s recent locations. Close one window to remove it from the session. Quit the app to restore all open windows on the next launch.

## File operations

- Press **Alt+Enter** (or **⌘I** on macOS) or click the selection count for **Properties**. For multiple items it shows the known file sizes and largest file. Choose **Count folder contents** to include nested files. This reads directory metadata and skips links. Closing the dialog stops the scan.
- Use **F2** to rename, **Ctrl+Shift+N** to make a folder, and **Ctrl+X**, **Ctrl+C** and **Ctrl+V** to move or copy files. Press **Esc** in a file pane to cancel a pending cut. Drag a selection onto a folder or into another pane to copy it.
- If names collide, compare the file sizes and modification dates in the dialog. Search and page through large batches. Your choice applies to all conflicts, including names outside the current view. Choose **Keep both** to number incoming names or **Skip** to leave existing items alone. **Replace files** is available only for regular files. TruongFiles leaves directory trees intact. It rechecks the reviewed destinations before starting a replacement batch and again at each file. A changed or missing destination can stop the job. A cloud provider may supply limited modification details and may not support atomic replacement.
- **Delete** requests the operating system’s Trash or Recycle Bin. On a share without a bin, it reports a failure. **Shift+Delete** requires a separate permanent deletion confirmation. Check the paths in the prompt. TruongFiles rechecks the selected items before removal and stops when it detects a change.
- **Ctrl+Z** reviews the latest reversible rename, same-volume move or folder creation. Undo checks that the destination still matches the saved details and that the original name is available. It removes only empty folders.
- Local copies use Windows native file copying or copy-on-write cloning on supported Mac volumes. Other Mac volumes use a buffered copy. The destination filesystem determines which attributes it can store.
- **Ctrl+J** opens activity across windows. Click a destination folder to open it, or copy an error message to investigate a failed job. A cross-volume move verifies copied bytes before trying to recycle the source. If recycling fails, both copies remain. Online-only items and links are skipped or reported when an operation cannot safely follow them.

## Reviewing changes

Select several files in one folder and press **F2** to preview a batch rename. Use literal or regular-expression replacements, prefixes, suffixes, case changes and sequential numbers. By default, extensions stay intact. Resolve highlighted collisions before applying. **Ctrl+Z** reverses a batch together.

Open **Folder tools** in a local pane, or right-click a folder.

- **Compare and sync folders** compares source and destination, checking equal-size files by content by default. Turning off verification uses size and modification time, which can miss changes. Review missing and changed files before copying. Changed files require confirmation. Destination-only files and type conflicts stay in place.
- **Find duplicate files** groups matching file contents by size and SHA-256. Empty files, links and online-only items are skipped. Hard links count as one file. You choose the copies to move to Trash. At least one copy per group must remain. The app checks the files again before removal.

One review accepts up to 500,000 entries and 50,000 results. Use a smaller folder if needed. Cancelling a running job leaves already completed files in place.

## Quick Preview and offline conversion

Select a file and press **Space** to preview it. Use **←** and **→** to step through files, or select several first to limit the sequence. **Alt+P** toggles the preview pane. Gallery shows it by default. Cloud and archive previews require an explicit action. Online-only placeholders must first be downloaded.

- Zoom a picture with **+** and **−**, pan by dragging, use **0** to fit or **1** for actual size, and rotate with **R** or **Shift+R**. These controls affect the view only.
- RAW previews and conversions use the embedded JPEG when available, including CR3, DNG, ARW, NEF and RAF. They do not develop the sensor data. Other previews include the first 64 KiB of text, paged PDFs and audio or video in formats supported by the system web view.
- Right-click selected local files and choose **Convert to**. Only compatible destinations appear. Use **Ctrl+J** to follow progress. Download cloud files or extract archive entries before converting. **Keep both** numbers conflicting names. **Replace** shows the matching names, sizes and dates. The queue checks them again before writing. If several inputs produce the same name, later outputs get a number.

| Input | Output and controls |
| --- | --- |
| Pictures | WebP, JPEG, PNG, AVIF, TIFF or ICO. Set quality and maximum dimensions where applicable. Choose **Combined PDF** to arrange one picture per page. |
| Video | H.264 video in MP4, MKV or MOV, animated GIF, or **Compress for Discord**. The preset preserves compatible small H.264 clips without another lossy encode. It verifies the final MP4 is under 10,000,000 bytes and reports when the limit is impractical. |
| Audio or a video with an audio track | MP3, FLAC or WAV |
| CSV, TSV, JSON records, JSON Lines or Parquet | CSV, TSV, JSON or Parquet. CSV and TSV fields are read as text to preserve identifiers and leading zeroes. |
| Markdown | Offline HTML or a paginated PDF with embedded Noto Sans |

Table conversions are limited to 96 MiB, 4,096 columns and two million cells. Markdown input is limited to 8 MiB. Image decoding is bounded by dimensions and memory. A single conversion job accepts up to 10,000 source items.

## Archives, editing and the terminal

Double-click ZIP, TAR, 7z or RAR files to browse them. TAR can use gzip, bzip2, xz or zstd compression. Open the first volume of a split 7z or ZIP archive. Copy selected entries to another folder, or use **Extract here** or **Extract to** on the archive itself. **Compress to** creates ZIP, 7z and TAR archives. ZIP and 7z offer password protection. Enter a new password twice to confirm it. ZIP keeps filenames visible. Protected entries and folders containing them have a lock icon.

When a file needs a password, enter it in the window where you want to read it. An unlocked browser remembers up to 12 passwords in that window’s memory. Each expires after 15 minutes without use. Choose **Forget password** or close the window to clear it earlier. This does not close files you already opened or cancel transfers.

TruongFiles rejects archive paths that escape the destination, links and duplicate names. A single extraction supports up to 64 GiB of output. Select smaller batches for larger archives. The preview lists up to 250,000 entries. **Keep both** numbers matching items while preserving archive extensions such as `.tar.gz`. **Skip** leaves matching files and whole folders in place. When creating an archive you can also review and replace an existing file. Extraction never overwrites it.

Download a cloud archive before browsing it. You can copy entries from a local archive into a cloud folder. The app extracts the selected entries to temporary local storage before uploading. Opening an archived file for preview or editing can also create a temporary, unencrypted copy. The app removes these temporary files when the operation or preview ends normally.

Use the pen icon beside the tabs for a new scratch document. Use **Edit in Scratch Editor** on text files. **Ctrl+F** starts find and replace, including regular expressions. **Ctrl+S** saves and **Ctrl+Shift+S** saves a copy. The editor supports UTF-8 with or without a byte order mark, UTF-16 with a byte order mark, mixed-line-ending detection, JSON formatting and two-file comparison. It prompts above 20 MiB and limits editable files to 64 MiB. Local saves check for outside changes and replace the file from a temporary sibling. If the file changes elsewhere, choose **Compare saved file** to see both versions or **Save a copy** to keep your edits separately. **Reload** asks before discarding unsaved changes. Archive edits save to a new location. Save scratch tabs before quitting. Document contents are excluded from workspace history.

Use **SHA-256 checksum** on a local file, cloud file or archive entry to calculate its digest and compare it with an expected value. Archive entries stream into the checksum without extracting a copy to disk. Closing the dialog cancels the calculation.

Press **Ctrl + backtick** to toggle the terminal. Its tabs continue running while the drawer is hidden. A new terminal opens in the active folder or the system home directory. WSL folders start the selected distribution. **Sync CWD** is optional and sends a directory change to the active shell when its prompt appears idle. Close a terminal tab to end its session. Open terminals and account setup also pause update installation. Closing a second window warns before ending that window’s sessions.

## Cloud and storage

Choose **Cloud → Connect account** for Google Drive, OneDrive, Dropbox, S3-compatible storage, SFTP, WebDAV, SMB or explicit FTPS. The first three use your browser to sign in. SFTP checks the server key against your SSH known hosts. WebDAV and custom S3 endpoints require HTTPS.

For Google Drive, [create a Desktop app client](https://rclone.org/drive/#making-your-own-client-id) and choose **Import client JSON**, or enter the client ID and secret in the app. Only the two client fields are imported. Closing the wizard cancels its pending sign-in. Wait for setup to stop before reusing the account name. The shared rclone client is being retired and may be unavailable. For OneDrive and Dropbox, personal credentials are optional under **Use your own OAuth client**.

TruongFiles starts a private [rclone](https://rclone.org/rc/) service on demand, with new credentials and a loopback-only port for each session. Its configuration is separate from other rclone installations. An encryption password is saved in Windows Credential Manager or macOS Keychain. A copied configuration requires the original key. No account is required for local browsing.

Copy or move items between a remote and a folder in the other pane. **Download to** selects a local destination. For supported services, **Copy cloud share link** asks before creating or copying a link. **Turn off link sharing** can invalidate a link for anyone using it. Provider recovery and retention policies apply to remote deletes. On servers without native recovery, Trash moves files into a hidden `.TruongFiles-Trash` folder. Show hidden items to recover them. A move between different accounts copies the data and verifies it before sending the source to its provider’s Trash. Verification can use extra bandwidth. Cloud moves, renames and edits do not enter local undo history.

Google Drive lets different items have the same name in one folder. If a path leads to multiple items, TruongFiles hides all of them and any files inside those folders. Give them distinct names in Drive and refresh the folder to make them available.

Cloud indexing is opt-in per account. It caches filenames and metadata in the local search database, refreshes every 30 minutes and can be refreshed manually. The cache stays available offline. Disconnecting clears the account from search. Saved favorites, history and tabs can still contain locations.

Right-click a folder or drive and choose **Analyze storage**. Select a folder to drill down or a file to reveal it. Switch between the largest-first list and the treemap. Indexed totals follow search exclusions. **Scan now** includes ignored files and shows logical lengths, so sparse files, compression and hard links can differ from physical disk use. The scanner skips links and reports inaccessible entries. Quota is shown when the provider supplies it.

## Search and privacy

Choose **Search folders** in Settings to include local folders. No folders are indexed on a fresh install. **Ctrl+K** searches indexed names, open tabs, favorites and recent locations. **Ctrl+F** searches a folder tree on demand, including in archives. An unindexed folder scan stays in memory while you change the search. Press **F5** to reload it. **Stop search** leaves the query in place so you can press **Enter** to restart. Stopping, clearing or closing search releases the list. **Ctrl+Shift+F** narrows the visible list.

You can type plain Latin letters to find accented names. For example, `Anh` also finds `Ảnh`. A quoted name like `"Anh"` keeps the spelling literal. Matches keep their original paths.

| Example | Results |
| --- | --- |
| `invoice ext:pdf` | PDF names matching invoice |
| `*.jpg size:>5mb` | JPEGs larger than 5 MiB |
| `type:folder after:2026-01-01` | Folders modified since that date in UTC |
| `content:receipt` | Text in supported small documents when text indexing is enabled |
| `content:"meeting notes" ext:md` | A phrase in indexed Markdown documents |
| `*.jpg *.png` | Files matching either pattern |

Index metadata and any opted-in text are stored in the local SQLite cache. Saved filenames become searchable on startup while folders refresh in the background. Text indexing reads supported UTF-8 files up to 128 KiB. Turning it off for a folder removes its stored text. Changing ignore patterns clears that folder’s previous search results and cached sizes before rescanning. An interrupted scan cannot bring back newly excluded names. Removing a search root removes its index entries and leaves the files in place. WSL searches use Linux file sizes and modification dates and include folders. Searches run on demand within the selected filesystem using GNU find. On distributions without GNU find, TruongFiles can read the Windows share instead. For searches over 500,000 WSL entries, select a smaller folder. Connected network shares have no recursive file watcher.

## Build and test

Install Node.js 22.18+ or 24 LTS, Rust via rustup and the [Tauri desktop prerequisites](https://v2.tauri.app/start/prerequisites/). The workspace pins Rust in `rust-toolchain.toml`.

```sh
npm ci
npm run prepare:tools
npm run app:dev
```

On Windows, if the installed Node is older, the following PowerShell commands use Node 22 for the current shell. They leave the system installation alone. Run these before the npm commands above.

```powershell
$nodeExe = npm.cmd exec --yes --package=node@22.24.0 -- node -p "process.execPath"
$env:Path = "$(Split-Path -Parent $nodeExe);$env:Path"
$npmCli = Join-Path (Split-Path -Parent (Get-Command npm.cmd).Source) 'node_modules\npm\bin\npm-cli.js'
node $npmCli ci
node $npmCli run prepare:tools
node $npmCli run app:dev
```

Run the checks from the project root.

```sh
npm run format:check
npm run lint
npm run typecheck
npm test
npm run build
cargo fmt --all -- --check
cargo check --locked
cargo test --workspace --locked
cargo test --locked --lib -p truongfiles-desktop -- --ignored --test-threads=1
cargo test --locked -p truongfiles-search --profile search-check -- --include-ignored --nocapture
cargo clippy --workspace --all-targets --locked -- -D warnings
```

The helper tests use disposable folders and in-memory cloud accounts. For isolated development sessions, point `TRUONGFILES_DATA_DIR` at a temporary directory before launching a debug build. To include real RAW tests, set `TRUONGFILES_RAW_FIXTURES` to a directory containing `sample.cr3`, `sample.dng`, `sample.arw`, `sample.nef` and `sample.raf`. Run `cargo test --locked -p truongfiles-workbench --lib -- --include-ignored` as well as the desktop tests.

To create a local package without an updater key, run `npm run app:build -- --bundles nsis` on Windows or `npm run app:build -- --bundles app` on macOS. The local configuration disables automatic updates. Output goes to `target/release/bundle`.

### Signed packages

The shared TruongTemplate workflow builds Windows and macOS installers on pushes to main. It runs the platform tests, launches the app and the packaged helpers on each runner, and verifies that each signed update matches the app’s public key and CI version. Publishing a release requires a separate manual run with **publish** selected.

For a local signed build on the target platform, supply `TAURI_SIGNING_PRIVATE_KEY` through the build environment and run `npm run app:release`. Use `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` if your key requires it. The script verifies the signature, then stages the package and a single-platform `latest.json` under `target/release/bundle/release-assets`. This command leaves the files on the build machine. Keep all private key material outside the repository.

The updater signature lets TruongFiles verify an update. Windows Authenticode and Apple notarization are separate signing processes.

## Bundled tools

`scripts/prepare-tools.mjs` downloads build inputs, checks pinned SHA-256 values and stages the tools with their license files under `src-tauri/binaries`. The installed app uses these private copies. It does not install system utilities.

| Component | Purpose |
| --- | --- |
| [7-Zip](https://www.7-zip.org/) | 7z, RAR, encrypted and split archives |
| [rclone](https://rclone.org/) | Account configuration, transfers, metadata and quota. Windows uses the upstream executable. macOS compiles the same version from [source](https://downloads.rclone.org/v1.76.1/) using a private [Go toolchain](https://go.dev/dl/). This keeps cloud support compatible with macOS 13. |
| [FFmpeg and FFprobe](https://ffmpeg.org/) | Local media probing, conversion and video thumbnails. Windows uses the [Gyan essentials build](https://github.com/GyanD/codexffmpeg/releases/tag/9.1). macOS builds FFmpeg and [LAME](https://lame.sourceforge.io/) from source with the Xcode command line tools. |
| [Noto Sans](https://github.com/notofonts/noto-fonts) | Regular and bold type for PDF export |
| [PDF.js](https://mozilla.github.io/pdf.js/) | PDF preview with a bundled worker and local fonts |

The first Mac build downloads the Go modules listed by rclone and compiles the helpers. Subsequent builds reuse verified tools. The packaging checks read the processor architecture and minimum macOS version from each executable. The included components retain their respective licenses.

## Project

| Area | Implementation |
| --- | --- |
| Desktop | Rust, Tauri 2 and [TruongTemplate](https://github.com/iant4093/TruongTemplate) |
| Interface | React 19, TypeScript, Vite, Zustand and Tailwind CSS |
| Storage | SQLite with separate session and search databases |
| User data | `%LOCALAPPDATA%\TruongFiles` on Windows or `~/Library/Application Support/TruongFiles` on macOS |

Development and unsigned local builds disable in-app updates. Release builds require a signature matching the TruongFiles public key and the advertised version.

TruongFiles is licensed under the [MIT License](LICENSE).
