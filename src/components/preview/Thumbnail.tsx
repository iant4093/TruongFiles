import { requestThumbnail } from './thumbnails';
import { useEffect, useState, type ReactNode } from 'react';
import { type FileEntry } from '../../lib/files';
import { extension } from '../../lib/ordering';
import { images, movies } from '../../lib/media';
import { canPreview } from '../../store/preview';

export function thumbnailCandidate(file: FileEntry) {
  if (!canPreview(file) || file.uri.scheme !== 'local' || file.uri.path.startsWith('\\\\'))
    return false;
  const ext = extension(file.name);
  return images.has(ext) || (ext !== 'ts' && movies.has(ext));
}
export function Thumbnail({
  file,
  width,
  children,
}: {
  file: FileEntry;
  width: number;
  children: ReactNode;
}) {
  const [image, setImage] = useState<{ key: string; url: string } | null>(null);
  const edge = width <= 134 ? 224 : 448;
  // A directory refresh creates new URI objects. Primitive dependencies
  // keep an unchanged thumbnail and its object URL attached to the tile.
  const path = file.uri.scheme === 'local' && thumbnailCandidate(file) ? file.uri.path : null;
  const { size, modified_ms } = file;
  const key = JSON.stringify([path, size, modified_ms, edge]);
  useEffect(() => {
    if (!path) return;
    let url: string | undefined;
    const release = requestThumbnail(path, [size, modified_ms], edge, (blob) => {
      url = URL.createObjectURL(blob);
      setImage({ key, url });
    });
    return () => {
      release?.();
      if (url) URL.revokeObjectURL(url);
    };
  }, [path, size, modified_ms, edge, key]);
  return image?.key === key ? (
    <img
      className="file-thumbnail"
      alt=""
      src={image.url}
      draggable={false}
      style={{ width: width - 18, height: Math.round(width * 0.68) }}
      onError={() => setImage(null)}
    />
  ) : (
    <>{children}</>
  );
}
