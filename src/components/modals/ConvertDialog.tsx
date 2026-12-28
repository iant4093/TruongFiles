import { useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { ReplacementReview } from './ReplacementReview';
import { ArrowDown, ArrowUp, FolderOpen } from 'lucide-react';
import { Panel } from './Panel';
import { extension } from '../../lib/ordering';
import { raw, targets, suffix, photosPdf, suggestedStem, type Target } from '../../lib/media';
import { describeError } from '../../lib/ipc';
import { asPath, type Policy } from '../../store/fileActions';
import { choosePath } from '../../store/search';
import {
  closeConvert,
  conversionRequest,
  type Conversion,
  queueConvert,
  useConvert,
} from '../../store/convert';
import './convert.css';

export function ConvertDialog() {
  const plan = useConvert((s) => s.plan);
  const [files, setFiles] = useState(plan?.files ?? []);
  const [dest, setDest] = useState(plan?.folder);
  const [format, setFormat] = useState<Target>(plan?.target ?? 'png');
  const [stem, setStem] = useState<string | null>(null);
  const [quality, setQuality] = useState(85);
  const [resize, setResize] = useState(false);
  const [edge, setEdge] = useState('1920');
  const [policy, setPolicy] = useState<Policy>('auto_rename');
  const [inspection, setInspection] = useState<Conversion | null>(null);
  const [active, setActive] = useState(0);
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(false);
  if (!plan || !dest || !files.length) return null;
  const group = photosPdf(files, format);
  const single = group || files.length === 1;
  const qualityOption =
    group || ['webp', 'avif', 'jpeg', 'mov', 'mkv', 'mp4', 'mp3'].includes(format);
  const sizing =
    group ||
    ['webp', 'avif', 'jpeg', 'png', 'tiff', 'ico', 'mov', 'mkv', 'mp4', 'gif'].includes(format);
  const max = format === 'ico' ? 256 : format === 'gif' ? 1600 : 32768;
  const minimum = ['mp4', 'mov', 'mkv', 'gif'].includes(format) ? 2 : 1;
  const size = sizing && resize ? Number(edge) : null;
  const invalidSize = size !== null && (!Number.isInteger(size) || size < minimum || size > max);
  const base =
    stem ?? (group && files.length > 1 ? 'Photos' : suggestedStem(files[0].name, format));
  const invalidName = single && (!base.trim() || /[\\/\0]/.test(base));
  const blocked = busy || invalidSize || invalidName;
  const action = group && files.length > 1 ? 'Create PDF' : 'Convert';
  if (inspection) {
    return (
      <ReplacementReview
        destination={inspection.dest}
        action={action}
        incoming={targets[inspection.target_format]}
        check={(request) => invoke('convert_conflicts', { request, plan: inspection })}
        back={() => setInspection(null)}
        close={closeConvert}
        confirm={(reviewed) => queueConvert(inspection, reviewed)}
      />
    );
  }
  function move(delta: number) {
    const next = active + delta;
    if (next < 0 || next >= files.length) return;
    const reordered = files.slice();
    [reordered[next], reordered[active]] = [reordered[active], reordered[next]];
    setFiles(reordered);
    setActive(next);
  }
  async function submit() {
    if (!dest || blocked) return;
    setError('');
    const request = conversionRequest(
      files,
      dest,
      format,
      quality,
      size,
      single ? base : null,
      policy,
    );
    if (policy === 'overwrite') return setInspection(request);
    setBusy(true);
    try {
      if (await queueConvert(request)) closeConvert();
    } catch (e) {
      setError(describeError(e));
    } finally {
      setBusy(false);
    }
  }
  return (
    <Panel
      title="Convert files"
      className="convert-panel"
      close={closeConvert}
      busy={busy}
      actions={
        <>
          <button className="button button-quiet" disabled={busy} onClick={closeConvert}>
            Cancel
          </button>
          <button
            className="button button-primary"
            disabled={blocked}
            onClick={() => void submit()}
          >
            {policy === 'overwrite' ? 'Review replacements…' : action}
          </button>
        </>
      }
    >
      <strong>
        {files.length === 1 ? files[0].name : `${files.length.toLocaleString()} files`}
      </strong>
      <label>
        Format
        <select
          value={format}
          data-initial
          onChange={(event) => {
            const next = event.target.value as Target;
            setFormat(next);

            if (next === 'ico' || next === 'gif') setEdge(next === 'ico' ? '256' : '720');
          }}
        >
          {plan.options.map((t) => (
            <option value={t} key={t}>
              {photosPdf(files, t) && files.length > 1 ? 'Combined PDF' : targets[t]}
            </option>
          ))}
        </select>
      </label>
      {group && files.length > 1 && (
        <div className="convert-pages">
          <select
            aria-label="PDF page order"
            value={active}
            size={Math.min(5, files.length)}
            onChange={(e) => setActive(Number(e.target.value))}
          >
            {files.map((f, i) => (
              <option key={i} value={i}>
                {i + 1}. {f.name}
              </option>
            ))}
          </select>
          <div>
            <button
              className="icon-button"
              title="Move page up"
              aria-label="Move page up"
              disabled={!active}
              onClick={() => move(-1)}
            >
              <ArrowUp size={15} />
            </button>
            <button
              className="icon-button"
              title="Move page down"
              aria-label="Move page down"
              disabled={active === files.length - 1}
              onClick={() => move(1)}
            >
              <ArrowDown size={15} />
            </button>
          </div>
        </div>
      )}
      {single ? (
        <label>
          File name
          <input
            aria-label="File name"
            value={base}
            onChange={(e) => {
              setStem(e.target.value);
            }}
            onFocus={(e) => e.target.select()}
            onKeyDown={(e) => {
              if (e.key === 'Enter' && !e.nativeEvent.isComposing) void submit();
            }}
          />
          .{suffix(format)}
        </label>
      ) : (
        <p>Each file keeps its name with the new .{suffix(format)} extension.</p>
      )}
      {qualityOption && (
        <label>
          Quality
          <input
            aria-label="Quality"
            type="range"
            min={1}
            max={100}
            value={quality}
            onChange={(e) => setQuality(Number(e.target.value))}
          />
          <output>{quality}</output>
        </label>
      )}
      {sizing && (
        <label>
          <input type="checkbox" checked={resize} onChange={(e) => setResize(e.target.checked)} />
          Limit longest side
          <input
            type="number"
            aria-label="Maximum pixels"
            value={edge}
            min={minimum}
            max={max}
            disabled={!resize}
            onChange={(e) => setEdge(e.target.value)}
          />
          px
        </label>
      )}
      {invalidSize && (
        <span role="alert">
          Enter a whole number from {minimum} to {max.toLocaleString()}.
        </span>
      )}
      {format === 'ico' && <p>Icons fit within 256 × 256 pixels.</p>}
      {format === 'gif' && <p>GIFs use 15 frames per second, up to {size ?? 720} pixels.</p>}
      {format === 'discord' && (
        <p>
          Compatible small clips keep their original quality. TruongFiles checks each MP4 is under
          10 MB before saving.
        </p>
      )}
      {files.some((f) => raw.has(extension(f.name))) && (
        <p>RAW conversions use each camera’s embedded JPEG.</p>
      )}
      <button
        className="button destination"
        title="Change destination"
        onClick={async () => {
          try {
            const item = await choosePath();
            if (item) {
              setDest(item);
            }
          } catch (e) {
            setError(describeError(e));
          }
        }}
      >
        <FolderOpen size={16} />
        <span>{asPath(dest)}</span>
      </button>
      <label>
        If a file exists
        <select
          value={policy}
          onChange={(e) => {
            setPolicy(e.target.value as Policy);
          }}
        >
          <option value="auto_rename">Keep both</option>
          <option value="skip">Skip</option>
          <option value="overwrite">Replace</option>
        </select>
      </label>
      {policy === 'overwrite' && <p>Review matching files before replacing them permanently.</p>}
      {error && <span role="alert">{error}</span>}
    </Panel>
  );
}
