use crate::{
    commands::AppState,
    db::Database,
    error::{blocking, AppError, ResultOf},
    jobs::{Description, Progress},
    vfs::{
        local::{self, native, safe_name},
        ops::{self, Mode, Reverse, UndoInfo},
        review::RemovalCheck,
        ConflictPolicy, DeleteMode, FileEntry, VfsUri,
    },
};
use serde::Deserialize;
use std::{
    fs,
    path::{Path, PathBuf},
};
use tauri::{ipc::Channel, AppHandle, Manager, State};

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Mutation {
    Mkdir { folder: VfsUri, name: String },
    Create { folder: VfsUri, name: String },
    Rename { source: VfsUri, name: String },
}

fn mutate(data: &Path, op: Mutation) -> ResultOf<FileEntry> {
    let db = Database::open(data)?;
    let path = match op {
        Mutation::Mkdir { folder, name } => {
            safe_name(&name)?;
            let path = native(&folder)?.join(&name);
            fs::create_dir(&path)?;
            ops::record(
                &db,
                &format!("Create folder “{name}”"),
                &[Reverse::capture(&path, None)?],
            )?;
            path
        }
        Mutation::Create { folder, name } => {
            safe_name(&name)?;
            let path = native(&folder)?.join(name);
            fs::File::create_new(&path)?;
            path
        }
        Mutation::Rename { source, name } => {
            safe_name(&name)?;
            let from = native(&source)?;
            let old = ops::leaf(&from)?;
            let target = from.with_file_name(&name);
            if old != name {
                if ops::rename(&from, &target, ConflictPolicy::Skip)?.is_none() {
                    return Err(AppError::Conflict("An item already has that name.".into()));
                }
                ops::record(
                    &db,
                    &format!("Rename “{old}” to “{name}”"),
                    &[Reverse::capture(&target, Some(from.clone()))?],
                )?;
            }
            target
        }
    };
    local::stat(&path)
}

fn mutate_remote(
    provider: crate::vfs::rclone::RcloneProvider,
    op: Mutation,
) -> ResultOf<FileEntry> {
    use crate::vfs::rclone::Remote;
    let target = match op {
        Mutation::Mkdir { folder, name } => {
            safe_name(&name)?;
            let uri = Remote::parse(&folder)?.child(&name)?.uri();
            provider.new_folder(&uri)?;
            uri
        }
        Mutation::Create { folder, name } => {
            safe_name(&name)?;
            let uri = Remote::parse(&folder)?.child(&name)?.uri();
            provider.write_bytes(&uri, &[], false)?;
            uri
        }
        Mutation::Rename { source, name } => {
            safe_name(&name)?;
            let uri = Remote::parse(&source)?.sibling(&name)?.uri();
            let mut job = crate::jobs::Job::detached(tokio_util::sync::CancellationToken::new());
            provider.rename_item(&source, &uri, ConflictPolicy::Skip, &mut job)?;
            uri
        }
    };
    provider.inspect(&target)?.ok_or_else(|| {
        AppError::NotFound(
            "The service hasn’t listed the new item yet. Refresh this folder.".into(),
        )
    })
}
#[tauri::command]
pub async fn vfs_mutate(
    state: State<'_, AppState>,
    op: Mutation,
    cloud: State<'_, crate::cloud::Cloud>,
) -> ResultOf<FileEntry> {
    let _activity = state.begin_action()?;
    let location = match &op {
        Mutation::Mkdir { folder, .. } | Mutation::Create { folder, .. } => folder,
        Mutation::Rename { source, .. } => source,
    };
    if matches!(location, VfsUri::Cloud { .. }) {
        let provider = crate::vfs::rclone::RcloneProvider(cloud.inner().clone());
        return blocking(move || mutate_remote(provider, op)).await;
    }
    let data = state.data_dir.join("data");
    blocking(move || mutate(&data, op)).await
}

#[tauri::command]
pub async fn vfs_undo_info(state: State<'_, AppState>) -> ResultOf<Option<UndoInfo>> {
    let data = state.data_dir.join("data");
    blocking(move || ops::peek(&Database::open(&data)?)).await
}

#[tauri::command]
pub async fn vfs_undo(state: State<'_, AppState>, id: i64, discard: bool) -> ResultOf<()> {
    let _activity = state.begin_action()?;
    let data = state.data_dir.join("data");
    blocking(move || ops::undo(&mut Database::open(&data)?, id, discard)).await
}

fn deletion(permanent: bool, confirmed: bool) -> ResultOf<DeleteMode> {
    match (permanent, confirmed) {
        (false, _) => Ok(DeleteMode::Trash),
        (true, true) => Ok(DeleteMode::PermanentConfirmed),
        (true, false) => Err(AppError::PermissionDenied(
            "Confirm permanent deletion first.".into(),
        )),
    }
}

fn check_removal_batch(sources: &[VfsUri], reviewed: &[RemovalCheck]) -> ResultOf<()> {
    if sources.is_empty() || sources.len() != reviewed.len() {
        return Err(AppError::InvalidLocation(
            "Select the items again before removing them.".into(),
        ));
    }
    Ok(())
}

fn local_removals(
    sources: &[VfsUri],
    reviewed: &[RemovalCheck],
    job: &crate::jobs::Job,
) -> ResultOf<Vec<(PathBuf, ops::Stamp)>> {
    // Check the entire selection before touching its first item, then keep
    // precise native timestamps for another check at each removal.
    let mut items = Vec::with_capacity(sources.len());
    for (uri, selected) in sources.iter().zip(reviewed) {
        job.checkpoint()?;
        let path = native(uri)?;
        ops::leaf(&path)?;
        let meta = fs::symlink_metadata(&path)?;
        let stamp = ops::Stamp::from(&meta);
        selected.check(&local::entry(&path, meta)?)?;
        items.push((path, stamp));
    }
    Ok(items)
}

#[tauri::command]
pub async fn job_delete(
    app: AppHandle,
    state: State<'_, AppState>,
    sources: Vec<VfsUri>,
    reviewed: Vec<RemovalCheck>,
    permanent: bool,
    confirmed: bool,
    on_progress: Channel<Progress>,
) -> ResultOf<u64> {
    let mode = deletion(permanent, confirmed)?;
    check_removal_batch(&sources, &reviewed)?;
    let provider =
        crate::vfs::rclone::RcloneProvider(app.state::<crate::cloud::Cloud>().inner().clone());
    let verb = if permanent {
        "Permanently delete"
    } else {
        "Move to Trash"
    };
    state.jobs.start(
        app,
        Description::files(verb, &sources, None, true),
        false,
        on_progress,
        move |mut job| {
            blocking(move || {
                if sources.iter().any(|s| matches!(s, VfsUri::Cloud { .. })) {
                    for uri in &sources {
                        crate::vfs::rclone::Remote::parse(uri)?.leaf()?;
                    }
                    for (uri, check) in sources.iter().zip(&reviewed) {
                        job.checkpoint()?;
                        provider.remove_checked(uri, mode, &mut job, Some(check))?;
                    }
                    return Ok(format!("{} completed", sources.len()));
                }
                let paths = local_removals(&sources, &reviewed, &job)?;
                for (path, before) in &paths {
                    job.checkpoint()?;
                    ops::delete_checked(path, mode, Some(before))?;
                }
                Ok(format!("{} completed", paths.len()))
            })
        },
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Transfer {
    pub sources: Vec<VfsUri>,
    pub dest: VfsUri,
    pub mode: Mode,
    pub conflict: ConflictPolicy,
    #[serde(default)]
    pub reviewed: Vec<String>,
    pub password: Option<String>,
}

#[tauri::command]
pub async fn job_transfer(
    app: AppHandle,
    state: State<'_, AppState>,
    request: Transfer,
    on_progress: Channel<Progress>,
) -> ResultOf<u64> {
    let data = state.data_dir.join("data");
    let Transfer {
        sources,
        dest,
        mode,
        conflict,
        reviewed,
        password,
    } = request;
    let tools = app.state::<crate::tools::Tools>().inner().clone();
    let verb = if mode == Mode::Copy { "Copy" } else { "Move" };
    let label = Description::files(verb, &sources, Some(&dest), mode == Mode::Move);
    let remote = matches!(dest, VfsUri::Cloud { .. })
        || sources.iter().any(|s| matches!(s, VfsUri::Cloud { .. }));
    let provider =
        crate::vfs::rclone::RcloneProvider(app.state::<crate::cloud::Cloud>().inner().clone());
    state
        .jobs
        .start(app, label, !remote, on_progress, move |mut job| {
            blocking(move || {
                let rules = ops::TransferPolicy::new(conflict, reviewed);
                if sources.iter().any(|s| matches!(s, VfsUri::Archive { .. })) {
                    if matches!(conflict, ConflictPolicy::Overwrite) {
                        return Err(AppError::Conflict("Extract with Keep both or Skip.".into()));
                    }
                    if mode == Mode::Move {
                        return Err(AppError::Unsupported(
                            "Archive items can only be copied.".into(),
                        ));
                    }
                    if matches!(dest, VfsUri::Cloud { .. }) {
                        let temp = tempfile::tempdir()?;
                        let extracted = crate::jobs::archive_ops::from_virtual(
                            &tools,
                            &sources,
                            temp.path(),
                            password.as_deref(),
                            ConflictPolicy::AutoRename,
                            &mut job,
                        )?;
                        let upload = extracted
                            .iter()
                            .map(|path| local::uri(path))
                            .collect::<ResultOf<Vec<_>>>()?;
                        return provider.transfer(&upload, &dest, Mode::Copy, conflict, &mut job);
                    }
                    let items = crate::jobs::archive_ops::from_virtual(
                        &tools,
                        &sources,
                        &native(&dest)?,
                        password.as_deref(),
                        conflict,
                        &mut job,
                    )?;
                    return Ok(format!("{} extracted", items.len()));
                }
                if remote {
                    return provider.transfer(&sources, &dest, mode, rules, &mut job);
                }
                let paths = sources.iter().map(native).collect::<ResultOf<Vec<_>>>()?;
                ops::transfer(
                    &Database::open(&data)?,
                    &mut job,
                    &paths,
                    &native(&dest)?,
                    mode,
                    rules,
                )
            })
        })
}

#[tauri::command]
pub async fn vfs_checksum(
    app: AppHandle,
    password: Option<String>,
    cloud: State<'_, crate::cloud::Cloud>,
    state: State<'_, AppState>,
    uri: VfsUri,
    on_progress: Channel<Progress>,
) -> ResultOf<String> {
    let provider = crate::vfs::rclone::RcloneProvider(cloud.inner().clone());
    let tools = app.state::<crate::tools::Tools>().inner().clone();
    let (_, handle) = state.jobs.submit(Some(on_progress), move |mut job| {
        blocking(move || {
            job.checkpoint()?;
            if matches!(uri, VfsUri::Archive { .. }) {
                return crate::jobs::archive_ops::checksum(
                    &tools,
                    &uri,
                    password.as_deref(),
                    &mut job,
                );
            }
            if matches!(uri, VfsUri::Cloud { .. }) {
                return provider.checksum(&uri, &mut job);
            }
            let path = native(&uri)?;
            let size = fs::symlink_metadata(&path)?.len();
            ops::checksum(&path, |done| {
                job.checkpoint()?;
                job.report(done, Some(size));
                Ok(())
            })
        })
    })?;
    handle.await.map_err(|e| AppError::Worker(e.to_string()))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vfs::local::uri;
    #[test]
    fn permanent_deletion_requires_confirmation() {
        assert!(deletion(true, false).is_err());
        assert!(matches!(deletion(false, true).unwrap(), DeleteMode::Trash));
        assert!(matches!(
            deletion(true, true).unwrap(),
            DeleteMode::PermanentConfirmed
        ));
    }
    #[test]
    fn removal_preflight_checks_every_item_and_rejects_reused_names() {
        let tmp = tempfile::tempdir().unwrap();
        let a = tmp.path().join("first.txt");
        let b = tmp.path().join("last.txt");
        fs::write(&a, b"original").unwrap();
        fs::write(&b, b"original").unwrap();
        let entries = [local::stat(&a).unwrap(), local::stat(&b).unwrap()];
        let sources = entries.each_ref().map(|f| f.uri.clone());
        let checks = entries.each_ref().map(RemovalCheck::for_entry);
        let job = crate::jobs::Job::for_test();
        assert!(check_removal_batch(&[], &[]).is_err());
        assert!(check_removal_batch(&sources, &checks[..1]).is_err());
        check_removal_batch(&sources, &checks).unwrap();
        let plan = local_removals(&sources, &checks, &job).unwrap();
        assert_eq!(plan.len(), 2);
        fs::rename(&b, tmp.path().join("old.txt")).unwrap();
        fs::create_dir(&b).unwrap();
        fs::write(b.join("keep"), b"safe").unwrap();
        assert!(matches!(
            local_removals(&sources, &checks, &job),
            Err(AppError::Conflict(_))
        ));
        assert!(matches!(
            ops::delete_checked(&b, DeleteMode::PermanentConfirmed, Some(&plan[1].1)),
            Err(AppError::Conflict(_))
        ));
        assert_eq!(fs::read(b.join("keep")).unwrap(), b"safe");
        assert_eq!(fs::read(&a).unwrap(), b"original");
        fs::write(&a, b"new bytes").unwrap();
        assert!(local_removals(&sources[..1], &checks[..1], &job).is_err());
        job.cancel.cancel();
        assert!(matches!(
            local_removals(&sources, &checks, &job),
            Err(AppError::Cancelled(_))
        ));
    }

    #[test]
    fn removal_checks_available_times_type_and_size_even_on_cached_rows() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("item");
        fs::write(&p, b"file").unwrap();
        let mut entry = local::stat(&p).unwrap();
        let expected = RemovalCheck::for_entry(&entry);
        entry.modified_ms = entry.modified_ms.map(|v| v - 1000);
        assert!(expected.check(&entry).is_err());
        entry.modified_ms = None;
        let no_time = RemovalCheck::for_entry(&entry);
        no_time.check(&local::stat(&p).unwrap()).unwrap();
        entry.is_symlink = true;
        assert!(no_time.check(&entry).is_err());
        entry.is_symlink = false;
        entry.size = Some(2);
        assert!(no_time.check(&entry).is_err());
    }

    #[test]
    fn undo_renames_and_never_removes_nonempty_folders() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let folder = uri(dir).unwrap();
        let created = mutate(
            dir,
            Mutation::Mkdir {
                folder,
                name: "Holiday".into(),
            },
        )
        .unwrap();
        let sub = dir.join("Holiday");
        let mut db = Database::open(dir).unwrap();
        let first = ops::peek(&db).unwrap().unwrap().id;
        let file = mutate(
            dir,
            Mutation::Create {
                folder: created.uri,
                name: "file.txt".into(),
            },
        )
        .unwrap();
        let new = mutate(
            dir,
            Mutation::Rename {
                source: file.uri,
                name: "Truong.txt".into(),
            },
        )
        .unwrap();
        let second = ops::peek(&db).unwrap().unwrap().id;
        assert!(ops::undo(&mut db, first, false).is_err());
        fs::write(sub.join("file.txt"), b"new").unwrap();
        assert!(ops::undo(&mut db, second, false).is_err());
        assert_eq!(fs::read(sub.join("file.txt")).unwrap(), b"new");
        fs::remove_file(sub.join("file.txt")).unwrap();
        ops::undo(&mut db, second, false).unwrap();
        assert!(!native(&new.uri).unwrap().exists());
        assert!(sub.join("file.txt").is_file());
        assert!(ops::undo(&mut db, first, false).is_err());
        assert!(sub.exists());
    }
}
