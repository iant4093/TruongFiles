use super::*;
use crate::jobs::Job;
use std::fs;

fn target(root: &Root, relative: &str, create: bool) -> ResultOf<PathBuf> {
    let mut path = root.current()?.to_owned();
    let mut parts = relative.split('/').peekable();
    while let Some(part) = parts.next() {
        local::safe_name(part)?;
        path.push(part);
        if parts.peek().is_none() {
            break;
        }
        match ops::existing(&path)? {
            Some(meta) if !local::link(&meta) && meta.is_dir() && !local::offline(&meta) => {}
            Some(_) => return Err(changed()),
            None if create => fs::create_dir(&path)?,
            None => {}
        }
    }
    Ok(path)
}

fn current(root: &Root, row: &Item, item: &Entry) -> ResultOf<()> {
    if target(root, &row.relative, false)? != item.path
        || ops::Stamp::from(&ops::regular(&item.path)?) != item.stamp
    {
        return Err(changed());
    }
    Ok(())
}

fn preflight(plan: &Plan, row: &Item, dest: &Root, job: &Job) -> ResultOf<()> {
    let src = row.left.as_ref().ok_or_else(invalid)?;
    current(&plan.source, row, src)?;
    if let Some(prior) = row.right.as_ref() {
        current(dest, row, prior)?;
        if prior.dir || src.dir || prior.path == src.path {
            return Err(changed());
        }
        for item in [src, prior] {
            if let Some(expected) = &item.digest {
                if ops::checksum(&item.path, |_| job.checkpoint())? != *expected {
                    return Err(changed());
                }
            }
        }
    } else if ops::existing(&target(dest, &row.relative, false)?)?.is_some() {
        return Err(changed());
    }
    Ok(())
}

pub(super) fn synchronize(plan: &Plan, selected: &[usize], job: &mut Job) -> ResultOf<String> {
    let destination = plan.destination.as_ref().ok_or_else(invalid)?;
    scan::roots(plan.source.current()?, Some(destination.current()?))?;
    let mut total = 0u64;
    for &index in selected {
        job.checkpoint()?;
        let row = plan.items.get(index).ok_or_else(invalid)?;
        if !matches!(row.status, Status::Missing | Status::Different) {
            return Err(invalid());
        }
        preflight(plan, row, destination, job)?;
        total = total.saturating_add(row.left.as_ref().ok_or_else(invalid)?.size);
    }
    job.report(0, Some(total));
    let mut run = ops::SyncRun::new(job, total);
    let mut created = 0;
    let mut replaced = 0;
    for &i in selected {
        run.checkpoint()?;
        let row = &plan.items[i];
        let src = row.left.as_ref().ok_or_else(invalid)?;
        current(&plan.source, row, src)?;
        let to = target(destination, &row.relative, true)?;
        if src.dir {
            fs::create_dir(&to)?;
        } else {
            let previous = row.right.as_ref().map(|item| &item.stamp);
            run.file(&src.path, &to, &src.stamp, previous)?;
        }
        if row.right.is_some() {
            replaced += 1
        } else {
            created += 1
        }
    }
    Ok(format!("{created} added · {replaced} replaced"))
}

pub(super) fn duplicates(
    plan: &Plan,
    selected: &[usize],
    job: &mut Job,
    mut trash: impl FnMut(&Path) -> ResultOf<()>,
) -> ResultOf<String> {
    plan.validate(selected, true, true)?;
    // Two windows can choose opposite keepers. Serialize the final checks
    // and moves so both jobs cannot verify, then remove each other's keeper.
    static CLEANUP: Mutex<()> = Mutex::new(());
    let _cleanup = loop {
        job.checkpoint()?;
        if let Some(lock) = CLEANUP.try_lock_for(std::time::Duration::from_millis(100)) {
            break lock;
        }
    };
    plan.source.current()?;
    let ids: HashSet<_> = selected.iter().copied().collect();
    let mut kept = HashMap::new();
    for (i, row) in plan.items.iter().enumerate() {
        if !ids.contains(&i) {
            kept.entry(row.group.ok_or_else(invalid)?).or_insert(i);
        }
    }
    let mut checks = ids.clone();
    let mut size = 0u64;
    for &index in selected {
        let row = &plan.items[index];
        let keep_index = *kept
            .get(&row.group.ok_or_else(invalid)?)
            .ok_or_else(invalid)?;
        checks.insert(keep_index);
        let keeper = plan.items[keep_index].left.as_ref().ok_or_else(invalid)?;
        let item = row.left.as_ref().ok_or_else(invalid)?;
        if item.dir
            || item.digest.is_none()
            || item.digest != keeper.digest
            || same_file::is_same_file(&keeper.path, &item.path)?
        {
            return Err(changed());
        }
        size = size.saturating_add(item.size);
    }
    let total = checks
        .iter()
        .map(|&i| plan.items[i].left.as_ref().map_or(0, |item| item.size))
        .fold(0u64, u64::saturating_add);
    let mut bytes = 0u64;
    for id in checks {
        job.checkpoint()?;
        let row = &plan.items[id];
        let item = row.left.as_ref().ok_or_else(invalid)?;
        current(&plan.source, row, item)?;
        let actual = ops::checksum(&item.path, |done| {
            job.checkpoint()?;
            job.report(bytes.saturating_add(done), Some(total));
            Ok(())
        })?;
        if item.digest.as_ref() != Some(&actual) {
            return Err(changed());
        }
        bytes = bytes.saturating_add(item.size);
    }
    for &index in selected {
        job.checkpoint()?;
        let row = &plan.items[index];
        let keep = &plan.items[kept[&row.group.ok_or_else(invalid)?]];
        current(&plan.source, keep, keep.left.as_ref().ok_or_else(invalid)?)?;
        let item = row.left.as_ref().ok_or_else(invalid)?;
        current(&plan.source, row, item)?;
        trash(&item.path)?;
    }
    Ok(format!(
        "{} copies moved to Trash · {} bytes",
        selected.len(),
        size
    ))
}
