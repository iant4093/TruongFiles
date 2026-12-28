import { useEffect, useLayoutEffect, useRef, useState, type FormEvent } from 'react';
import {
  Cloud,
  Plus,
  RefreshCw,
  Server,
  ShieldCheck,
  Unplug,
  CloudCog,
  FolderOpen,
  HardDrive,
  Database,
  Globe,
  ChevronRight,
  Link2,
  FileSearch,
  LoaderCircle,
} from 'lucide-react';
import { invoke } from '@tauri-apps/api/core';
import {
  cloudRoot,
  disconnectAccount,
  providers,
  reloadAccounts,
  useCloud,
  type Provider,
} from '../../store/cloud';
import { useWorkspace, type Side } from '../../store/panesStore';
import { address, same } from '../../lib/vfsUri';
import { describeError } from '../../lib/ipc';
import { startIndex, useIndex, choosePath } from '../../store/search';
import { toast } from '../../store/feedback';
import { Panel } from '../modals/Panel';
import { DriveClient } from './DriveClient';
import './cloud.css';

const entries = Object.keys(providers) as Provider[];
const icon = {
  drive: Cloud,
  onedrive: Cloud,
  dropbox: HardDrive,
  s3: Database,
  webdav: Globe,
  ftp: Link2,
  sftp: ShieldCheck,
  smb: Server,
};
const oauth = (provider: Provider) => ['drive', 'onedrive', 'dropbox'].includes(provider);
const hints: Record<Provider, string> = {
  drive: 'Files and shared drives',
  onedrive: 'Personal or work',
  dropbox: 'Files and folders',
  s3: 'Buckets and objects',
  sftp: 'SSH file transfer',
  webdav: 'Nextcloud and more',
  smb: 'Server share',
  ftp: 'Explicit FTPS',
};
export function CloudPage({ side }: { side: Side }) {
  const { accounts, loading, error } = useCloud();
  const { navigate, places } = useWorkspace();
  const indexed = useIndex((s) => s.sources);
  const begin = () => useCloud.setState({ wizard: side });
  return (
    <section className="connections cloud-page" aria-label="Cloud accounts">
      <div className="connection-heading">
        <Cloud size={20} />
        <h2>Cloud</h2>
        <button
          className="icon-button"
          disabled={loading}
          title="Refresh accounts"
          aria-label="Refresh accounts"
          onClick={() => void reloadAccounts()}
        >
          <RefreshCw size={14} />
        </button>
        {!!accounts.length && (
          <button type="button" className="button cloud-add" onClick={begin}>
            <Plus size={14} />
            Add account
          </button>
        )}
      </div>
      {error && <p role="alert">{error}</p>}
      {loading && !accounts.length ? (
        <p role="status">Loading accounts…</p>
      ) : !accounts.length && !error ? (
        <div className="cloud-welcome">
          <span aria-hidden="true">
            <CloudCog size={34} strokeWidth={1.4} />
          </span>
          <h3>Connect your first account</h3>
          <p>Browse Google Drive, OneDrive, Dropbox or a file server alongside local folders.</p>
          <button type="button" className="button button-primary" onClick={begin}>
            <Plus size={15} />
            Connect account
          </button>
        </div>
      ) : (
        <div className="account-list">
          {accounts.map(({ name, kind }) => {
            const Icon = icon[kind] ?? Cloud;
            const uri = cloudRoot(name);
            const source = indexed.find((s) => same(s.uri, uri));
            const label = source ? 'Refresh search index' : 'Include in search';
            return (
              <div className="account-item" key={name}>
                <button
                  className="account-go"
                  data-location={address(uri, places)}
                  onClick={() => navigate(side, uri)}
                >
                  <Icon size={19} />
                  <span>
                    <strong>{name}</strong>
                    <small>
                      {providers[kind]}
                      {source ? ` · ${source.count.toLocaleString()} indexed` : ''}
                    </small>
                  </span>
                </button>
                <button
                  type="button"
                  className="icon-button"
                  title={label}
                  aria-label={label + ' for ' + name}
                  disabled={source?.scanning}
                  onClick={() =>
                    void startIndex(uri, source?.ignore, false, source).catch((e) =>
                      toast.error(describeError(e)),
                    )
                  }
                >
                  <FileSearch size={16} />
                </button>
                <button
                  type="button"
                  className="icon-button"
                  title="Disconnect"
                  aria-label={'Disconnect ' + name}
                  onClick={() => void disconnectAccount(name)}
                >
                  <Unplug size={15} />
                </button>
              </div>
            );
          })}
        </div>
      )}
      <p className="cloud-note">
        <ShieldCheck size={15} />
        Account settings are encrypted on this device. Indexing cloud filenames is optional.
      </p>
    </section>
  );
}
type Field = {
  id: string;
  label: string;
  optional?: boolean;
  password?: boolean;
  choices?: string[];
  placeholder?: string;
  initial?: string;
};
function fields(provider: Provider): Field[] {
  const user = { id: 'user', label: 'Username' };
  const pass = { id: 'pass', label: 'Password', password: true };
  if (oauth(provider))
    return [
      { id: 'client_id', label: 'Client ID', optional: true },
      { id: 'client_secret', label: 'Client secret', optional: true, password: true },
    ];
  if (provider === 's3')
    return [
      {
        id: 'provider',
        label: 'Service',
        choices: ['AWS', 'Cloudflare', 'Minio', 'Wasabi', 'Other'],
      },
      { id: 'access_key_id', label: 'Access key ID' },
      { id: 'secret_access_key', label: 'Secret access key', password: true },
      { id: 'region', label: 'Region', placeholder: 'us-east-1', optional: true },
      {
        id: 'endpoint',
        label: 'HTTPS endpoint',
        placeholder: 'Default service endpoint',
        optional: true,
      },
    ];
  if (provider === 'webdav')
    return [
      { id: 'vendor', label: 'Service', choices: ['other', 'nextcloud', 'owncloud', 'sharepoint'] },
      { id: 'url', label: 'Server URL', placeholder: 'https://files.example.com/dav/' },
      user,
      pass,
    ];
  const common: Field[] = [
    { id: 'host', label: 'Server', placeholder: 'files.example.com' },
    {
      id: 'port',
      label: 'Port',
      initial: provider === 'sftp' ? '22' : provider === 'smb' ? '445' : '21',
    },
    user,
    pass,
  ];
  if (provider === 'smb') common.push({ id: 'domain', label: 'Domain', optional: true });
  if (provider === 'sftp')
    common.push({
      id: 'known_hosts_file',
      label: 'SSH known hosts',
      placeholder: '~/.ssh/known_hosts',
      optional: true,
    });
  return common;
}
function FieldInput({ field: f }: { field: Field }) {
  const input = useRef<HTMLInputElement>(null);
  return (
    <label className="field">
      {f.label}
      {f.choices ? (
        <select name={f.id}>
          {f.choices.map((x) => (
            <option key={x} value={x}>
              {x}
            </option>
          ))}
        </select>
      ) : (
        <span className="cloud-field">
          <input
            name={f.id}
            autoComplete="off"
            autoCorrect="off"
            spellCheck={false}
            ref={input}
            type={f.password ? 'password' : 'text'}
            defaultValue={f.initial}
            required={!f.optional}
            maxLength={8192}
            placeholder={f.placeholder}
          />
          {f.id === 'known_hosts_file' && (
            <button
              type="button"
              className="icon-button"
              aria-label="Choose known hosts file"
              onClick={() =>
                void choosePath(false)
                  .then((uri) => {
                    if (input.current && uri?.scheme === 'local') input.current.value = uri.path;
                  })
                  .catch((e) => toast.error(describeError(e)))
              }
            >
              <FolderOpen size={15} />
            </button>
          )}
        </span>
      )}
    </label>
  );
}

type Question = {
  key: string;
  help: string;
  choices: { value: string; label: string }[];
  password: boolean;
  default: string;
  exclusive: boolean;
};
type Result = { name: string; question: Question | null };
function Prompt({ question: q }: { question: Question }) {
  const choices = q.choices.map(({ label, value }) => (
    <option key={value} value={value}>
      {label || value}
    </option>
  ));
  return (
    <>
      <p className="provider-question">{q.help}</p>
      <label className="field">
        Your answer
        {!q.password && q.exclusive && choices.length ? (
          <select data-initial name="answer" defaultValue={q.default}>
            {choices}
          </select>
        ) : (
          <input
            data-initial
            name="answer"
            autoComplete="off"
            type={q.password ? 'password' : 'text'}
            list={q.password ? undefined : 'provider-choices'}
            maxLength={16384}
            defaultValue={q.password ? '' : q.default}
          />
        )}
      </label>
      {!q.password && !q.exclusive && choices.length > 0 && (
        <datalist id="provider-choices">{choices}</datalist>
      )}
    </>
  );
}
type Attempt = { session: number; work?: Promise<Result> };
let setupSerial = Date.now() * 1000;
let stopping: Promise<unknown> | undefined;
function cancelAttempt(attempt: Attempt | null) {
  if (!attempt) return;
  const done = Promise.allSettled([
    stopping,
    attempt.work,
    invoke('cloud_cancel', { session: attempt.session }),
  ]);
  stopping = done;
  void done.then(() => {
    if (stopping === done) stopping = undefined;
  });
}

function connectionStep(form: HTMLFormElement, kind: Provider, answer: boolean) {
  const data = new FormData(form);
  // Never redisplay a submitted password when the service asks us to retry.
  for (const input of form.querySelectorAll<HTMLInputElement>('input[type="password"]')) {
    input.value = '';
    input.dispatchEvent(new Event('input', { bubbles: true }));
  }
  return answer
    ? { kind: 'answer', answer: data.get('answer') }
    : {
        kind: 'start',
        provider: kind,
        name: String(data.get('account') ?? '').trim(),
        fields: Object.fromEntries(fields(kind).map((f) => [f.id, data.get(f.id) ?? ''])),
      };
}

export function CloudWizard({ side }: { side: Side }) {
  const [kind, setKind] = useState<Provider | null>(null);
  const [question, setQuestion] = useState<Question | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [browser, setBrowser] = useState(false);
  const [index, setIndex] = useState(false);
  const [sharedDriveClient, setSharedDriveClient] = useState(false);
  const closed = useRef(false);
  const attempt = useRef<Attempt | null>(null);
  const form = useRef<HTMLFormElement>(null);
  useEffect(() => {
    closed.current = false;
    return () => {
      closed.current = true;
      cancelAttempt(attempt.current);
      attempt.current = null;
    };
  }, []);
  useLayoutEffect(() => {
    if (busy || !form.current) return;
    const target =
      form.current.querySelector<HTMLInputElement | HTMLSelectElement>(
        '[data-initial], input:invalid, select:invalid',
      ) ?? form.current.querySelector<HTMLInputElement>('input[name="account"]');
    target?.focus();
  }, [kind, question, busy]);
  const heading = kind ? providers[kind] : 'Connect an account';
  const auth = kind && oauth(kind);
  function close() {
    closed.current = true;
    useCloud.setState({ wizard: null });
    cancelAttempt(attempt.current);
    attempt.current = null;
  }
  useEffect(() => {
    if (!busy || !auth || browser) return;
    let disposed = false;
    let checking = false;
    const timer = setInterval(() => {
      if (checking || disposed || !attempt.current?.work || closed.current) return;
      checking = true;
      void invoke<boolean>('cloud_authorize', { session: attempt.current.session })
        .then((opened) => {
          if (!disposed && opened) setBrowser(true);
        })
        .catch((e) => {
          if (!disposed) setError(describeError(e));
        })
        .finally(() => {
          checking = false;
        });
    }, 500);
    return () => {
      disposed = true;
      clearInterval(timer);
    };
  }, [busy, auth, browser]);
  async function submit(e: FormEvent<HTMLFormElement>) {
    e.preventDefault();
    if (!kind || busy) return;
    const step = connectionStep(e.currentTarget, kind, !!question);
    const active: Attempt = attempt.current ?? { session: ++setupSerial };
    attempt.current = active;
    function send(next: typeof step) {
      active.work = invoke<Result>('cloud_setup', { step: next, session: active.session });
      return active.work;
    }
    setBusy(true);
    setBrowser(false);
    setError('');
    try {
      if (stopping) await stopping;
      if (closed.current || active !== attempt.current) return;
      let result = await send(step);
      if (closed.current) return;
      // The user already chose their client and clicked Sign in here. Keep
      // provider-specific choices (e.g. shared drives) as explicit questions.
      if (
        kind === 'drive' &&
        sharedDriveClient &&
        result.question?.key === 'config_shared_client_id'
      ) {
        result = await send({ kind: 'answer', answer: 'true' });
        if (closed.current) return;
      }
      if (auth && result.question?.key === 'config_is_local') {
        result = await send({ kind: 'answer', answer: 'true' });
        if (closed.current) return;
      }
      if (result.question) {
        setQuestion(result.question);
        return;
      }
      attempt.current = null;
      useCloud.setState({ wizard: null });
      await reloadAccounts();
      const root = cloudRoot(result.name);
      useWorkspace.getState().navigate(side, root);
      if (index)
        void startIndex(root).catch((e) => toast.error(describeError(e), 'Index unavailable'));
      toast.success(`Connected ${result.name}.`);
    } catch (e) {
      if (!closed.current) {
        attempt.current = null;
        setQuestion(null);
        setError(describeError(e));
      }
    } finally {
      if (!closed.current) setBusy(false);
    }
  }
  return (
    <Panel
      title={heading}
      close={close}
      className="connect-panel"
      actions={
        <>
          {kind && !question && !busy && (
            <button
              type="button"
              className="button cloud-back"
              onClick={() => {
                setError('');
                setKind(null);
                setIndex(false);
                setSharedDriveClient(false);
              }}
            >
              Back
            </button>
          )}
          <button className="button" type="button" onClick={close}>
            Cancel
          </button>
          {kind && (
            <button className="button button-primary" form="connect-cloud" disabled={busy}>
              {busy ? 'Connecting…' : question ? 'Continue' : auth ? 'Sign in' : 'Connect'}
            </button>
          )}
        </>
      }
    >
      {!kind ? (
        <div className="provider-grid">
          {entries.map((p) => {
            const Icon = icon[p];
            return (
              <button
                key={p}
                type="button"
                data-initial={p === 'drive' ? '' : undefined}
                onClick={() => setKind(p)}
              >
                <Icon size={20} />
                <span>
                  <strong>{providers[p]}</strong>
                  <small>{hints[p]}</small>
                </span>
                <ChevronRight size={13} />
              </button>
            );
          })}
        </div>
      ) : (
        <form
          id="connect-cloud"
          ref={form}
          key={question?.key ?? kind}
          onSubmit={(e) => void submit(e)}
          autoComplete="off"
        >
          <fieldset disabled={busy}>
            {question ? (
              <Prompt question={question} />
            ) : (
              <>
                <label className="field">
                  Account name
                  <input
                    required
                    minLength={2}
                    maxLength={64}
                    name="account"
                    defaultValue={kind === 's3' ? 'S3' : providers[kind]}
                    pattern="[A-Za-z][A-Za-z0-9 _\-]{1,63}"
                    title="Start with a letter and use letters, numbers, spaces, underscores or dashes."
                  />
                </label>
                {kind === 'drive' ? (
                  <DriveClient shared={sharedDriveClient} onShared={setSharedDriveClient} />
                ) : auth ? (
                  <>
                    <p>
                      Continue in your browser to sign in. Return here to finish choosing your
                      folders.
                    </p>
                    <details>
                      <summary>Use your own OAuth client</summary>
                      <p>
                        Enter the desktop application credentials from {providers[kind]}. Some
                        providers require a personal client.
                      </p>
                      {fields(kind).map((f) => (
                        <FieldInput key={f.id} field={f} />
                      ))}
                    </details>
                  </>
                ) : (
                  <div className="connection-fields">
                    {fields(kind).map((f) => (
                      <FieldInput key={f.id} field={f} />
                    ))}
                  </div>
                )}
                {kind === 'sftp' && (
                  <p>
                    TruongFiles verifies the server against your SSH known hosts before signing in.
                  </p>
                )}
                <label>
                  <input
                    type="checkbox"
                    checked={index}
                    onChange={(e) => setIndex(e.target.checked)}
                  />
                  Include filenames in search on this device
                </label>
              </>
            )}
          </fieldset>
        </form>
      )}
      {busy && (
        <div role="status" className="connect-status">
          <LoaderCircle size={15} />
          {browser ? 'Complete sign-in in your browser.' : 'Contacting the service…'}
          {browser && (
            <button type="button" className="button" onClick={() => setBrowser(false)}>
              Reopen
            </button>
          )}
        </div>
      )}
      {error && <p role="alert">{error}</p>}
    </Panel>
  );
}
