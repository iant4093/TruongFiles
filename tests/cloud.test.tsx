import config from '../src-tauri/tauri.conf.json';
import { readDriveClient } from '../src/components/cloud/DriveClient';
import { afterEach, expect, it, vi } from 'vitest';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { CloudPage, CloudWizard } from '../src/components/cloud/Cloud';
import { useCloud, cloudRoot, providers } from '../src/store/cloud';
import { useWorkspace, current } from '../src/store/panesStore';
import { mockCommands, resetTauriMock } from './tauriMock';

afterEach(async () => {
  await resetTauriMock();
  useWorkspace.setState(useWorkspace.getInitialState(), true);
  useCloud.setState(useCloud.getInitialState(), true);
});
it('shows configured accounts and opens one in the intended pane', () => {
  const calls = mockCommands({});
  useCloud.setState({ accounts: [{ kind: 'drive', name: 'Work' }] });
  render(<CloudPage side="left" />);
  fireEvent.click(screen.getByText('Work'));
  expect(current(useWorkspace.getState().left).uri).toEqual(cloudRoot('Work'));
  expect(calls.some(([cmd]) => cmd === 'cloud_setup')).toBe(false);
});
const boolQuestion = (key: string) => ({
  name: 'Google Drive',
  question: {
    key,
    help: key,
    exclusive: true,
    password: false,
    choices: [
      { value: 'true', label: 'Yes' },
      { value: 'false', label: 'No' },
    ],
    default: 'false',
  },
});

it('uses a selected Drive desktop client and only prompts for actual provider choices', async () => {
  const responses = [
    boolQuestion('config_is_local'),
    boolQuestion('Use a shared drive?'),
    { name: 'Google Drive', question: null },
  ];
  const calls = mockCommands({
    cloud_setup: () => responses.shift(),
    cloud_accounts: () => [{ name: 'Google Drive', kind: 'drive' }],
  });
  render(<CloudWizard side="left" />);
  for (const label of Object.values(providers)) expect(screen.getByText(label)).toBeTruthy();
  fireEvent.click(screen.getByText('Google Drive'));
  const installed = { client_id: 'client.example', client_secret: 'fixture-only' };
  const file = {
    size: 110,
    text: async () =>
      JSON.stringify({
        installed: { ...installed, redirect_uris: ['ignored'], token_uri: 'ignored' },
      }),
  };
  fireEvent.change(screen.getByLabelText('Desktop client JSON'), { target: { files: [file] } });
  await screen.findByText(/Desktop client loaded/);
  expect((screen.getByLabelText('Client ID') as HTMLInputElement).value).toBe('client.example');
  const secret = screen.getByLabelText('Client secret') as HTMLInputElement;
  expect(secret.type).toBe('password');
  expect(secret.value).toBe('fixture-only');
  expect(calls.some(([cmd]) => cmd === 'cloud_setup')).toBe(false);
  fireEvent.click(screen.getByText('Sign in'));
  await screen.findByText('Use a shared drive?');
  const session = (calls.find(([cmd]) => cmd === 'cloud_setup')?.[1] as { session: number })
    .session;
  expect(session).toBeGreaterThan(0);
  expect(calls).toContainEqual([
    'cloud_setup',
    {
      session,
      step: { kind: 'start', provider: 'drive', name: 'Google Drive', fields: installed },
    },
  ]);
  expect(calls).toContainEqual([
    'cloud_setup',
    { session, step: { kind: 'answer', answer: 'true' } },
  ]);
  fireEvent.click(screen.getByText('Continue'));
  await waitFor(() => expect(useCloud.getState().accounts).toHaveLength(1));
  expect(current(useWorkspace.getState().left).uri).toEqual(cloudRoot('Google Drive'));
  expect(calls.some(([cmd]) => cmd === 'index_trigger')).toBe(false);
  expect(JSON.stringify([useCloud.getState(), useWorkspace.getState()])).not.toContain(
    'fixture-only',
  );
});

it('requires a deliberate choice before accepting the retiring shared Drive client', async () => {
  const responses = [
    boolQuestion('config_shared_client_id'),
    boolQuestion('config_is_local'),
    { name: 'Google Drive', question: null },
  ];
  const calls = mockCommands({
    cloud_setup: () => responses.shift(),
    cloud_accounts: () => [{ name: 'Google Drive', kind: 'drive' }],
  });
  render(<CloudWizard side="left" />);
  fireEvent.click(screen.getByText('Google Drive'));
  expect((screen.getByLabelText('Client ID') as HTMLInputElement).required).toBe(true);
  expect(
    (screen.getByRole('checkbox', { name: /shared client/ }) as HTMLInputElement).checked,
  ).toBe(false);
  fireEvent.click(screen.getByRole('checkbox', { name: /shared client/ }));
  expect(screen.queryByLabelText('Client secret')).toBeNull();
  fireEvent.click(screen.getByText('Sign in'));
  await waitFor(() => expect(useCloud.getState().accounts).toHaveLength(1));
  const steps = calls.filter(([cmd]) => cmd === 'cloud_setup');
  expect(steps.slice(1)).toEqual(
    Array(2).fill([
      'cloud_setup',
      {
        session: (steps[0][1] as { session: number }).session,
        step: { kind: 'answer', answer: 'true' },
      },
    ]),
  );
});

it('rejects web OAuth clients, malformed JSON and oversized files without revealing their contents', async () => {
  for (const text of [
    '{"fixture-only"',
    JSON.stringify({ web: { client_id: 'fixture-only', client_secret: 'x' } }),
    JSON.stringify({ installed: { client_id: 'fixture-only' } }),
  ]) {
    await expect(readDriveClient({ size: 100, text: async () => text })).rejects.toThrow(
      /^Choose the JSON/,
    );
  }
  const read = vi.fn();
  await expect(readDriveClient({ size: 100000, text: read })).rejects.toThrow(/^Choose the JSON/);
  expect(read).not.toHaveBeenCalled();
});
it('keeps connection fields out of account and workspace state and cleans up a cancelled attempt', async () => {
  let finish!: (result: unknown) => void;
  const calls = mockCommands({
    cloud_setup: () =>
      new Promise((resolve) => {
        finish = resolve;
      }),
    cloud_cancel: () => {
      finish({ name: 'Cancelled' });
      return null;
    },
  });
  render(<CloudWizard side="right" />);
  fireEvent.click(screen.getByText('SFTP'));
  for (const [name, value] of [
    ['Username', 'fixture'],
    ['Server', 'example.invalid'],
    ['Password', 'fixture-only-test-value'],
  ]) {
    fireEvent.change(screen.getByLabelText(name), { target: { value } });
  }
  fireEvent.click(screen.getByText('Connect'));
  await screen.findByText('Connecting…');
  expect((screen.getByLabelText('Password') as HTMLInputElement).value).toBe('');
  fireEvent.click(screen.getByText('Cancel'));
  expect(calls.find(([cmd]) => cmd === 'cloud_cancel')?.[1]).toEqual({
    session: (calls.find(([cmd]) => cmd === 'cloud_setup')?.[1] as { session: number }).session,
  });
  expect(JSON.stringify([useWorkspace.getState(), useCloud.getState()])).not.toContain(
    'fixture-only-test-value',
  );
});
it('includes names in unified search only when selected', async () => {
  const calls = mockCommands({
    cloud_setup: () => ({ name: 'Dropbox', question: null }),
    index_trigger: () => 1,
    cloud_accounts: () => [{ name: 'Dropbox', kind: 'dropbox' }],
  });
  render(<CloudWizard side="left" />);
  fireEvent.click(screen.getByText('Dropbox'));
  fireEvent.click(screen.getByRole('checkbox'));
  fireEvent.click(screen.getByText('Sign in'));
  await waitFor(() => expect(calls.some(([cmd]) => cmd === 'index_trigger')).toBe(true));
  expect(calls.find(([cmd]) => cmd === 'index_trigger')?.[1]).toMatchObject({
    options: { uri: cloudRoot('Dropbox'), content: false },
  });
});

it('opens only the documented Drive guide alongside the enabled release links', async () => {
  const calls = mockCommands({ 'plugin:shell|open': () => null });
  render(<CloudWizard side="left" />);
  fireEvent.click(screen.getByText('Google Drive'));
  fireEvent.click(screen.getByRole('button', { name: 'Setup guide' }));
  const guide = 'https://rclone.org/drive/#making-your-own-client-id';
  await waitFor(() =>
    expect(calls).toContainEqual(['plugin:shell|open', expect.objectContaining({ path: guide })]),
  );
  const allowed = new RegExp(`^${config.plugins.shell.open}$`);
  expect(allowed.test(guide)).toBe(true);
  expect(allowed.test('https://github.com/iant4093/TruongFiles/releases')).toBe(true);
  expect(allowed.test('https://rclone.org/other')).toBe(false);
  expect(allowed.test('https://example.com/')).toBe(false);
});

it('clears previously loaded Drive fields when selecting a replacement fails', async () => {
  mockCommands({});
  render(<CloudWizard side="left" />);
  fireEvent.click(screen.getByText('Google Drive'));
  const picker = screen.getByLabelText('Desktop client JSON');
  const pick = (text: string) =>
    fireEvent.change(picker, {
      target: { files: [{ size: text.length, text: async () => text }] },
    });
  pick(JSON.stringify({ installed: { client_id: 'first', client_secret: 'fixture-value' } }));
  await screen.findByText(/Desktop client loaded/);
  pick('invalid');
  await screen.findByRole('alert');
  expect((screen.getByLabelText('Client secret') as HTMLInputElement).value).toBe('');
  expect((screen.getByLabelText('Client ID') as HTMLInputElement).value).toBe('');
  expect(screen.queryByText(/Desktop client loaded/)).toBeNull();
});

it('keeps indexing opt-in specific to the chosen provider', async () => {
  const calls = mockCommands({
    cloud_setup: () => ({ name: 'OneDrive', question: null }),
    cloud_accounts: () => [],
  });
  render(<CloudWizard side="left" />);
  fireEvent.click(screen.getByText('Dropbox'));
  fireEvent.click(screen.getByRole('checkbox'));
  fireEvent.click(screen.getByRole('button', { name: 'Back' }));
  fireEvent.click(screen.getByText('OneDrive'));
  expect((screen.getByRole('checkbox') as HTMLInputElement).checked).toBe(false);
  fireEvent.click(screen.getByText('Sign in'));
  await waitFor(() => expect(calls.some(([cmd]) => cmd === 'cloud_accounts')).toBe(true));
  expect(calls.some(([cmd]) => cmd === 'index_trigger')).toBe(false);
});

it('releases an unmounted connection and waits for its cleanup before submitting the next attempt', async () => {
  let finish!: (value: unknown) => void;
  let count = 0;
  const calls = mockCommands({
    cloud_setup: () =>
      count++
        ? { name: 'OneDrive', question: null }
        : new Promise((resolve) => {
            finish = resolve;
          }),
    cloud_cancel: () => null,
    cloud_accounts: () => [],
  });
  const first = render(<CloudWizard side="left" />);
  fireEvent.click(screen.getByText('Dropbox'));
  fireEvent.click(screen.getByText('Sign in'));
  await screen.findByText('Connecting…');
  first.unmount();
  render(<CloudWizard side="left" />);
  fireEvent.click(screen.getByText('OneDrive'));
  fireEvent.click(screen.getByText('Sign in'));
  expect(count).toBe(1);
  await act(async () => finish({ name: 'Dropbox', question: null }));
  await waitFor(() => expect(count).toBe(2));
  const attempts = calls
    .filter(([cmd]) => cmd === 'cloud_setup')
    .map(([, args]) => (args as { session: number }).session);
  expect(attempts[1]).toBeGreaterThan(attempts[0]);
  expect(calls.filter(([cmd]) => cmd === 'cloud_cancel')).toEqual([
    ['cloud_cancel', { session: attempts[0] }],
  ]);
  expect(current(useWorkspace.getState().left).uri).toEqual(cloudRoot('OneDrive'));
});

it('keeps only non-secret field values after a failed connection', async () => {
  mockCommands({
    cloud_setup: async () => {
      throw { code: 'io', message: 'Unavailable' };
    },
  });
  render(<CloudWizard side="left" />);
  fireEvent.click(screen.getByText('SFTP'));
  for (const [name, value] of [
    ['Username', 'sample'],
    ['Server', 'example.invalid'],
    ['Password', 'fixture-only'],
  ])
    fireEvent.change(screen.getByLabelText(name), { target: { value } });
  fireEvent.click(screen.getByText('Connect'));
  await screen.findByRole('alert');
  const field = screen.getByLabelText('Password') as HTMLInputElement;
  expect(field.value).toBe('');
  expect((screen.getByLabelText('Server') as HTMLInputElement).value).toBe('example.invalid');
  expect(document.activeElement).toBe(field);
});
