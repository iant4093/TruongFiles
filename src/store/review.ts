import { create } from 'zustand';
import { Channel, invoke } from '@tauri-apps/api/core';
import { current, other, paneAt, type Side, useWorkspace } from './panesStore';
import { same, type VfsUri, parentOf, locationName } from '../lib/vfsUri';
import { localLike } from './fileActions';
import { useBrowser } from './browser';
import { activateEditor } from './editorStore';
import { describeError } from '../lib/ipc';
import { enqueue } from './jobsStore';
import { toast } from './feedback';

export type ReviewMode = 'compare' | 'duplicates';
export type Summary = { uri: VfsUri; size: number; modified: number | null; dir: boolean };
export type Row = {
  relative: string;
  status: 'missing' | 'extra' | 'different' | 'blocked' | 'duplicate';
  group: number | null;
  left: Summary | null;
  right: Summary | null;
};
export type Report = { token: string; rows: Row[]; skipped: number; same: number };
type Progress = { entries: number; hashed: number; bytes: number; skipped: number };
export type ReviewOptions = {
  source: VfsUri;
  destination: VfsUri | null;
  include_hidden: boolean;
  verify: boolean;
};
export type Start = { mode: ReviewMode; side: Side; source: VfsUri; destination: VfsUri | null };
type State = {
  start: Start | null;
  request: number | null;
  report: Report | null;
  progress: Progress | null;
  error: string;
  scanning: boolean;
};
const blank = { request: null, report: null, progress: null, error: '', scanning: false };
export const useReview = create<State>(() => ({ start: null, ...blank }));
let serial = Date.now() * 1000;
export function clearReview() {
  const request = useReview.getState().request;
  if (request !== null) void invoke('review_cancel', { request }).catch(() => {});
  useReview.setState(blank);
}
export function closeReview() {
  clearReview();
  useReview.setState({ start: null });
}
export function folderReview(mode: ReviewMode, side: Side, source: VfsUri, destination?: VfsUri) {
  if (!localLike(source)) return;
  clearReview();
  const s = useWorkspace.getState();
  const otherSide = s.split ? current(paneAt(s, other(side))).uri : null;
  const peer = destination ?? otherSide;
  const target =
    peer && peer.scheme !== 'place' && localLike(peer) && !same(peer, source) ? peer : null;
  useReview.setState({ start: { side, mode, source, destination: target } });
}
export async function scanReview(options: ReviewOptions) {
  clearReview();
  const request = ++serial;
  useReview.setState({ request, scanning: true });
  const onProgress = new Channel<Progress>();
  const live = () => useReview.getState().request === request;
  onProgress.onmessage = (progress) => {
    if (live()) useReview.setState({ progress });
  };
  try {
    const report = await invoke<Report>('review_folders', { request, options, onProgress });
    if (live()) useReview.setState({ report, scanning: false });
    else void invoke('review_cancel', { request }).catch(() => {});
  } catch (e) {
    if (live()) useReview.setState({ error: describeError(e), scanning: false });
  }
}
export function revealReviewed(side: Side, uri: VfsUri) {
  const s = useWorkspace.getState();
  const parent = parentOf(uri, s.places);
  if (!parent) return;
  closeReview();
  activateEditor(side, null);
  useBrowser.setState({ reveal: { side, uri: parent, name: locationName(uri, s.places) } });
  s.navigate(side, parent);
}
export function remainingCopies(rows: Row[], selected: Set<number>) {
  const copies = new Map<number, number>();
  rows.forEach((row, i) => {
    if (row.group != null)
      copies.set(row.group, (copies.get(row.group) ?? 0) + (selected.has(i) ? 0 : 1));
  });
  return copies;
}
export function automaticSelection(rows: Row[], mode: ReviewMode, includeDifferent = false) {
  const groups = new Set<number>();
  const selection = new Set<number>();
  rows.forEach((row, i) => {
    if (mode === 'compare') {
      if (row.status === 'missing' || (includeDifferent && row.status === 'different'))
        selection.add(i);
    } else if (row.group !== null) {
      if (groups.has(row.group)) selection.add(i);
      else groups.add(row.group);
    }
  });
  return selection;
}
export async function submitReview(
  mode: ReviewMode,
  report: Report,
  picks: Set<number>,
  confirmed: boolean,
) {
  if (!picks.size || report !== useReview.getState().report) return false;
  const selected = [...picks].sort((a, b) => a - b);
  const duplicates = mode === 'duplicates';
  const overwrite = selected.some((i) => report.rows[i].status === 'different');
  if ((duplicates || overwrite) && !confirmed) return false;
  if (duplicates && [...remainingCopies(report.rows, picks).values()].some((n) => n === 0))
    return false;
  const token = report.token;
  const selection = duplicates
    ? { action: 'trash_duplicates', token, selected, confirmed }
    : { action: 'copy', token, selected, overwrite };
  const accepted = await enqueue('job_sync', { selection }, (row) => {
    if (row.status === 'done') toast.success(row.detail || 'Finished.');
  });
  if (accepted !== null) {
    closeReview();
    return true;
  }
  return false;
}
