import { CopyCheck, FolderSync } from 'lucide-react';
import type { ContextMenuItem } from '../ContextMenu';
import type { VfsUri } from '../../lib/vfsUri';
import { localLike } from '../../store/fileActions';
import type { Side } from '../../store/panesStore';
import { folderReview } from '../../store/review';

export function folderMenu(side: Side, uri: VfsUri, peer?: VfsUri): ContextMenuItem[] {
  if (!localLike(uri) || (peer && !localLike(peer))) return [];
  const compare = {
    label: 'Compare and sync folders…',
    icon: <FolderSync size={15} />,
    run: () => folderReview('compare', side, uri, peer),
  };
  return peer
    ? [compare]
    : [
        compare,
        {
          label: 'Find duplicate files…',
          icon: <CopyCheck size={15} />,
          run: () => folderReview('duplicates', side, uri),
        },
      ];
}
