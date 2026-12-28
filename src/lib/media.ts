import type { FileEntry } from './files';
import { extension } from './ordering';

const extensions = (s: string) => new Set(s.split(' '));
export const raw = extensions('cr3 cr2 dng arw nef nrw raf rw2 orf pef srw 3fr rwl iiq sr2');
export const images = new Set([
  ...raw,
  ...extensions('png jpeg jpg jfif webp bmp tiff tif gif ico tga pnm ppm pgm qoi avif heic heif'),
]);
export const movies = extensions('mp4 mov m4v webm avi mkv flv 3gp wmv mpg mpeg ts mts m2ts');
export const audio = extensions('mp3 m4a aac flac ogg opus wav aiff aif wma ac3');
const tables = extensions('csv tsv json jsonl ndjson parquet');
const documents = extensions('md markdown mdown');
export const targets = {
  webp: 'WebP',
  jpeg: 'JPEG',
  png: 'PNG',
  avif: 'AVIF',
  tiff: 'TIFF',
  ico: 'ICO',
  pdf: 'PDF',
  discord: 'Compress for Discord (< 10 MB)',
  mp4: 'MP4 · H.264 + AAC',
  mkv: 'MKV',
  mov: 'MOV',
  gif: 'Animated GIF',
  mp3: 'MP3',
  flac: 'FLAC',
  wav: 'WAV',
  json: 'JSON',
  csv: 'CSV',
  tsv: 'TSV',
  parquet: 'Parquet',
  html: 'HTML',
};
export type Target = keyof typeof targets;
export const suffix = (format: Target) =>
  format === 'discord' ? 'mp4' : format === 'jpeg' ? 'jpg' : format;
export const suggestedStem = (name: string, format: Target) =>
  (name.replace(/\.[^.]+$/, '') || name) + (format === 'discord' ? ' - Discord' : '');
export const photosPdf = (files: FileEntry[], format: Target) =>
  format === 'pdf' && images.has(extension(files[0].name));
export function formats(files: FileEntry[]): Target[] {
  if (
    !files.length ||
    files.length > 10000 ||
    files.some(
      (f) => f.is_dir || f.is_symlink || f.online_only || !['local', 'wsl'].includes(f.uri.scheme),
    )
  )
    return [];
  const types = Array.from(new Set(files.map((f) => extension(f.name))));
  const out: Target[] = [];
  if (types.every((t) => images.has(t)))
    out.push('webp', 'jpeg', 'png', 'avif', 'tiff', 'ico', 'pdf');
  const video = (t: string) => movies.has(t) || t === 'gif';
  if (types.every(video)) out.push('discord', 'mp4', 'mkv', 'mov', 'gif');
  if (
    types.some((t) => t !== 'gif') &&
    types.every((t) => t !== 'gif' && (video(t) || audio.has(t)))
  )
    out.push('mp3', 'flac', 'wav');
  if (types.every((t) => tables.has(t))) out.push('json', 'csv', 'tsv', 'parquet');
  if (types.every((t) => documents.has(t))) out.push('pdf', 'html');
  return out.filter(
    (format) =>
      types.length !== 1 ||
      types[0] !== format ||
      (!tables.has(format) && !['flac', 'wav'].includes(format)),
  );
}
