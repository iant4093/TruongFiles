use super::*;
use crate::vfs::{FileProvider, LocalProvider};
use std::io::Write;
fn sample() -> (tempfile::TempDir, Database, PathBuf, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let db = Database::open(tmp.path()).unwrap();
    let from = tmp.path().join("song.txt");
    let dest = tmp.path().join("target");
    fs::create_dir(&dest).unwrap();
    fs::write(&from, b"abc").unwrap();
    (tmp, db, from, dest)
}

#[test]
fn transfers_handle_skips_explicit_replacement_and_auto_names() {
    let (_tmp, db, from, dir) = sample();
    let target = dir.join("song.txt");
    fs::write(&target, b"old").unwrap();
    let run = |policy| {
        transfer(
            &db,
            &mut Job::for_test(),
            std::slice::from_ref(&from),
            &dir,
            Mode::Copy,
            TransferPolicy::new(
                policy,
                vec![local_version(&target, &fs::metadata(&target).unwrap())],
            ),
        )
        .unwrap()
    };
    assert!(run(ConflictPolicy::Skip).contains("1 skipped"));
    assert_eq!(fs::read(&target).unwrap(), b"old");
    run(ConflictPolicy::AutoRename);
    assert_eq!(fs::read(dir.join("song (2).txt")).unwrap(), b"abc");
    assert_eq!(fs::read(&target).unwrap(), b"old");
    run(ConflictPolicy::Overwrite);
    assert_eq!(fs::read(&target).unwrap(), b"abc");
    assert_eq!(
        checksum(&target, |_| Ok(())).unwrap(),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert!(from.exists());
}

#[test]
fn publishing_never_clobbers_a_concurrent_writer() {
    let (_tmp, _db, from, _dir) = sample();
    let mut tmp = staging(&from).unwrap();
    tmp.write_all(b"test").unwrap();
    assert!(commit(tmp, &from, None).is_err());
    assert_eq!(fs::read(from).unwrap(), b"abc");
}

#[test]
fn publishing_a_replacement_stops_if_the_destination_changed_or_disappeared() {
    let (_temp, _db, path, _) = sample();
    let stage = || {
        let mut tmp = staging(&path).unwrap();
        tmp.write_all(b"edited").unwrap();
        tmp
    };
    let prior = stamp(&path).unwrap();
    let ready = stage();
    fs::write(&path, "other writer").unwrap();
    assert!(matches!(
        commit(ready, &path, Some(&prior)),
        Err(AppError::Conflict(_))
    ));
    assert_eq!(fs::read(&path).unwrap(), b"other writer");
    let next = stamp(&path).unwrap();
    let ready = stage();
    fs::remove_file(&path).unwrap();
    assert!(matches!(
        commit(ready, &path, Some(&next)),
        Err(AppError::Conflict(_))
    ));
    assert!(!path.exists());
    commit(stage(), &path, None).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"edited");
}

#[test]
fn group_move_and_undo_check_before_mutating() {
    let (_tmp, mut db, from, dir) = sample();
    let second = from.with_file_name("folder");
    fs::create_dir(&second).unwrap();
    let files = [from.clone(), second.clone()];
    transfer(
        &db,
        &mut Job::for_test(),
        &files,
        &dir,
        Mode::Move,
        ConflictPolicy::Skip,
    )
    .unwrap();
    assert!(!from.exists() && !second.exists());
    let id = peek(&db).unwrap().unwrap().id;
    fs::write(&from, b"newer").unwrap();
    assert!(undo(&mut db, id, false).is_err());
    assert!(!second.exists());
    fs::remove_file(&from).unwrap();
    undo(&mut db, id, false).unwrap();
    assert!(second.is_dir());
    assert_eq!(fs::read(&from).unwrap(), b"abc");
    assert!(peek(&db).unwrap().is_none());
}

#[test]
fn recursive_copies_reject_descendants_and_abort_cleanly() {
    let (tmp, db, _, dir) = sample();
    let child = dir.join("folder");
    fs::create_dir(&child).unwrap();
    fs::write(child.join("file"), b"test").unwrap();
    let targets = std::slice::from_ref(&dir);
    let mut job = Job::for_test();
    assert!(transfer(
        &db,
        &mut job,
        targets,
        &child,
        Mode::Copy,
        ConflictPolicy::AutoRename
    )
    .is_err());
    let other = tmp.path().join("out");
    fs::create_dir(&other).unwrap();
    transfer(
        &db,
        &mut job,
        targets,
        &other,
        Mode::Copy,
        ConflictPolicy::Skip,
    )
    .unwrap();
    assert_eq!(fs::read(other.join("target/folder/file")).unwrap(), b"test");
    job.cancel.cancel();
    assert!(matches!(
        transfer(
            &db,
            &mut job,
            targets,
            &other,
            Mode::Move,
            ConflictPolicy::AutoRename
        ),
        Err(AppError::Cancelled(_))
    ));
    assert!(dir.is_dir());
    assert_eq!(fs::read_dir(other).unwrap().count(), 1);
}

#[tokio::test]
async fn provider_roundtrip_and_cancelled_write() {
    let (_tmp, _db, from, dir) = sample();
    let target = local::uri(&dir.join("copy.txt")).unwrap();
    let source = local::uri(&from).unwrap();
    let file = LocalProvider.read(&source).await.unwrap();
    let token = tokio_util::sync::CancellationToken::new();
    LocalProvider
        .write(&target, file, ConflictPolicy::Skip, token.clone())
        .await
        .unwrap();
    assert_eq!(LocalProvider.stat(&target).await.unwrap().size, Some(3));
    token.cancel();
    let result = LocalProvider
        .write(
            &target,
            Box::new(std::io::Cursor::new(b"other")),
            ConflictPolicy::Overwrite,
            token,
        )
        .await;
    assert!(result.is_err());
    assert_eq!(fs::read(dir.join("copy.txt")).unwrap(), b"abc");
}

#[test]
fn case_changes_round_trip_without_replacing_distinct_names() {
    let (_tmp, mut db, source, _dest) = sample();
    let next = source.with_file_name("Song.txt");
    assert_eq!(
        rename(&source, &next, ConflictPolicy::Skip).unwrap(),
        Some(next.clone())
    );
    record(
        &db,
        "Name change",
        &[Reverse::capture(&next, Some(source.clone())).unwrap()],
    )
    .unwrap();
    let id = peek(&db).unwrap().unwrap().id;
    undo(&mut db, id, false).unwrap();
    let names = fs::read_dir(parent(&source).unwrap())
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .collect::<Vec<_>>();
    assert!(names.contains(&source.file_name().unwrap().to_os_string()));
}

#[test]
fn grouped_rename_rolls_back_a_mid_publish_cancellation() {
    let root = tempfile::tempdir().unwrap();
    let mut items = Vec::new();
    for i in 0..3 {
        let from = root.path().join(format!("before-{i}"));
        std::fs::write(&from, b"payload").unwrap();
        let to = root.path().join(format!("after-{i}"));
        items.push(super::Rename {
            stamp: super::stamp(&from).unwrap(),
            from,
            to,
        });
    }
    let mut count = 0;
    let result = super::group_names(&items, || {
        count += 1;
        if count == 8 {
            return Err(crate::error::AppError::Cancelled("test".into()));
        }
        Ok(())
    });
    assert!(result.is_err());
    assert!(items
        .iter()
        .all(|item| item.from.is_file() && !item.to.exists()));
    assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 3);
}

#[test]
fn colliding_moves_protect_all_inputs_before_any_replacement() {
    let (tmp, db, from, dir) = sample();
    let second = tmp.path().join("album/song.txt");
    fs::create_dir(second.parent().unwrap()).unwrap();
    fs::write(&second, b"second").unwrap();
    let old = dir.join("song.txt");
    fs::write(&old, b"already here").unwrap();
    let sources = [from.clone(), second.clone()];
    assert!(matches!(
        transfer(
            &db,
            &mut Job::for_test(),
            &sources,
            &dir,
            Mode::Move,
            ConflictPolicy::Overwrite
        ),
        Err(AppError::Conflict(_))
    ));
    assert_eq!(fs::read(&old).unwrap(), b"already here");
    assert_eq!(fs::read(&from).unwrap(), b"abc");
    assert_eq!(fs::read(&second).unwrap(), b"second");
    transfer(
        &db,
        &mut Job::for_test(),
        &sources,
        &dir,
        Mode::Move,
        ConflictPolicy::AutoRename,
    )
    .unwrap();
    assert_eq!(fs::read(&old).unwrap(), b"already here");
    assert_eq!(fs::read(dir.join("song (2).txt")).unwrap(), b"abc");
    assert_eq!(fs::read(dir.join("song (3).txt")).unwrap(), b"second");
}

#[test]
fn cross_volume_move_verifies_before_recycling_and_keeps_both_if_unsupported() {
    for folder in [false, true] {
        let (tmp, _db, file, dest) = sample();
        let from = if folder {
            let dir = tmp.path().join("source");
            fs::create_dir_all(dir.join("nested")).unwrap();
            fs::write(dir.join("nested/original.txt"), b"abc").unwrap();
            dir
        } else {
            file
        };
        let target = dest.join(leaf(&from).unwrap());
        let input = if folder {
            from.join("nested/original.txt")
        } else {
            from.clone()
        };
        let output = if folder {
            target.join("nested/original.txt")
        } else {
            target.clone()
        };
        let mut job = Job::for_test();
        let mut run = CopyRun {
            job: &mut job,
            verify: true,
            done: 0,
            total: None,
            files: None,
        };
        let mut called = false;
        let error = run
            .staged(&from, &target, None, |source| {
                assert_eq!(source, from);
                assert_eq!(fs::read(&input)?, fs::read(&output)?);
                called = true;
                Err(AppError::Unsupported("No recycle bin in fixture.".into()))
            })
            .unwrap_err();
        drop(run);
        assert!(called);
        assert!(error.to_string().contains("Original retained"));
        assert_eq!(fs::read(&input).unwrap(), b"abc");
        assert_eq!(fs::read(&output).unwrap(), b"abc");
        assert_eq!(fs::read_dir(dest).unwrap().count(), 1);
    }
}

#[test]
fn cancellation_never_recycles_or_leaves_staging_files() {
    let (_tmp, _db, from, dir) = sample();
    let mut job = Job::for_test();
    job.cancel.cancel();
    let mut run = CopyRun {
        job: &mut job,
        verify: true,
        done: 0,
        total: None,
        files: None,
    };
    let result = run.staged(&from, &dir.join("target.txt"), None, |_| {
        panic!("unexpected recycle")
    });
    assert!(matches!(result, Err(AppError::Cancelled(_))));
    drop(run);
    assert!(from.is_file());
    assert_eq!(fs::read_dir(dir).unwrap().count(), 0);
}

#[test]
fn published_copy_retains_metadata_and_remains_independent() {
    let (_tmp, db, from, dir) = sample();
    let modified = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_612_345_678);
    #[cfg(windows)]
    {
        let mark = from.with_file_name("song.txt:Zone.Identifier");
        fs::write(mark, b"[ZoneTransfer]\r\nZoneId=3\r\n").unwrap();
    }
    File::options()
        .write(true)
        .open(&from)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    let target = dir.join("song.txt");
    transfer(
        &db,
        &mut Job::for_test(),
        std::slice::from_ref(&from),
        &dir,
        Mode::Copy,
        ConflictPolicy::Skip,
    )
    .unwrap();
    assert_eq!(fs::metadata(&target).unwrap().modified().unwrap(), modified);
    #[cfg(windows)]
    assert_eq!(
        fs::read(target.with_file_name("song.txt:Zone.Identifier")).unwrap(),
        b"[ZoneTransfer]\r\nZoneId=3\r\n"
    );
    fs::write(&from, "edited").unwrap();
    assert_eq!(fs::read(&target).unwrap(), b"abc");
    assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
}

#[test]
fn publishing_native_copies_rechecks_target_and_keeps_incoming_changes() {
    let (_tmp, _db, from, dir) = sample();
    let target = dir.join("song.txt");
    let mut job = Job::for_test();
    let mut run = CopyRun {
        job: &mut job,
        verify: true,
        done: 0,
        total: None,
        files: None,
    };
    let staged = run.stage_file(&target).unwrap();
    run.file(&from, &staged).unwrap();
    fs::write(&target, "appeared").unwrap();
    assert!(run.publish(&staged, &target, None).is_err());
    let old = stamp(&target).unwrap();
    fs::write(&target, "modified since review").unwrap();
    assert!(run.publish(&staged, &target, Some(&old)).is_err());
    drop(run);
    assert_eq!(fs::read(&target).unwrap(), b"modified since review");
    assert_eq!(fs::read(&from).unwrap(), b"abc");
    assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
}

#[cfg(windows)]
#[test]
fn windows_native_copy_cancels_in_flight_and_refuses_existing_paths() {
    let (_tmp, _db, from, dir) = sample();
    let to = dir.join("new item");
    fs::write(&from, vec![2; 3 * 1024 * 1024]).unwrap();
    let mut called = false;
    let result = crate::platform::copy_file_new(&from, &to, |_| {
        called = true;
        false
    });
    assert!(called);
    assert!(result.is_err());
    assert!(!to.exists());
    fs::write(&to, b"older").unwrap();
    assert!(crate::platform::copy_file_new(&from, &to, |_| true).is_err());
    assert_eq!(fs::read(&to).unwrap(), b"older");
}

#[test]
fn replacement_consent_is_limited_to_the_reviewed_path_and_version() {
    let (_tmp, db, from, dir) = sample();
    let old = dir.join("song.txt");
    fs::write(&old, b"original").unwrap();
    let reviewed = local_version(&old, &fs::metadata(&old).unwrap());
    let apply = |versions| {
        transfer(
            &db,
            &mut Job::for_test(),
            std::slice::from_ref(&from),
            &dir,
            Mode::Move,
            TransferPolicy::new(ConflictPolicy::Overwrite, versions),
        )
    };
    // A destination which appeared since the user reviewed a different name.
    assert!(matches!(
        apply(vec!["other".into()]),
        Err(AppError::Conflict(_))
    ));
    fs::write(&old, b"changed while the prompt was open").unwrap();
    assert!(matches!(apply(vec![reviewed]), Err(AppError::Conflict(_))));
    assert_eq!(
        fs::read(&old).unwrap(),
        b"changed while the prompt was open"
    );
    assert_eq!(fs::read(&from).unwrap(), b"abc");
    apply(vec![local_version(&old, &fs::metadata(&old).unwrap())]).unwrap();
    assert_eq!(fs::read(&old).unwrap(), b"abc");
    assert!(!from.exists());
}

#[test]
fn keep_both_preserves_compound_extensions_and_hidden_names() {
    let tmp = tempfile::tempdir().unwrap();
    for (name, expected) in [
        ("Trương.TAR.GZ", "Trương (2).TAR.GZ"),
        ("data.backup.tar.zst", "data.backup (2).tar.zst"),
        ("分割.7z.001", "分割 (2).7z.001"),
        ("invoice.2026.pdf", "invoice.2026 (2).pdf"),
        (".env", ".env (2)"),
        ("📦.tar.bz2", "📦 (2).tar.bz2"),
    ] {
        let file = tmp.path().join(name);
        fs::write(&file, []).unwrap();
        let proposed = destination(&file, ConflictPolicy::AutoRename, false)
            .unwrap()
            .unwrap();
        assert_eq!(leaf(&proposed).unwrap(), expected);
        assert_eq!(local::is_archive(name), local::is_archive(expected));
        assert_eq!(local::name_parts(name, true), (name, ""));
    }
}

#[test]
fn queued_replace_checks_last_destination_before_moving_or_copying_the_first() {
    let (tmp, db, first, dest) = sample();
    let second = tmp.path().join("draft.md");
    fs::write(&second, b"new draft").unwrap();
    let target1 = dest.join("song.txt");
    let target2 = dest.join("draft.md");
    fs::write(&target1, b"old song").unwrap();
    fs::write(&target2, b"old draft").unwrap();
    let reviewed =
        [&target1, &target2].map(|target| local_version(target, &fs::metadata(target).unwrap()));
    let apply = |mode| {
        transfer(
            &db,
            &mut Job::for_test(),
            &[first.clone(), second.clone()],
            &dest,
            mode,
            TransferPolicy::new(ConflictPolicy::Overwrite, reviewed.to_vec()),
        )
    };
    fs::write(&target2, b"edited since review").unwrap();
    for mode in [Mode::Move, Mode::Copy] {
        assert!(matches!(apply(mode), Err(AppError::Conflict(_))));
        assert_eq!(fs::read(&target1).unwrap(), b"old song");
        assert_eq!(fs::read(&target2).unwrap(), b"edited since review");
    }
    fs::remove_file(&target2).unwrap();
    assert!(matches!(apply(Mode::Move), Err(AppError::Conflict(_))));
    assert_eq!(fs::read(&target1).unwrap(), b"old song");
    assert_eq!(fs::read(&first).unwrap(), b"abc");
    assert_eq!(fs::read(&second).unwrap(), b"new draft");
    assert!(!target2.exists());
    assert!(peek(&db).unwrap().is_none());
}

#[test]
fn read_only_targets_cannot_be_replaced_even_if_the_stamp_matches() {
    let (_tmp, _db, from, dir) = sample();
    let target = dir.join("song.txt");
    fs::write(&target, b"old").unwrap();
    let writable = fs::metadata(&target).unwrap().permissions();
    let mut locked = writable.clone();
    locked.set_readonly(true);
    let expected = stamp(&target).unwrap();
    fs::set_permissions(&target, locked).unwrap();
    let review = super::super::review::Conflicts::default()
        .local_target(&target)
        .unwrap()
        .unwrap();
    let mut job = Job::for_test();
    let mut run = CopyRun {
        job: &mut job,
        verify: false,
        done: 0,
        total: None,
        files: None,
    };
    let stage = run.stage_file(&target).unwrap();
    run.file(&from, &stage).unwrap();
    let result = run.publish(&stage, &target, Some(&expected));
    let blocked = destination(&target, ConflictPolicy::Overwrite, false);
    fs::set_permissions(&target, writable).unwrap();
    assert!(matches!(result, Err(AppError::Conflict(_))));
    assert!(matches!(blocked, Err(AppError::Conflict(_))));
    assert_eq!(serde_json::to_value(review).unwrap()[0], "read_only");
    assert_eq!(fs::read(&target).unwrap(), b"old");
}
