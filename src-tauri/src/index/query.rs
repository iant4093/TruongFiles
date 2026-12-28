use super::{cache, scan, Index};
use crate::{
    error::{blocking, AppError, ResultOf},
    vfs::{local, VfsUri},
};
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, path::Path};
use tauri::{
    ipc::{Channel, JavaScriptChannelId},
    Manager, WebviewWindow,
};
use tokio_util::sync::CancellationToken;
use truongfiles_search::{Arena, Query, Record};

#[derive(Serialize)]
pub struct Hit {
    uri: VfsUri,
    name: String,
    size: Option<u64>,
    is_dir: bool,
    modified_ms: Option<i64>,
    score: u32,
}
fn as_hit(row: &Record, root: &VfsUri, score: u32) -> ResultOf<Hit> {
    let uri = match root {
        VfsUri::Archive { outer, .. } => VfsUri::Archive {
            outer: outer.clone(),
            inner_path: row.path.to_string(),
        },
        VfsUri::Cloud { remote, .. } => VfsUri::Cloud {
            remote: remote.clone(),
            path: row.path.to_string(),
        },
        VfsUri::Wsl { distro, .. } => VfsUri::Wsl {
            distro: distro.clone(),
            linux_path: row.path.to_string(),
        },
        _ => local::uri(Path::new(row.path.as_ref()))?,
    };
    Ok(Hit {
        uri,
        name: row.name().into(),
        size: row.size,
        is_dir: row.size.is_none(),
        modified_ms: row.modified,
        score,
    })
}

pub(super) fn matches_scope(root: &VfsUri, scope: &VfsUri) -> bool {
    match (root, scope) {
        (VfsUri::Local { path: a }, VfsUri::Local { path: b }) => Path::new(b).starts_with(a),
        (VfsUri::Cloud { remote: a, path: p }, VfsUri::Cloud { remote: b, path: q }) => {
            a == b && Path::new(q).starts_with(p)
        }
        _ => false,
    }
}
// Build one exact prefix per root, reusing the native spelling from the
// index when Windows accepts either drive-letter case or slash direction.
fn search_prefix(root: &VfsUri, scope: &VfsUri) -> Option<String> {
    match (root, scope) {
        (VfsUri::Local { path: base }, VfsUri::Local { path: folder }) => {
            let relative = Path::new(folder).strip_prefix(base).ok()?;
            if relative.as_os_str().is_empty() {
                return None;
            }
            let mut prefix = Path::new(base).to_owned();
            prefix.extend(relative.components());
            prefix.push("");
            prefix.to_str().map(scan::native_key)
        }
        (VfsUri::Cloud { path: base, .. }, VfsUri::Cloud { path, .. }) if base != path => {
            Some(format!("{}/", path.trim_end_matches('/')))
        }
        _ => None,
    }
}

fn run(
    index: Index,
    query: Query,
    scope: Option<VfsUri>,
    limit: usize,
    cancel: CancellationToken,
) -> ResultOf<Vec<Hit>> {
    let roots = index
        .roots
        .lock()
        .values()
        .filter_map(|root| {
            let info = root.info.lock();
            if scope.as_ref().is_none_or(|s| matches_scope(&info.uri, s)) {
                Some((root.clone(), info.clone()))
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    if query.content.is_some() && !roots.iter().any(|(_, info)| info.content) {
        return Err(AppError::Unsupported(
            "Choose a local search folder and enable text indexing to search file contents.".into(),
        ));
    }
    let contents = query
        .content
        .as_ref()
        .map(|word| cache::content_matches(&index.cache.path, word, &cancel))
        .transpose()?;
    let guards = roots
        .iter()
        .map(|(root, _)| root.rows.read())
        .collect::<Vec<_>>();
    // Each index contains distinct paths, but several indexed roots can
    // contain the same file. Even the best 2 * limit hits across all rows
    // can collapse to a handful of paths. Keep up to limit per index, then
    // merge by the exact ranking and deduplicate with the provider identity.
    let mut ranked = Vec::new();
    for (i, data) in guards.iter().enumerate() {
        scan::check(&cancel)?;
        let info = &roots[i].1;
        let prefix = scope.as_ref().and_then(|s| search_prefix(&info.uri, s));
        let matches = contents.as_ref().and_then(|all| all.get(&info.id));
        if contents.is_some() && matches.is_none() {
            continue;
        }
        let candidates = data
            .ranked_paths(&query, matches.is_none(), prefix.as_deref(), || {
                cancel.is_cancelled()
            })
            .enumerate()
            .take_while(|(n, _)| n % 2048 != 0 || !cancel.is_cancelled())
            .filter(|(_, row)| matches.is_none_or(|paths| paths.contains(row.path.as_ref())))
            .map(|(_, row)| (i, row));
        ranked.extend(query.best(candidates, limit, || cancel.is_cancelled()));
    }
    if guards.len() > 1 {
        ranked.sort_unstable_by(truongfiles_search::compare_hits);
    }
    let mut unique = HashSet::new();
    let mut hits = vec![];
    for result in ranked {
        let hit = as_hit(result.row, &roots[result.group].1.uri, result.score)?;
        if unique.insert(hit.uri.clone()) {
            hits.push(hit);
        }
        if hits.len() >= limit {
            break;
        }
    }
    scan::check(&cancel)?;
    Ok(hits)
}
fn from_rows(
    query: &Query,
    uri: &VfsUri,
    rows: &Arena,
    limit: usize,
    cancel: &CancellationToken,
) -> ResultOf<Vec<Hit>> {
    query
        .best(
            rows.ranked_candidates(query, true).map(|e| (0, e)),
            limit,
            || cancel.is_cancelled(),
        )
        .into_iter()
        .map(|hit| as_hit(hit.row, uri, hit.score))
        .collect()
}

// Only a folder scan has a progress channel. Global indexed searches
// should not allocate a callback for each keystroke.
#[derive(Deserialize)]
pub struct ScanOptions {
    progress: JavaScriptChannelId,
    password: Option<String>,
}
#[tauri::command]
pub async fn search_query(
    window: WebviewWindow,
    query: String,
    scope: Option<VfsUri>,
    limit: usize,
    session: Option<u64>,
    request: Option<u64>,
    scan: Option<ScanOptions>,
) -> ResultOf<Vec<Hit>> {
    let (password, progress): (Option<String>, Option<Channel<usize>>) = scan
        .map(|options| {
            let webview: &tauri::Webview = window.as_ref();
            (
                options.password,
                Some(options.progress.channel_on(webview.clone())),
            )
        })
        .unwrap_or_default();
    let index = window.state::<Index>().inner().clone();
    if query.trim().is_empty() {
        index.pending.close(window.label(), session);
        return Ok(vec![]);
    }
    if let Some(uri) = &scope {
        uri.validate()?;
    }
    let parsed = Query::parse(&query).map_err(AppError::InvalidLocation)?;
    let limit = limit.clamp(1, 200);
    let lookup = index.pending.begin(
        window.label(),
        session.unwrap_or_default(),
        request.unwrap_or_default(),
        scope.clone(),
    )?;
    if let Some(uri) = &scope {
        let indexed = index
            .roots
            .lock()
            .values()
            .any(|root| matches_scope(&root.info.lock().uri, uri));
        if !indexed {
            if parsed.content.is_some() {
                return Err(AppError::Unsupported(
                    "Text search requires a local folder with text indexing enabled.".into(),
                ));
            }
            let provider = crate::vfs::rclone::RcloneProvider(
                window.state::<crate::cloud::Cloud>().inner().clone(),
            );
            let tools = window.state::<crate::tools::Tools>().inner().clone();
            let scope = uri.clone();
            let rows = lookup
                .files(scope.clone(), provider, tools, password, progress)
                .await?;
            return blocking(move || from_rows(&parsed, &scope, &rows, limit, &lookup.cancel))
                .await;
        }
    }
    blocking(move || run(index, parsed, scope, limit, lookup.cancel)).await
}
#[tauri::command]
pub fn search_cancel(window: WebviewWindow, session: Option<u64>) {
    window
        .state::<Index>()
        .pending
        .close(window.label(), session);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::{Root, Source};

    #[test]
    fn nested_folder_results_match_live_scans_and_skip_the_folder_itself() {
        let scratch = tempfile::tempdir().unwrap();
        let index = Index::new(scratch.path().to_owned());
        let dir = scratch.path().join("Album");
        let scope = local::uri(&dir).unwrap();
        let source = local::uri(scratch.path()).unwrap();
        let root = Root::new(Source::new(1, source.clone(), "test".into(), vec![], false));
        assert_eq!(search_prefix(&source, &source), None);
        let paths = [
            dir.clone(),
            dir.join("Album2"),
            dir.join("Album2").join("Album3"),
            scratch.path().join("Album-old").join("Album4"),
        ];
        let rows = paths
            .iter()
            .map(|p| Record::new(p.to_string_lossy().into_owned(), None, None))
            .collect();
        *root.rows.write() = Arena::tracked(rows);
        index.roots.lock().insert(1, root.clone());
        let expected = || {
            run(
                index.clone(),
                Query::parse("type:folder").unwrap(),
                Some(scope.clone()),
                10,
                CancellationToken::new(),
            )
            .unwrap()
            .into_iter()
            .map(|h| h.name)
            .collect::<Vec<_>>()
        };
        assert_eq!(expected(), ["Album2", "Album3"]);
        root.rows.write().update_paths(
            &[paths[2].to_string_lossy().into_owned()],
            vec![Record::new(
                dir.join("Album5").to_string_lossy().into_owned(),
                None,
                None,
            )],
        );
        assert_eq!(expected(), ["Album2", "Album5"]);
        #[cfg(windows)]
        {
            let VfsUri::Local { path } = &scope else {
                unreachable!()
            };
            let alt = VfsUri::Local {
                path: path.replace('\\', "/") + "/",
            };
            assert_eq!(search_prefix(&source, &alt), search_prefix(&source, &scope));
        }
    }

    #[test]
    fn nested_indexes_do_not_use_up_the_result_limit_with_repeated_paths() {
        let scratch = tempfile::tempdir().unwrap();
        let index = Index::new(scratch.path().to_owned());
        let mut dir = scratch.path().to_owned();
        let mut folders = Vec::new();
        for depth in 1..=5 {
            dir.push(format!("part-{depth}"));
            folders.push(local::uri(&dir).unwrap());
        }
        for (i, uri) in folders.iter().cloned().enumerate() {
            let id = i as i64;
            let root = Root::new(Source::new(id, uri, "test".into(), vec![], false));
            *root.rows.write() = (0..300)
                .rev()
                .map(|n| {
                    Record::new(
                        dir.join(format!("album_{n:03}.jpg"))
                            .to_str()
                            .unwrap()
                            .to_owned(),
                        Some(42),
                        None,
                    )
                })
                .collect::<Vec<_>>()
                .into();
            index.roots.lock().insert(id, root);
        }
        for scope in [None, folders.last().cloned()] {
            for limit in [2, 15, 120, 200] {
                let hits = run(
                    index.clone(),
                    Query::parse("album").unwrap(),
                    scope.clone(),
                    limit,
                    CancellationToken::new(),
                )
                .unwrap();
                assert_eq!(hits.len(), limit);
                for (i, hit) in hits.iter().enumerate() {
                    assert_eq!(hit.name, format!("album_{i:03}.jpg"));
                }
            }
        }
    }

    #[test]
    fn unified_lookup_keeps_accounts_distinct_and_deduplicates_overlapping_indexes() {
        let scratch = tempfile::tempdir().unwrap();
        let index = Index::new(scratch.path().to_owned());
        let local = local::uri(scratch.path()).unwrap();
        let remote = |name: &str, path: &str| VfsUri::Cloud {
            remote: name.into(),
            path: path.into(),
        };
        let file = "docs/invoice.txt";
        let local_file = scratch.path().join("invoice.txt");
        for (id, uri, paths) in [
            (1, local, vec![local_file.to_str().unwrap()]),
            (2, remote("Drive", ""), vec![file, "docs-old/invoice.txt"]),
            (3, remote("Dropbox", ""), vec![file]),
            (4, remote("Drive", "docs"), vec![file]),
        ] {
            let root = Root::new(Source::new(id, uri, "test".into(), vec![], false));
            *root.rows.write() = paths
                .into_iter()
                .map(|path| Record::new(path.into(), Some(23), None))
                .collect::<Vec<_>>()
                .into();
            index.roots.lock().insert(id, root);
        }
        let lookup = |scope| {
            run(
                index.clone(),
                Query::parse("invoice ext:txt").unwrap(),
                scope,
                50,
                CancellationToken::new(),
            )
            .unwrap()
            .into_iter()
            .map(|hit| hit.uri)
            .collect::<HashSet<_>>()
        };
        assert_eq!(
            lookup(None),
            HashSet::from([
                local::uri(&local_file).unwrap(),
                remote("Drive", file),
                remote("Drive", "docs-old/invoice.txt"),
                remote("Dropbox", file)
            ])
        );
        assert_eq!(
            lookup(Some(remote("Drive", "docs"))),
            HashSet::from([remote("Drive", file)])
        );
        assert_eq!(
            lookup(Some(remote("Dropbox", ""))),
            HashSet::from([remote("Dropbox", file)])
        );
        // A name-only lookup has no provider handle and creates no config.
        assert!(std::fs::read_dir(scratch.path()).unwrap().next().is_none());
    }
}
