import {
  ChevronDown,
  ChevronRight,
  Cloud,
  Download,
  FileText,
  Film,
  Folder,
  HardDrive,
  House,
  Image,
  Monitor,
  Music2,
  Network,
  Terminal,
  type LucideIcon,
} from 'lucide-react';
import { useWorkspace, type Section } from '../../store/panesStore';
import { same, type FolderId, type Location, type PlaceId, type Places } from '../../lib/vfsUri';

export const icons: Record<PlaceId, LucideIcon> = {
  home: House,
  desktop: Monitor,
  downloads: Download,
  documents: FileText,
  pictures: Image,
  music: Music2,
  videos: Film,
  computer: HardDrive,
  cloud: Cloud,
  network: Network,
  linux: Terminal,
};
export function locationIcon(uri: Location, places: Places) {
  if (uri.scheme === 'place') return icons[uri.id];
  if (uri.scheme === 'wsl') return Terminal;
  if (uri.scheme === 'cloud' && !uri.path) return Cloud;
  const shortcut = places.shortcuts.find((s) => same(s.uri, uri));
  return shortcut ? icons[shortcut.id] : Folder;
}

export function Fold({ id, title }: { id: Section; title: string }) {
  const collapsed = useWorkspace((s) => s.folded.includes(id));
  const toggle = useWorkspace((s) => s.toggleSection);
  const Arrow = collapsed ? ChevronRight : ChevronDown;
  return (
    <button
      type="button"
      className="fold-button"
      aria-expanded={!collapsed}
      onClick={() => toggle(id)}
    >
      <Arrow size={14} strokeWidth={1.7} />
      <span>{title}</span>
    </button>
  );
}

/** A common folder silhouette with the corresponding sidebar glyph embossed on the front. */
export function FolderArt({ id }: { id: FolderId }) {
  const Icon = icons[id];
  return (
    <span className={`folder-art art-${id}`} aria-hidden="true">
      <span className="folder-back" />
      <span className="folder-paper" />
      <span className="folder-front">
        <Icon size={19} strokeWidth={1.85} />
      </span>
    </span>
  );
}
