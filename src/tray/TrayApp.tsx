import React, { useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { MiniNote, MiniRow, MiniView, useMiniViewVisibility, type MiniTone } from './MiniView';
import { describeError, native } from '../lib/ipc';
import type { Activity } from '../store/jobsStore';

function progress(job: Activity): string {
  if (job.status === 'queued') return 'Waiting';
  if (job.status === 'paused') return 'Paused';
  if (job.status === 'cancelling') return 'Cancelling';
  if (!job.bytes_total) return 'Running';
  return `${Math.min(100, Math.round((100 * job.bytes_done) / job.bytes_total))}%`;
}

/** The menu bar / tray mini view: what is being copied, moved or converted right now. */
export const TrayApp: React.FC = () => {
  const [jobs, setJobs] = useState<Activity[]>([]);
  const [error, setError] = useState<string | null>(null);
  const visible = useRef(false);
  const stop = useRef<UnlistenFn | null>(null);

  // Live updates only while the mini view is on screen.
  useMiniViewVisibility(
    () => {
      if (!native() || visible.current) return;
      visible.current = true;
      setJobs([]);
      const update = (rows: Activity[]) =>
        setJobs((current) => {
          const next = new Map(current.map((job) => [job.job_id, job]));
          for (const row of rows) {
            const known = next.get(row.job_id);
            if (!known || known.revision < row.revision) next.set(row.job_id, row);
          }
          return [...next.values()].sort((a, b) => a.job_id - b.job_id);
        });
      void listen<Activity>('jobs:update', ({ payload }) => update([payload]))
        .then((fn) => {
          if (visible.current && !stop.current) stop.current = fn;
          else fn();
          return invoke<Activity[]>('job_list');
        })
        .then((rows) => {
          update(rows);
          setError(null);
        })
        .catch((err: unknown) => setError(describeError(err)));
    },
    () => {
      visible.current = false;
      stop.current?.();
      stop.current = null;
    },
  );

  const active = jobs.filter((job) => !['done', 'failed', 'cancelled'].includes(job.status));
  const status: { label: string; tone: MiniTone } =
    active.length === 0
      ? { label: 'Ready', tone: 'ok' }
      : { label: active.length === 1 ? 'Working' : `${active.length} jobs running`, tone: 'info' };

  return (
    <MiniView
      name="TruongFiles"
      icon="/app-icon.png"
      status={status}
      error={error}
      onOpen={() => invoke('show_main_window')}
      onQuit={() => invoke('request_quit')}
    >
      {active.length === 0 && !error && <MiniNote>Nothing running</MiniNote>}
      {active.map((job) => (
        <MiniRow key={job.job_id} label={job.label} longLabel>
          {progress(job)}
        </MiniRow>
      ))}
    </MiniView>
  );
};
