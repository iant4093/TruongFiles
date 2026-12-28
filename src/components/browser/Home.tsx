import { IndexPrompt } from '../search/IndexPanel';
import { History, LayoutGrid, List, X } from 'lucide-react';
import { address, folders, locationName, same, type Location } from '../../lib/vfsUri';
import { useWorkspace, type Side } from '../../store/panesStore';
import { Fold, FolderArt, locationIcon } from './Locations';
import { Volumes } from './Volumes';

export function Home({ side }: { side: Side }) {
  const { navigate, open, places, patch, recent, folded, list } = useWorkspace();
  function link(uri: Location) {
    return {
      'data-location': address(uri, places),
      title: address(uri, places),
      onClick: (e: React.MouseEvent) =>
        e.ctrlKey || e.metaKey ? open(side, uri) : navigate(side, uri),
      onAuxClick: (e: React.MouseEvent) => {
        if (e.button === 1) open(side, uri);
      },
    };
  }
  return (
    <div className="home-page">
      <section aria-label="Quick access">
        <div className="home-heading">
          <Fold id="quick" title="Quick access" />
          {!folded.includes('quick') && (
            <div className="view-mode" role="group" aria-label="Quick access view">
              <button
                type="button"
                className="icon-button"
                aria-label="Grid view"
                title="Grid view"
                aria-pressed={!list}
                onClick={() => patch({ list: false })}
              >
                <LayoutGrid size={15} />
              </button>
              <button
                type="button"
                className="icon-button"
                aria-label="List view"
                title="List view"
                aria-pressed={list}
                onClick={() => patch({ list: true })}
              >
                <List size={16} />
              </button>
            </div>
          )}
        </div>
        {!folded.includes('quick') && (
          <div className={`quick-grid${list ? ' as-list' : ''}`}>
            {places.shortcuts.map(({ id, uri }) => (
              <button type="button" key={id} className="quick-link" {...link(uri)}>
                <FolderArt id={id} />
                <span className="quick-name">{folders[id]}</span>
                {list && (
                  <span className="location-detail tw:truncate">{address(uri, places)}</span>
                )}
              </button>
            ))}
          </div>
        )}
      </section>
      <Volumes side={side} compact />
      <IndexPrompt />
      <section aria-label="Recent locations">
        <div className="home-heading">
          <Fold id="recent" title="Recent locations" />
          {recent.length > 0 && !folded.includes('recent') && (
            <button
              type="button"
              className="button button-quiet clear-recent"
              onClick={() => patch({ recent: [] })}
            >
              Clear history
            </button>
          )}
        </div>
        {!folded.includes('recent') &&
          (recent.length === 0 ? (
            <div className="files-empty home-empty">
              <History size={31} strokeWidth={1.45} />
              <strong>No recent locations</strong>
              <span>Folders you visit will appear here.</span>
            </div>
          ) : (
            <div className="recent-list">
              {recent.map((uri) => {
                const Icon = locationIcon(uri, places);
                const name = locationName(uri, places);
                return (
                  <div key={address(uri, places)} className="recent-row">
                    <button type="button" className="recent-link" {...link(uri)}>
                      <Icon size={17} strokeWidth={1.6} />
                      <span className="tw:truncate">{name}</span>
                      <span className="location-detail tw:truncate">{address(uri, places)}</span>
                    </button>
                    <button
                      type="button"
                      className="icon-button"
                      title="Remove from recent locations"
                      aria-label={`Remove ${name} from history`}
                      onClick={() => patch({ recent: recent.filter((r) => !same(r, uri)) })}
                    >
                      <X size={14} />
                    </button>
                  </div>
                );
              })}
            </div>
          ))}
      </section>
    </div>
  );
}
