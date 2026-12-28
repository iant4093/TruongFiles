use super::*;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Seek, SeekFrom},
    time::{Duration, Instant, UNIX_EPOCH},
};

#[derive(Serialize, Clone, Default)]
pub struct Progress {
    entries: u64,
    hashed: u64,
    bytes: u64,
    skipped: u64,
}
struct Worker<'a> {
    cancel: &'a CancellationToken,
    channel: Option<&'a Channel<Progress>>,
    last: Instant,
    stats: Progress,
    hidden: bool,
}
type Tree = BTreeMap<String, Entry>;
impl Worker<'_> {
    fn tick(&mut self) -> ResultOf<()> {
        if self.cancel.is_cancelled() {
            return Err(cancelled());
        }
        if self.last.elapsed() >= Duration::from_millis(120) {
            self.last = Instant::now();
            if let Some(channel) = self.channel {
                channel.send(self.stats.clone()).map_err(|_| cancelled())?;
            }
        }
        Ok(())
    }
    fn tree(&mut self, root: &Path, duplicates: bool) -> ResultOf<Tree> {
        let mut stack = vec![root.to_owned()];
        let mut tree = Tree::new();
        while let Some(folder) = stack.pop() {
            self.tick()?;
            if folder != root && !ops::regular(&folder).is_ok_and(|m| m.is_dir()) {
                self.stats.skipped += 1;
                continue;
            }
            let entries = match fs::read_dir(&folder) {
                Ok(dir) => dir,
                Err(e) if folder == root => return Err(e.into()),
                Err(_) => {
                    self.stats.skipped += 1;
                    continue;
                }
            };
            for entry in entries {
                self.tick()?;
                self.stats.entries += 1;
                if self.stats.entries > MAX_ENTRIES as u64 {
                    return Err(too_many());
                }
                let Ok(entry) = entry else {
                    self.stats.skipped += 1;
                    continue;
                };
                let path = entry.path();
                let Ok(name) = ops::leaf(&path) else {
                    self.stats.skipped += 1;
                    continue;
                };
                let Ok(meta) = ops::regular(&path) else {
                    self.stats.skipped += 1;
                    continue;
                };
                if name.starts_with(".truongfiles-")
                    || (!self.hidden && (name.starts_with('.') || local::hidden(&meta)))
                {
                    self.stats.skipped += 1;
                    continue;
                }
                if meta.is_dir() {
                    stack.push(path.clone());
                }
                if duplicates && (meta.is_dir() || meta.len() == 0) {
                    continue;
                }
                let key = relative(&path, root)?;
                let record = Entry {
                    path,
                    dir: meta.is_dir(),
                    size: if meta.is_dir() { 0 } else { meta.len() },
                    modified: meta
                        .modified()
                        .ok()
                        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                        .map(|d| d.as_millis() as i64),
                    stamp: ops::Stamp::from(&meta),
                    digest: None,
                };
                let key = if duplicates { key } else { key.to_lowercase() };
                if tree.insert(key, record).is_some() {
                    return Err(AppError::Conflict("Multiple names differ only by letter case. Resolve them before syncing these folders.".into()));
                }
            }
        }
        Ok(tree)
    }

    fn hash(&mut self, item: &mut Entry) -> ResultOf<String> {
        self.tick()?;
        let prior = self.stats.bytes;
        let digest = ops::checksum(&item.path, |read| {
            self.stats.bytes = prior.saturating_add(read);
            self.tick()
        })?;
        if ops::stamp(&item.path)? != item.stamp {
            return Err(changed());
        }
        self.stats.hashed += 1;
        self.stats.bytes = prior.saturating_add(item.size);
        item.digest = Some(digest.clone());
        Ok(digest)
    }

    fn compare(
        &mut self,
        source: &Path,
        destination: &Path,
        verify: bool,
    ) -> ResultOf<(Vec<Item>, u64)> {
        let mut left = self.tree(source, false)?;
        let mut right = self.tree(destination, false)?;
        let mut keys = left.keys().chain(right.keys()).cloned().collect::<Vec<_>>();
        keys.sort_unstable();
        keys.dedup();
        let mut blocked = HashSet::<String>::new();
        let mut identical = 0;
        let mut rows = Vec::new();
        for key in keys {
            self.tick()?;
            let mut a = left.remove(&key);
            let mut b = right.remove(&key);
            let rel = if let Some(item) = &a {
                relative(&item.path, source)?
            } else {
                relative(&b.as_ref().ok_or_else(invalid)?.path, destination)?
            };
            if key
                .rsplit_once('/')
                .is_some_and(|(parent, _)| blocked.contains(parent))
            {
                blocked.insert(key);
                self.stats.skipped += 1;
                continue;
            }
            let status = match (&mut a, &mut b) {
                (Some(one), Some(two)) => {
                    if one.dir != two.dir || relative(&two.path, destination)? != rel {
                        blocked.insert(key);
                        Status::Blocked
                    } else if one.dir {
                        continue;
                    } else if one.size != two.size {
                        Status::Different
                    } else {
                        let equal = if verify {
                            match self.hash(one).and_then(|x| self.hash(two).map(|y| x == y)) {
                                Ok(value) => value,
                                Err(AppError::Cancelled(_)) => return Err(cancelled()),
                                Err(_) => {
                                    rows.push(Item {
                                        status: Status::Blocked,
                                        relative: rel,
                                        left: a,
                                        right: b,
                                        group: None,
                                    });
                                    if rows.len() > MAX_RESULTS {
                                        return Err(too_many());
                                    }
                                    continue;
                                }
                            }
                        } else {
                            one.modified.is_some() && one.modified == two.modified
                        };
                        if equal {
                            identical += 1;
                            continue;
                        }
                        Status::Different
                    }
                }
                (Some(_), None) => Status::Missing,
                (None, Some(_)) => Status::Extra,
                _ => return Err(invalid()),
            };
            rows.push(Item {
                status,
                relative: rel,
                left: a,
                right: b,
                group: None,
            });
            if rows.len() > MAX_RESULTS {
                return Err(too_many());
            }
        }
        Ok((rows, identical))
    }
    // Cheaply reject large, same-length files that differ at either end.
    // Only a full SHA-256 match places two items in the same review group.
    fn sample(&mut self, item: &Entry) -> ResultOf<[u8; 32]> {
        self.tick()?;
        if item.size <= 128 * 1024 {
            return Ok([0; 32]);
        }
        let mut file = fs::File::open(&item.path)?;
        let mut buf = vec![0; 32768];
        let mut hash = Sha256::new();
        file.read_exact(&mut buf)?;
        hash.update(&buf);
        file.seek(SeekFrom::End(-(buf.len() as i64)))?;
        file.read_exact(&mut buf)?;
        hash.update(&buf);
        self.stats.bytes += 65536;
        Ok(hash.finalize().into())
    }
    fn duplicates(&mut self, source: &Path) -> Result<Vec<Item>, AppError> {
        let all = self.tree(source, true)?;
        let mut sizes = BTreeMap::<u64, Vec<_>>::new();
        for item in all.into_values() {
            sizes.entry(item.size).or_default().push(item);
        }
        let mut groups = Vec::new();
        for (size, candidates) in sizes.into_iter().rev() {
            self.tick()?;
            if candidates.len() < 2 {
                continue;
            }
            let mut samples = BTreeMap::<[u8; 32], Vec<Entry>>::new();
            for item in candidates {
                match self.sample(&item) {
                    Ok(key) => samples.entry(key).or_default().push(item),
                    Err(AppError::Cancelled(_)) => return Err(cancelled()),
                    Err(_) => self.stats.skipped += 1,
                }
            }
            for matches in samples.into_values().filter(|v| v.len() >= 2) {
                let mut hashes = BTreeMap::<String, Vec<Entry>>::new();
                for mut item in matches {
                    match self.hash(&mut item) {
                        Ok(key) => hashes.entry(key).or_default().push(item),
                        Err(AppError::Cancelled(_)) => return Err(cancelled()),
                        Err(_) => self.stats.skipped += 1,
                    }
                }
                for matches in hashes.into_values().filter(|items| items.len() > 1) {
                    let mut ids = HashSet::new();
                    let mut unique = Vec::new();
                    for item in matches {
                        self.tick()?;
                        match same_file::Handle::from_path(&item.path) {
                            Ok(id) if !ids.contains(&id) => {
                                if ids.len() >= 4096 {
                                    return Err(too_many());
                                }
                                ids.insert(id);
                                unique.push(item);
                            }
                            _ => self.stats.skipped += 1,
                        }
                    }
                    if unique.len() >= 2 {
                        groups.push((size.saturating_mul((unique.len() - 1) as u64), unique));
                    }
                }
            }
        }
        groups.sort_by_key(|(saved, _)| std::cmp::Reverse(*saved));
        let mut rows = Vec::new();
        for (group, (_, entries)) in groups.into_iter().enumerate() {
            for entry in entries {
                if rows.len() >= MAX_RESULTS {
                    return Err(too_many());
                }
                rows.push(Item {
                    status: Status::Duplicate,
                    relative: relative(&entry.path, source)?,
                    left: Some(entry),
                    right: None,
                    group: Some(group as u32 + 1),
                });
            }
        }
        Ok(rows)
    }
}
fn relative(path: &Path, base: &Path) -> ResultOf<String> {
    let rel = path
        .strip_prefix(base)
        .map_err(|_| invalid())?
        .to_str()
        .ok_or_else(invalid)?;
    Ok(rel.replace(std::path::MAIN_SEPARATOR, "/"))
}
pub(super) fn roots(left: &Path, right: Option<&Path>) -> ResultOf<()> {
    if !ops::regular(left)?.is_dir() {
        return Err(invalid());
    }
    if let Some(right) = right {
        if !ops::regular(right)?.is_dir() {
            return Err(invalid());
        }
        let a = left.canonicalize()?;
        let b = right.canonicalize()?;
        if a.starts_with(&b) || b.starts_with(&a) || same_file::is_same_file(left, right)? {
            return Err(AppError::Conflict(
                "Choose two different folders that do not contain each other.".into(),
            ));
        }
    }
    Ok(())
}
pub(super) fn review(
    options: Options,
    cancel: &CancellationToken,
    channel: Option<&Channel<Progress>>,
) -> ResultOf<Plan> {
    let mut work = Worker {
        cancel,
        channel,
        last: Instant::now(),
        stats: Progress::default(),
        hidden: options.include_hidden,
    };
    work.tick()?;
    let source = local::native(&options.source)?;
    let destination = options
        .destination
        .as_ref()
        .map(local::native)
        .transpose()?;
    roots(&source, destination.as_deref())?;
    let source = Root::open(source)?;
    let destination = destination.map(Root::open).transpose()?;
    let (items, same) = match &destination {
        Some(dest) => work.compare(source.current()?, dest.current()?, options.verify)?,
        None => (work.duplicates(source.current()?)?, 0),
    };
    work.tick()?;
    source.current()?;
    if let Some(dest) = &destination {
        dest.current()?;
    }
    Ok(Plan {
        source,
        destination,
        items,
        skipped: work.stats.skipped,
        same,
    })
}
