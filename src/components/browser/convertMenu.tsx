import { ArrowRightLeft, FileAudio, FileImage, FileText, FileVideo, Sheet } from 'lucide-react';
import type { FileEntry } from '../../lib/files';
import { formats, targets, photosPdf } from '../../lib/media';
import type { VfsUri } from '../../lib/vfsUri';
import { convertTo } from '../../store/convert';
import type { ContextMenuItem } from '../ContextMenu';

export function convertMenu(
  files: FileEntry[],
  folder: VfsUri,
  close?: () => void,
): ContextMenuItem[] {
  const options = formats(files);
  if (!options.length) return [];
  return [
    {
      label: 'Convert to',
      icon: <ArrowRightLeft size={15} />,
      children: options.map((format) => {
        const Icon = ['mp3', 'flac', 'wav'].includes(format)
          ? FileAudio
          : ['mp4', 'mov', 'mkv', 'gif', 'discord'].includes(format)
            ? FileVideo
            : ['pdf', 'html'].includes(format)
              ? FileText
              : ['tsv', 'csv', 'parquet', 'json'].includes(format)
                ? Sheet
                : FileImage;
        return {
          label:
            format === 'discord'
              ? targets[format]
              : photosPdf(files, format) && files.length > 1
                ? 'Combined PDF…'
                : targets[format] + '…',
          icon: <Icon size={15} />,
          run: () => {
            close?.();
            convertTo(files, folder, format);
          },
        };
      }),
    },
  ];
}
