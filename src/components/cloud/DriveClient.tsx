import { useRef, useState } from 'react';
import { open } from '@tauri-apps/plugin-shell';
import { ExternalLink, FileJson } from 'lucide-react';

const guide = 'https://rclone.org/drive/#making-your-own-client-id';
const invalid = 'Choose the JSON file for a Google Desktop app OAuth client.';
const field = (value: unknown) =>
  typeof value === 'string' &&
  value.length > 0 &&
  value.length <= 8192 &&
  !/\s|\p{Cc}/u.test(value);

// Accept only Google's desktop client fields. Endpoints and other properties
// from the JSON must never reach the cloud configuration.
export async function readDriveClient(file: Pick<File, 'size' | 'text'>) {
  if (!file.size || file.size > 64 * 1024) throw new Error(invalid);
  try {
    const data = JSON.parse(await file.text())?.installed;
    if (!field(data?.client_id) || !field(data?.client_secret)) throw new Error(invalid);
    return { client_id: data.client_id as string, client_secret: data.client_secret as string };
  } catch {
    // JSON parse messages can include part of the original file.
    throw new Error(invalid);
  }
}

export function DriveClient({
  shared,
  onShared,
}: {
  shared: boolean;
  onShared: (next: boolean) => void;
}) {
  const [problem, setProblem] = useState('');
  const [imported, setImported] = useState(false);
  const picker = useRef<HTMLInputElement>(null);
  const id = useRef<HTMLInputElement>(null);
  const secret = useRef<HTMLInputElement>(null);
  const sequence = useRef(0);

  async function choose(input: HTMLInputElement) {
    const file = input.files?.[0];
    input.value = '';
    if (!file) return;
    const request = ++sequence.current;
    // A failed replacement must not leave the previous client ready to submit.
    if (id.current) id.current.value = '';
    if (secret.current) secret.current.value = '';
    setProblem('');
    setImported(false);
    try {
      const value = await readDriveClient(file);
      if (
        request !== sequence.current ||
        !id.current ||
        !secret.current ||
        id.current.matches(':disabled')
      )
        return;
      id.current.value = value.client_id;
      secret.current.value = value.client_secret;
      setImported(true);
    } catch {
      if (request === sequence.current) setProblem(invalid);
    }
  }
  function changed() {
    sequence.current++;
    setProblem('');
    setImported(false);
  }
  return (
    <div className="drive-client">
      <p>
        Use a Google Desktop app client for reliable access to Drive. You’ll sign in with Google in
        your browser.
      </p>
      {!shared && (
        <>
          <div className="drive-client-actions">
            <input
              type="file"
              ref={picker}
              aria-label="Desktop client JSON"
              hidden
              accept=".json,application/json"
              onChange={(e) => void choose(e.currentTarget)}
            />
            <button type="button" className="button" onClick={() => picker.current?.click()}>
              <FileJson size={15} />
              Import client JSON
            </button>
            <button
              type="button"
              className="button button-quiet"
              onClick={() =>
                void open(guide).catch(() =>
                  setProblem('Could not open the guide. Visit rclone.org/drive in your browser.'),
                )
              }
            >
              Setup guide <ExternalLink size={13} />
            </button>
          </div>
          {imported && <span role="status">Desktop client loaded. Continue to sign in.</span>}
          <div className="connection-fields">
            <label className="field">
              Client ID
              <input
                name="client_id"
                maxLength={8192}
                ref={id}
                autoComplete="off"
                spellCheck={false}
                required
                onInput={changed}
              />
            </label>
            <label className="field">
              Client secret
              <input
                name="client_secret"
                maxLength={8192}
                ref={secret}
                type="password"
                autoComplete="new-password"
                required
                onInput={changed}
              />
            </label>
          </div>
          {problem && <p role="alert">{problem}</p>}
        </>
      )}
      <div className="drive-shared">
        <label>
          <input
            type="checkbox"
            checked={shared}
            onChange={(e) => {
              changed();
              onShared(e.target.checked);
            }}
          />{' '}
          Try rclone’s shared client
        </label>
        <small>
          Google Drive access through this client is being retired and may be unavailable.
        </small>
      </div>
    </div>
  );
}
