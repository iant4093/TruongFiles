import { useId, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { ReplacementReview } from './ReplacementReview';
import { useHasArchivePassword } from '../../store/archiveAccess';
import { FolderOpen, LockKeyhole } from 'lucide-react';
import { Panel } from './Panel';
import { archiveName, archivePassword, archiveSubmit, useArchive } from '../../store/archive';
import { choosePath } from '../../store/search';
import { asPath, type Policy } from '../../store/fileActions';
import { describeError } from '../../lib/ipc';

const formats = ['.zip', '.7z', '.tar', '.tar.gz', '.tar.bz2', '.tar.xz', '.tar.zst'];
export function ArchiveDialog() {
  const plan = useArchive((s) => s.plan);
  const [name, setName] = useState(plan?.name ?? '');
  const [dest, setDest] = useState(plan?.folder);
  const [format, setFormat] = useState(plan?.format ?? '.zip');
  const [level, setLevel] = useState(5);
  const [policy, setPolicy] = useState<Policy>('auto_rename');
  const [review, setReview] = useState(false);
  const formId = useId();
  const remembered = useHasArchivePassword(
    plan?.kind === 'compress' ? undefined : plan?.files[0]?.uri,
  );
  const [useRemembered, setUseRemembered] = useState(remembered);
  const [password, setPassword] = useState('');
  const [confirm, setConfirm] = useState('');
  const [error, setError] = useState('');
  const [submitting, setSubmitting] = useState(false);
  if (!plan || !dest) return null;
  const creating = plan.kind === 'compress';
  const enabled = !creating || ['.zip', '.7z'].includes(format);
  const cached = !creating && remembered && useRemembered;
  const required =
    !creating && (plan.files.some((item) => item.encrypted) || (useRemembered && !remembered));
  const missing = !cached && required && !password;
  const mismatch = creating && password !== confirm;
  const invalid =
    submitting || missing || !!mismatch || (creating && !name.trim()) || (!enabled && !!password);
  const close = () => {
    if (!submitting) useArchive.setState({ plan: null });
  };
  if (creating && review)
    return (
      <ReplacementReview
        destination={dest}
        action="Compress"
        incoming={format.slice(1).toUpperCase() + ' archive'}
        check={(request) =>
          invoke('archive_conflicts', {
            request,
            sources: plan.files.map((f) => f.uri),
            dest,
            name: archiveName(name, format),
          })
        }
        confirm={(reviewed) =>
          archiveSubmit(plan, dest, name, format, level, password, 'overwrite', reviewed)
        }
        back={() => setReview(false)}
        close={close}
      />
    );
  const submit = async () => {
    if (invalid) return;
    if (creating && policy === 'overwrite') {
      setError('');
      setReview(true);
      return;
    }
    const secret = cached ? archivePassword(plan.files[0].uri) : password;
    if (secret == null) {
      setError('The saved password expired. Enter it again.');
      return;
    }
    setSubmitting(true);
    setError('');
    try {
      await archiveSubmit(plan, dest, name, format, level, secret, policy);
    } catch (e) {
      setError(describeError(e));
    } finally {
      setSubmitting(false);
    }
  };
  const label = plan.files.length === 1 ? plan.files[0].name : `${plan.files.length} items`;
  return (
    <Panel
      title={creating ? 'Compress files' : 'Extract files'}
      close={close}
      busy={submitting}
      actions={
        <>
          <button className="button button-quiet" disabled={submitting} onClick={close}>
            Cancel
          </button>
          <button className="button button-primary" type="submit" form={formId} disabled={invalid}>
            {policy === 'overwrite' ? 'Review replacements…' : creating ? 'Compress' : 'Extract'}
          </button>
        </>
      }
    >
      <form
        id={formId}
        className="archive-form"
        onSubmit={(event) => {
          event.preventDefault();
          void submit();
        }}
      >
        <strong dir="auto">{label}</strong>
        <button
          type="button"
          className="button destination"
          title="Change destination"
          onClick={async () => {
            try {
              const item = await choosePath();
              if (item) setDest(item);
            } catch (e) {
              setError(describeError(e));
            }
          }}
        >
          <FolderOpen size={16} />
          <span>{asPath(dest)}</span>
        </button>
        {plan.kind !== 'selection' && (
          <label className="field">
            {creating ? 'Archive name' : 'Subfolder (leave blank to extract here)'}
            <input
              value={name}
              data-initial
              onChange={(e) => setName(e.target.value)}
              onFocus={(e) => e.target.select()}
            />
          </label>
        )}
        {creating && (
          <>
            <label>
              Format
              <select value={format} onChange={(e) => setFormat(e.target.value)}>
                {formats.map((f) => (
                  <option key={f} disabled={!!password && !['.zip', '.7z'].includes(f)}>
                    {f}
                  </option>
                ))}
              </select>
            </label>
            {format !== '.tar' && (
              <label>
                Compression
                <input
                  type="range"
                  min="1"
                  max="9"
                  step="1"
                  value={level}
                  onChange={(e) => setLevel(Number(e.target.value))}
                />
                {level}
              </label>
            )}
          </>
        )}
        {remembered && !creating && (
          <label>
            <input
              type="checkbox"
              checked={cached}
              onChange={(e) => {
                setUseRemembered(e.target.checked);
                setPassword('');
              }}
            />
            Use password from this window
          </label>
        )}
        {enabled && !cached && (
          <label>
            <LockKeyhole size={15} />
            <input
              type="password"
              aria-label="Archive password"
              autoComplete={creating ? 'new-password' : 'off'}
              placeholder={required ? 'Archive password' : 'Password (optional)'}
              required={required}
              value={password}
              onChange={(e) => {
                setPassword(e.target.value);
                if (!e.target.value) setConfirm('');
              }}
            />
          </label>
        )}
        {creating && password && (
          <>
            <label>
              <LockKeyhole size={15} />
              <input
                type="password"
                aria-label="Confirm archive password"
                autoComplete="new-password"
                placeholder="Confirm password"
                aria-invalid={!!confirm && mismatch}
                value={confirm}
                onChange={(e) => setConfirm(e.target.value)}
              />
            </label>
            {confirm && mismatch && <span role="alert">Passwords don’t match.</span>}
            <p>
              Clear the password to choose a TAR format.
              {format === '.zip' && ' ZIP file names remain visible.'}
            </p>
          </>
        )}
        {!creating && useRemembered && !remembered && (
          <p role="status">Enter the archive password again.</p>
        )}
        <label>
          If a name exists
          <select value={policy} onChange={(event) => setPolicy(event.target.value as Policy)}>
            <option value="auto_rename">Keep both</option>
            <option value="skip">Skip</option>
            {creating && <option value="overwrite">Replace</option>}
          </select>
        </label>
        {policy === 'auto_rename' ? (
          <p>Existing files are kept. New items with the same name get a number.</p>
        ) : policy === 'overwrite' ? (
          <p>Review the existing archive before replacing it permanently.</p>
        ) : creating ? (
          <p>Skip compression if this archive already exists.</p>
        ) : name ? (
          <p>Skip extraction if this subfolder already exists.</p>
        ) : (
          <p>Skip matching files and entire matching folders.</p>
        )}
        {error && <span role="alert">{error}</span>}
      </form>
    </Panel>
  );
}
