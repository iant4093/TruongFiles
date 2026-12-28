import { folderMenu } from './folderMenu';
import { batchRename, canRenameMany } from '../../store/batchRename';
import { columns, views } from '../../store/folderOptions';
import { ArrowDownAZ, Check, Eye, LayoutGrid } from 'lucide-react';
import { openPreview, canPreview, canEditText } from '../../store/preview';
import { convertMenu } from './convertMenu';
import { analyzeStorage } from '../../store/storage';
import { ChartPie } from 'lucide-react';
import { downloadFiles, shareCloud, useCloud } from '../../store/cloud';
import { CloudDownload, Link2Off } from 'lucide-react';
import { Hash } from 'lucide-react';
import { FilePenLine } from 'lucide-react';
import { compareSelection, editFile } from '../../store/editorStore';
import { FileArchive, FolderOutput } from 'lucide-react';
import { compress, extract, extractAll, extractSelected, base } from '../../store/archive';
import { Pin, PinOff } from 'lucide-react';
import { favorite, togglePin } from '../../store/library';
import {
  ClipboardPaste,
  Columns2,
  Copy,
  CopyPlus,
  ExternalLink,
  FilePlus,
  FolderOpen,
  FolderPlus,
  Info,
  Link,
  PenLine,
  RefreshCw,
  Scissors,
  Trash2,
  Undo2,
} from 'lucide-react';
import { type ContextMenuItem } from '../ContextMenu';
import { useWorkspace, type Side } from '../../store/panesStore';
import { useBrowser, selected } from '../../store/browser';
import {
  startName,
  showProperties,
  pasteFiles,
  copyPaths,
  clip,
  removeFiles,
  undo,
  useActions,
} from '../../store/fileActions';
import { openEntry } from '../../lib/files';
import { onMac } from '../../lib/vfsUri';
import { localLike } from '../../store/fileActions';
import { invoke } from '@tauri-apps/api/core';
import { AppWindow, Ellipsis } from 'lucide-react';

export function fileMenu(target: Element, side: Side): ContextMenuItem[] | null {
  const t = useBrowser.getState()[side];
  if (!t || !target.closest('[data-directory]')) return null;
  const row = target.closest<HTMLElement>('[data-file]');
  const file = row ? t.items[Number(row.dataset.file)] : undefined;
  const dir = t.uri;
  const s = useWorkspace.getState();
  const marked = (checked: boolean) =>
    checked ? <Check size={15} /> : <span style={{ width: 15 }} />;
  const grouping = {
    label: t.display.foldersFirst ? 'Mix files and folders' : 'Show folders first',
    icon: t.display.foldersFirst ? <ArrowDownAZ size={15} /> : <Check size={15} />,
    run: () => t.change({ foldersFirst: !t.display.foldersFirst }),
  };
  const presentation = (): ContextMenuItem[] => [
    {
      label: 'View',
      icon: <LayoutGrid size={15} />,
      children: views.map(([view, label]) => ({
        label,
        icon: marked(t.display.view === view),
        run: () => t.change({ view }),
      })),
    },
    {
      label: 'Sort by',
      icon: <ArrowDownAZ size={15} />,
      children: [
        ...columns.map(([sort, label]) => ({
          label,
          icon: marked(t.display.sort === sort),
          run: () =>
            t.change({
              sort,
              desc: sort === t.display.sort ? t.display.desc : sort === 'modified_ms',
            }),
        })),
        { label: 'Ascending', icon: marked(!t.display.desc), run: () => t.change({ desc: false }) },
        { label: 'Descending', icon: marked(t.display.desc), run: () => t.change({ desc: true }) },
        grouping,
      ],
    },
  ];
  if (!file && dir.scheme === 'archive')
    return [
      ...presentation(),
      { label: 'Extract all…', icon: <FolderOutput size={15} />, run: () => extractAll(dir) },
      { label: 'Refresh', icon: <RefreshCw size={15} />, run: t.refresh },
    ];
  if (!file)
    return [
      {
        label: 'New folder',
        icon: <FolderPlus size={15} />,
        run: () => startName(side, t, 'mkdir'),
      },
      {
        label: 'New text document',
        icon: <FilePlus size={15} />,
        run: () => startName(side, t, 'create'),
      },
      { label: 'Paste', icon: <ClipboardPaste size={15} />, run: () => pasteFiles(dir) },
      {
        label: 'Analyze storage',
        icon: <ChartPie size={15} />,
        run: () => analyzeStorage(side, dir),
      },
      ...presentation(),
      ...folderMenu(side, dir),
      { label: 'Undo…', icon: <Undo2 size={15} />, run: undo },
      { label: 'Refresh', icon: <RefreshCw size={15} />, run: t.refresh },
      {
        label: 'Open in other pane',
        icon: <Columns2 size={15} />,
        run: () => s.openBeside(side, dir),
      },
    ];
  const files = t.selection.names.has(file.name) ? selected(t) : [file];
  const many = files.length > 1;
  const properties = {
    label: 'Properties',
    icon: <Info size={15} />,
    run: () => showProperties(files, dir),
  };
  const peek =
    !many && canPreview(file)
      ? [{ label: 'Quick preview', icon: <Eye size={15} />, run: () => openPreview(side, file) }]
      : [];
  const compare =
    files.length === 2 && files.every(canEditText)
      ? [
          {
            label: 'Compare text files',
            icon: <Columns2 size={15} />,
            run: () => compareSelection(side, files[0].uri, files[1].uri),
          },
        ]
      : [];
  if (dir.scheme === 'archive')
    return [
      ...compare,
      ...peek,
      ...(!many && canEditText(file)
        ? [
            {
              label: 'Open copy in Scratch Editor',
              icon: <FilePenLine size={15} />,
              run: () => editFile(side, file.uri),
            },
          ]
        : []),
      ...(!many && !file.is_dir
        ? [
            {
              label: 'SHA-256 checksum',
              icon: <Hash size={15} />,
              run: () => useActions.setState({ properties: file, hashOnOpen: true }),
            },
          ]
        : []),
      ...(!many && file.is_dir
        ? [{ label: 'Open', icon: <FolderOpen size={15} />, run: () => openEntry(side, file) }]
        : []),
      {
        label: 'Extract selected…',
        icon: <FolderOutput size={15} />,
        run: () => extractSelected(files),
      },
      { label: 'Copy', icon: <Copy size={15} />, run: () => clip(files, false) },
      { label: 'Copy path', icon: <Link size={15} />, run: () => copyPaths(files) },
      properties,
    ];
  const items: ContextMenuItem[] = [...compare];
  if (!many) {
    items.push({
      label: 'Open',
      icon: file.is_dir ? <FolderOpen size={15} /> : <ExternalLink size={15} />,
      run: () => openEntry(side, file),
    });
    items.push(...peek);
    if (canEditText(file))
      items.push({
        label: 'Edit in Scratch Editor',
        icon: <FilePenLine size={15} />,
        run: () => editFile(side, file.uri),
      });
    if (!file.is_dir && localLike(file.uri))
      items.push({
        label: 'Open with…',
        icon: <AppWindow size={15} />,
        run: () => invoke<void>('system_open_with', { uri: file.uri }),
      });
    if (file.is_dir) {
      items.push({
        label: 'Analyze storage',
        icon: <ChartPie size={15} />,
        run: () => analyzeStorage(side, file.uri),
      });
      if (!file.is_symlink && !file.online_only) items.push(...folderMenu(side, file.uri));
      const pin = favorite(file.uri);
      items.push({
        label: pin ? 'Unpin from Favorites' : 'Pin to Favorites',
        icon: pin ? <PinOff size={15} /> : <Pin size={15} />,
        run: () => togglePin(file.uri),
      });
      items.push(
        {
          label: 'Open in new tab',
          icon: <CopyPlus size={15} />,
          run: () => s.open(side, file.uri),
        },
        {
          label: 'Open in other pane',
          icon: <Columns2 size={15} />,
          run: () => s.openBeside(side, file.uri),
        },
      );
    }
  }
  if (files.length === 2 && files.every((f) => f.is_dir && !f.online_only && !f.is_symlink))
    items.push(...folderMenu(side, files[0].uri, files[1].uri));
  items.push(...convertMenu(files, dir));
  items.push(
    { label: 'Cut', icon: <Scissors size={15} />, run: () => clip(files, true) },
    { label: 'Copy', icon: <Copy size={15} />, run: () => clip(files, false) },
    {
      label: file.is_dir ? 'Paste into folder' : 'Paste',
      icon: <ClipboardPaste size={15} />,
      run: () => pasteFiles(file.is_dir ? file.uri : dir),
    },
    { label: 'Copy path', icon: <Link size={15} />, run: () => copyPaths(files) },
    { label: 'Copy relative path', icon: <Link size={15} />, run: () => copyPaths(files, true) },
  );
  if (dir.scheme === 'cloud') {
    items.push({
      label: 'Download to…',
      icon: <CloudDownload size={15} />,
      run: () => downloadFiles(files.map((f) => f.uri)),
    });
    const account = useCloud.getState().accounts.find((a) => a.name === dir.remote);
    if (
      !many &&
      account &&
      ['drive', 'dropbox', 'onedrive', 's3', 'webdav'].includes(account.kind)
    ) {
      items.push({
        label: 'Copy cloud share link…',
        icon: <Link size={15} />,
        run: () => shareCloud(file.uri),
      });
      items.push({
        label: 'Turn off link sharing…',
        icon: <Link2Off size={15} />,
        run: () => shareCloud(file.uri, true),
      });
    }
    if (!many && !file.is_dir) {
      items.push({
        label: 'SHA-256 checksum',
        icon: <Hash size={15} />,
        run: () => useActions.setState({ properties: file, hashOnOpen: true }),
      });
    }
  }
  if (localLike(dir)) {
    if (!many && file.is_archive) {
      items.push({
        label: 'Extract here',
        icon: <FolderOutput size={15} />,
        run: () => extract(file, dir, true),
      });
      items.push({
        label: `Extract to “${base(file.name)}”`,
        icon: <FolderOutput size={15} />,
        run: () => extract(file, dir),
      });
    }
    items.push({
      label: 'Compress to',
      icon: <FileArchive size={15} />,
      children: [
        {
          label: 'ZIP archive…',
          icon: <FileArchive size={15} />,
          run: () => compress(files, dir, '.zip'),
        },
        {
          label: '7z archive…',
          icon: <FileArchive size={15} />,
          run: () => compress(files, dir, '.7z'),
        },
        {
          label: 'TAR archive…',
          icon: <FileArchive size={15} />,
          run: () => compress(files, dir, '.tar.gz'),
        },
      ],
    });
    if (!many && !file.is_dir && !file.online_only && !file.is_symlink) {
      items.push({
        label: 'SHA-256 checksum',
        icon: <Hash size={15} />,
        run: () => useActions.setState({ properties: file, hashOnOpen: true }),
      });
    }
  }
  if (canRenameMany(files))
    items.push({
      label: 'Batch rename…',
      icon: <PenLine size={15} />,
      run: () => batchRename(files),
    });
  if (!many)
    items.push({
      label: 'Rename',
      icon: <PenLine size={15} />,
      run: () => startName(side, t, 'rename', file),
    });
  items.push({ label: 'Move to Trash', icon: <Trash2 size={15} />, run: () => removeFiles(files) });
  items.push(properties);
  if (!many && localLike(file.uri))
    items.push({
      label: onMac ? 'Reveal in Finder' : 'Show more options',
      icon: <Ellipsis size={15} />,
      run: () => invoke<void>('system_native_menu', { uri: file.uri }).then(() => t.refresh()),
    });
  return items;
}
