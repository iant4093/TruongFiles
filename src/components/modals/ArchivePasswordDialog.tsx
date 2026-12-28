import { useId } from 'react';
import { locationName } from '../../lib/vfsUri';
import { useWorkspace } from '../../store/panesStore';
import { useArchiveAccess } from '../../store/archiveAccess';
import { Panel } from './Panel';

export function ArchivePasswordDialog() {
  const formId = useId();
  const prompt = useArchiveAccess((s) => s.challenge);
  if (!prompt) return null;
  const file = prompt.uri.scheme === 'archive' ? prompt.uri.outer : prompt.uri;
  const name = locationName(file, useWorkspace.getState().places);
  const close = () => prompt.complete(null);
  return (
    <Panel
      key={prompt.id}
      title="Unlock archive"
      close={close}
      actions={
        <>
          <button className="button button-quiet" onClick={close}>
            Cancel
          </button>
          <button className="button button-primary" form={formId} type="submit">
            Unlock
          </button>
        </>
      }
    >
      <strong dir="auto">{name}</strong>
      <form
        id={formId}
        onSubmit={(event) => {
          event.preventDefault();
          const form = event.currentTarget;
          const password = new FormData(form).get('password');
          if (typeof password !== 'string' || !password) return;
          form.reset();
          prompt.complete(password);
        }}
      >
        <label className="field">
          Archive password
          <input
            name="password"
            type="password"
            autoComplete="off"
            data-initial
            required
            aria-invalid={prompt.rejected}
            aria-describedby={formId + '-note'}
          />
        </label>
      </form>
      {prompt.rejected && <span role="alert">The password didn’t work. Try again.</span>}
      <p id={formId + '-note'}>
        Passwords remembered in this window expire after 15 minutes of inactivity.
      </p>
    </Panel>
  );
}
