import { useEffect, useMemo, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { useVirtualizer } from '@tanstack/react-virtual';
import { ArrowRight } from 'lucide-react';
import { Panel } from './Panel';
import {
  closeBatch,
  initialRule,
  type Counter,
  type RenamePlan,
  type RenameRule,
} from '../../store/batchRename';
import { describeError } from '../../lib/ipc';
import type { FileEntry } from '../../lib/files';
import { enqueue } from '../../store/jobsStore';
import { toast } from '../../store/feedback';
import './organize.css';

export function BatchRename({ files }: { files: FileEntry[] }) {
  const [rule, setRule] = useState(initialRule);
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<{
    rule: RenameRule;
    plan?: RenamePlan;
    error?: string;
  } | null>(null);
  const request = useMemo(() => ({ sources: files.map((f) => f.uri), rule }), [files, rule]);
  const plan = result?.rule === rule ? result.plan : undefined;
  const error = result?.rule === rule ? result.error : undefined;
  const patch = (change: Partial<RenameRule>) => setRule((current) => ({ ...current, ...change }));
  const counter = (change: Partial<Counter>) => {
    if (rule.counter) patch({ counter: { ...rule.counter, ...change } });
  };
  useEffect(() => {
    let live = true;
    const timer = setTimeout(() => {
      void invoke<RenamePlan>('batch_rename_preview', { request })
        .then((next) => {
          if (live) setResult({ rule, plan: next });
        })
        .catch((e) => {
          if (live) setResult({ rule, error: describeError(e) });
        });
    }, 170);
    return () => {
      live = false;
      clearTimeout(timer);
    };
  }, [request, rule]);
  const valid = !!plan?.changed && !plan.conflicts && !busy;
  async function submit() {
    if (!valid || !plan) return;
    setBusy(true);
    const id = await enqueue('job_batch_rename', { request, revision: plan.revision }, (a) => {
      if (a.status === 'done') toast.success(a.detail || 'Files renamed.');
    });
    setBusy(false);
    if (id != null) closeBatch();
  }
  const list = useRef<HTMLDivElement>(null);
  const virtual = useVirtualizer({
    count: plan?.rows.length ?? 0,
    getScrollElement: () => list.current,
    estimateSize: () => 31,
    overscan: 4,
    initialRect: { width: 625, height: 196 },
  });
  return (
    <Panel
      title="Batch rename"
      className="batch-rename"
      close={closeBatch}
      busy={busy}
      actions={
        <>
          <span className="organize-count" role="status">
            {error
              ? 'Check the rename rule'
              : !plan
                ? 'Checking names…'
                : plan.conflicts
                  ? plan.conflicts === 1
                    ? '1 name needs attention'
                    : `${plan.conflicts} names need attention`
                  : `${plan.changed} of ${files.length} will change`}
          </span>
          <button className="button button-quiet" onClick={closeBatch} disabled={busy}>
            Cancel
          </button>
          <button className="button button-primary" onClick={() => void submit()} disabled={!valid}>
            Rename
          </button>
        </>
      }
    >
      <div className="rename-fields">
        <label className="field">
          Find
          <input
            data-initial
            value={rule.find}
            onChange={(e) => patch({ find: e.target.value })}
            placeholder={rule.regex ? 'Regular expression' : 'Text to replace'}
          />
        </label>
        <label className="field">
          Replace with
          <input
            value={rule.replace}
            onChange={(e) => patch({ replace: e.target.value })}
            placeholder={rule.regex ? 'Use $1 for the first capture' : 'Leave blank to remove'}
          />
        </label>
      </div>
      <div className="organize-line">
        <label>
          <input
            type="checkbox"
            checked={rule.regex}
            onChange={(e) => patch({ regex: e.target.checked })}
          />
          Regular expression
        </label>
        <label>
          <input
            type="checkbox"
            checked={rule.match_case}
            onChange={(e) => patch({ match_case: e.target.checked })}
          />
          Match case
        </label>
        <label>
          <input
            type="checkbox"
            checked={rule.include_extension}
            onChange={(e) => patch({ include_extension: e.target.checked })}
          />
          Include extensions
        </label>
      </div>
      <div className="rename-fields">
        <label className="field">
          Prefix
          <input value={rule.prefix} onChange={(e) => patch({ prefix: e.target.value })} />
        </label>
        <label className="field">
          Suffix
          <input value={rule.suffix} onChange={(e) => patch({ suffix: e.target.value })} />
        </label>
        <label className="field">
          Letter case
          <select
            value={rule.case}
            onChange={(e) => patch({ case: e.target.value as RenameRule['case'] })}
          >
            <option value="keep">Keep case</option>
            <option value="upper">UPPERCASE</option>
            <option value="lower">lowercase</option>
          </select>
        </label>
      </div>
      <div className="organize-line">
        <label>
          <input
            type="checkbox"
            checked={!!rule.counter}
            onChange={(e) =>
              patch({
                counter: e.target.checked
                  ? { start: 1, width: 3, separator: ' - ', first: false }
                  : null,
              })
            }
          />
          Add numbers
        </label>
        {rule.counter && (
          <>
            <label>
              Start
              <input
                type="number"
                min={0}
                max={9999999}
                value={rule.counter.start}
                onChange={(e) =>
                  counter({
                    start: Math.min(9999999, Math.max(0, Math.floor(Number(e.target.value)))),
                  })
                }
              />
            </label>
            <label>
              Digits
              <input
                type="number"
                min={1}
                max={10}
                value={rule.counter.width}
                onChange={(e) =>
                  counter({ width: Math.min(10, Math.max(1, Math.floor(Number(e.target.value)))) })
                }
              />
            </label>
            <label>
              Separator
              <input
                className="separator-input"
                value={rule.counter.separator}
                onChange={(e) => counter({ separator: e.target.value })}
              />
            </label>
            <select
              aria-label="Number position"
              value={rule.counter.first ? 'first' : 'last'}
              onChange={(e) => counter({ first: e.target.value === 'first' })}
            >
              <option value="first">Before name</option>
              <option value="last">After name</option>
            </select>
          </>
        )}
      </div>
      <div className="rename-changes">
        <div className="change-line change-heading">
          <span>Current name</span>
          <span />
          <span>New name</span>
        </div>
        <div ref={list} className="change-rows" aria-label="Name preview" aria-busy={!result}>
          {error ? (
            <div className="organize-prompt" role="alert">
              {error}
            </div>
          ) : !plan ? (
            <div className="organize-prompt">Checking names…</div>
          ) : (
            <div style={{ height: virtual.getTotalSize(), position: 'relative' }}>
              {virtual.getVirtualItems().map((item) => {
                const row = plan.rows[item.index];
                return (
                  <div
                    key={item.key}
                    className={`change-line${row.issue ? ' warning' : row.from === row.to ? ' unchanged' : ''}`}
                    style={{ transform: `translateY(${item.start}px)` }}
                  >
                    <span title={row.from}>{row.from}</span>
                    <ArrowRight size={13} />
                    <span title={row.to}>{row.to}</span>
                    {row.issue && <small>{row.issue}</small>}
                  </div>
                );
              })}
            </div>
          )}
        </div>
      </div>
      <p>
        Items follow the current list order. Existing files stay in place. Undo restores the group
        together.
      </p>
    </Panel>
  );
}
