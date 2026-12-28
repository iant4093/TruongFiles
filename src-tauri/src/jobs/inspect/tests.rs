use super::*;
use crate::jobs::Job;
use std::fs;
fn options(source: &Path, destination: Option<&Path>) -> Options {
    Options {
        source: local::uri(source).unwrap(),
        destination: destination.map(|p| local::uri(p).unwrap()),
        include_hidden: false,
        verify: true,
    }
}
fn review(source: &Path, destination: Option<&Path>) -> Plan {
    scan::review(
        options(source, destination),
        &CancellationToken::new(),
        None,
    )
    .unwrap()
}
#[test]
fn compare_safe_sync_preserves_extra_names_and_verifies_content() {
    let root = tempfile::tempdir().unwrap();
    let left = root.path().join("Photos");
    let right = root.path().join("Backup");
    fs::create_dir_all(left.join("sub/empty")).unwrap();
    fs::create_dir(&right).unwrap();
    fs::write(left.join("sub/new.bin"), b"hi").unwrap();
    fs::write(left.join("same"), b"same").unwrap();
    fs::write(right.join("same"), b"same").unwrap();
    fs::write(left.join("edit"), b"new!").unwrap();
    fs::write(right.join("edit"), b"old!").unwrap();
    fs::write(right.join("extra"), b"keep").unwrap();
    fs::write(left.join(".ignore"), b"hidden").unwrap();
    let plan = review(&left, Some(&right));
    assert_eq!(plan.same, 1);
    assert_eq!(plan.skipped, 1);
    let report = plan.report("test".into()).unwrap();
    assert_eq!(
        report
            .rows
            .iter()
            .filter(|r| r.status == Status::Missing)
            .count(),
        3
    );
    let extra = plan
        .items
        .iter()
        .position(|r| r.status == Status::Extra)
        .unwrap();
    let edit = plan
        .items
        .iter()
        .position(|r| r.status == Status::Different)
        .unwrap();
    assert!(plan.validate(&[edit], false, false).is_err());
    assert!(plan.validate(&[extra], true, false).is_err());
    assert!(plan.validate(&[edit, edit], true, false).is_err());
    let ids = (0..plan.items.len())
        .filter(|&i| i != extra)
        .collect::<Vec<_>>();
    plan.validate(&ids, true, false).unwrap();
    apply::synchronize(&plan, &ids, &mut Job::for_test()).unwrap();
    assert!(right.join("sub/empty").is_dir());
    assert_eq!(fs::read(right.join("sub/new.bin")).unwrap(), b"hi");
    assert_eq!(fs::read(right.join("extra")).unwrap(), b"keep");
    assert_eq!(fs::read(right.join("edit")).unwrap(), b"new!");
    assert!(!right.join(".ignore").exists());
    let fresh = review(&left, Some(&right));
    assert_eq!(fresh.same, 3);
    assert_eq!(fresh.items.len(), 1);
    assert_eq!(fresh.items[0].status, Status::Extra);
}
#[test]
fn compare_rejects_nested_roots_file_directory_mismatches_and_late_writes() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("src");
    let dst = tmp.path().join("dst");
    fs::create_dir_all(src.join("name")).unwrap();
    fs::create_dir_all(&dst).unwrap();
    fs::write(dst.join("name"), b"file").unwrap();
    fs::write(src.join("name/inner"), b"inside").unwrap();
    fs::write(src.join("a"), b"first").unwrap();
    fs::write(src.join("z"), b"last").unwrap();
    assert!(scan::roots(&src, Some(&src)).is_err());
    assert!(scan::roots(&src, Some(tmp.path())).is_err());
    let plan = review(&src, Some(&dst));
    assert!(plan.items.iter().any(|r| r.status == Status::Blocked));
    let ids = plan
        .items
        .iter()
        .enumerate()
        .filter_map(|(i, r)| (r.status == Status::Missing).then_some(i))
        .collect::<Vec<_>>();
    assert_eq!(ids.len(), 2);
    fs::write(dst.join("z"), b"outside change").unwrap();
    assert!(apply::synchronize(&plan, &ids, &mut Job::for_test()).is_err());
    assert_eq!(fs::read(dst.join("z")).unwrap(), b"outside change");
    assert!(!dst.join("a").exists());
    let cancel = CancellationToken::new();
    cancel.cancel();
    assert!(matches!(
        scan::review(options(&src, None), &cancel, None),
        Err(AppError::Cancelled(_))
    ));
}
#[test]
fn duplicates_compare_middle_bytes_exclude_hardlinks_and_preserve_one_rechecked_copy() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let a = dir.join("a");
    let b = dir.join("b");
    let mut data = vec![7; 256 * 1024];
    fs::write(&a, &data).unwrap();
    fs::write(&b, &data).unwrap();
    fs::hard_link(&a, dir.join("hard-link")).unwrap();
    data[100_000] = 9;
    fs::write(dir.join("different-middle"), &data).unwrap();
    fs::write(dir.join("empty1"), b"").unwrap();
    fs::write(dir.join("empty2"), b"").unwrap();
    let plan = review(dir, None);
    assert_eq!(plan.items.len(), 2);
    assert_eq!(plan.items[0].relative, "a");
    assert_eq!(plan.items[1].relative, "b");
    assert!(plan.validate(&[0, 1], true, true).is_err());
    assert!(plan.validate(&[0], false, true).is_err());
    assert!(plan.validate(&[0], true, false).is_err());
    let mut recycled = Vec::new();
    // Inject a recorder. These tests never touch the real system Trash.
    apply::duplicates(&plan, &[1], &mut Job::for_test(), |path| {
        recycled.push(path.to_owned());
        Ok(())
    })
    .unwrap();
    assert_eq!(recycled, vec![b.clone()]);
    fs::write(&a, b"keeper changed").unwrap();
    assert!(
        apply::duplicates(&plan, &[1], &mut Job::for_test(), |_| panic!(
            "unexpected deletion"
        ))
        .is_err()
    );
    assert!(b.exists());
}
#[test]
fn review_tokens_are_window_bound_and_cancel_superseded_work() {
    let reviews = Reviews::default();
    let (cancel, token) = reviews.begin("one", 3).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let result = Arc::new(review(dir.path(), None));
    reviews.0.lock().get_mut("one").unwrap().plan = Some(result);
    assert!(reviews.plan("two", &token).is_err());
    assert!(reviews.plan("one", &token).is_ok());
    assert!(reviews.begin("one", 2).is_err());
    reviews.begin("one", 4).unwrap();
    assert!(cancel.is_cancelled());
    assert!(reviews.plan("one", &token).is_err());
    reviews.stop("one", Some(3));
    assert!(reviews.0.lock().contains_key("one"));
    reviews.stop("one", None);
    assert!(reviews.0.lock().is_empty());
}

#[test]
fn replacement_folder_does_not_inherit_a_review_even_if_the_target_is_missing() {
    let home = tempfile::tempdir().unwrap();
    let src = home.path().join("source");
    let dst = home.path().join("dest");
    fs::create_dir(&src).unwrap();
    fs::create_dir(&dst).unwrap();
    fs::write(src.join("file"), b"from source").unwrap();
    let plan = review(&src, Some(&dst));
    fs::rename(&dst, home.path().join("moved")).unwrap();
    fs::create_dir(&dst).unwrap();
    assert!(matches!(
        apply::synchronize(&plan, &[0], &mut Job::for_test()),
        Err(AppError::Conflict(_))
    ));
    assert!(!dst.join("file").exists());
    assert!(!home.path().join("moved/file").exists());
}
#[test]
fn overlapping_cleanup_reviews_cannot_remove_both_copies() {
    let home = tempfile::tempdir().unwrap();
    let folder = home.path().join("photos");
    fs::create_dir(&folder).unwrap();
    for name in ["a", "b"] {
        fs::write(folder.join(name), b"same").unwrap();
    }
    let first = review(&folder, None);
    let second = review(&folder, None);
    let waiting = std::sync::Barrier::new(2);
    let attempt = |plan: &Plan, index: usize| {
        waiting.wait();
        apply::duplicates(plan, &[index], &mut Job::for_test(), |path| {
            // Only move the fixture into another part of this temporary directory.
            std::thread::sleep(std::time::Duration::from_millis(50));
            fs::rename(path, home.path().join(format!("removed-{index}")))?;
            Ok(())
        })
        .is_ok()
    };
    std::thread::scope(|scope| {
        let other = scope.spawn(|| attempt(&second, 1));
        let one = attempt(&first, 0);
        assert_ne!(one, other.join().unwrap());
    });
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
}
