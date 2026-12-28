import { CloudPage } from '../cloud/Cloud';
import { useState, useEffect } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { Network, RefreshCw, Terminal } from 'lucide-react';
import { useWorkspace, type Side } from '../../store/panesStore';
import { address, parseAddress, locationName, type VfsUri, type Place } from '../../lib/vfsUri';
import { describeError } from '../../lib/ipc';

export function Connections({ uri, side }: { uri: Place; side: Side }) {
  const { places, navigate } = useWorkspace();
  const [items, setItems] = useState<VfsUri[] | null>(null);
  const [error, setError] = useState('');
  const [value, setValue] = useState('');
  const [refresh, setRefresh] = useState(0);
  const linux = uri.id === 'linux';
  const Icon = linux ? Terminal : Network;
  useEffect(() => {
    if (uri.id !== 'network' && !linux) return;
    let live = true;
    void invoke<VfsUri[]>('system_locations', { kind: uri.id })
      .then((rows) => {
        if (live) setItems(rows);
      })
      .catch((e) => {
        if (live) setError(describeError(e));
      });
    return () => {
      live = false;
    };
  }, [uri.id, refresh, linux]);
  if (uri.id === 'cloud') return <CloudPage side={side} />;
  return (
    <div className="connections">
      <div className="connection-heading">
        <Icon size={20} />
        <h2>{locationName(uri, places)}</h2>
        <button
          className="icon-button"
          title="Refresh"
          onClick={() => {
            setError('');
            setItems(null);
            setRefresh((i) => i + 1);
          }}
        >
          <RefreshCw size={15} />
        </button>
      </div>
      {uri.id === 'network' && (
        <form
          onSubmit={(e) => {
            e.preventDefault();
            const dest = parseAddress(value, places);
            if (dest?.scheme === 'local' || dest?.scheme === 'wsl') navigate(side, dest);
            else setError('Enter a full path to the shared folder.');
          }}
        >
          <input
            className="tool-input"
            aria-label="Shared folder address"
            value={value}
            onChange={(e) => setValue(e.target.value)}
            placeholder={
              places.computer === 'This PC' ? String.raw`\\server\share` : '/Volumes/Share'
            }
          />
          <button className="button">Open</button>
        </form>
      )}
      {error ? (
        <p role="alert">{error}</p>
      ) : items === null ? (
        <p>Looking for connections…</p>
      ) : items.length === 0 ? (
        <p>{linux ? 'No installed Linux distributions found.' : 'No connected shares found.'}</p>
      ) : (
        items.map((item) => (
          <button
            key={address(item, places)}
            className="connection-row"
            data-location={address(item, places)}
            onClick={() => navigate(side, item)}
          >
            <Icon size={18} />
            {item.scheme === 'wsl' ? item.distro : address(item, places)}
          </button>
        ))
      )}
    </div>
  );
}
