//! Archive extraction is staged under the chosen destination and publishes
//! complete top-level items. Even the external decoder only writes to stdout.
use super::{Job, Progress};
use crate::{
    commands::AppState,
    error::{blocking, AppError, ResultOf},
    platform::rename_new,
    tools::{stream, Tools},
    vfs::{
        archive::{self, Format, Member},
        local, ops,
        review::{output_review, Conflicts},
        ConflictPolicy, VfsUri,
    },
};
use serde::Deserialize;
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
};
use tauri::{ipc::Channel, AppHandle, Manager, State};
use walkdir::WalkDir;
use zip::{write::SimpleFileOptions, ZipArchive, ZipWriter};

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Extract {
        source: VfsUri,
        dest: VfsUri,
        folder: Option<String>,
        password: Option<String>,
        conflict: ConflictPolicy,
    },
    Compress {
        sources: Vec<VfsUri>,
        dest: VfsUri,
        name: String,
        level: u8,
        password: Option<String>,
        conflict: ConflictPolicy,
        #[serde(default)]
        reviewed: Vec<String>,
    },
}

pub struct Unpack<'a> {
    pub tools: &'a Tools,
    pub archive: &'a Path,
    pub password: Option<&'a str>,
    pub selected: &'a [String],
    pub dest: &'a Path,
    pub folder: Option<&'a str>,
    pub conflict: ConflictPolicy,
}

// A selection can contain most of a large archive. Index the selected paths
// once, then probe only actual component boundaries for each catalog entry.
// A selected ancestor takes precedence even when its children were chosen first.
struct Selection<'a> {
    paths: HashMap<&'a str, bool>,
}

impl<'a> Selection<'a> {
    fn new(selected: &'a [String]) -> Self {
        Self {
            paths: selected.iter().map(|s| (s.as_str(), false)).collect(),
        }
    }

    fn relative<'b>(&mut self, path: &'b str) -> Option<&'b str> {
        if self.paths.is_empty() {
            return Some(path);
        }
        let mut base = 0;
        let mut start = None;
        for end in path.match_indices('/').map(|(i, _)| i).chain([path.len()]) {
            if let Some(found) = self.paths.get_mut(&path[..end]) {
                *found = true;
                start.get_or_insert(base);
            }
            base = end + 1;
        }
        start.map(|i| &path[i..])
    }

    fn complete(&self) -> ResultOf<()> {
        if self.paths.values().all(|&found| found) {
            Ok(())
        } else {
            Err(AppError::NotFound(
                "A selected item is missing from the archive. Refresh and try again.".into(),
            ))
        }
    }
}

const MAX_OUTPUT: u64 = 64 * 1024 * 1024 * 1024;

struct Output<'a> {
    job: &'a mut Job,
    done: u64,
    total: u64,
    buffer: Vec<u8>,
}
impl Output<'_> {
    fn block(&mut self, target: &mut dyn Write, remaining: &mut u64, bytes: &[u8]) -> ResultOf<()> {
        self.job.checkpoint()?;
        *remaining = remaining
            .checked_sub(bytes.len() as u64)
            .ok_or_else(archive::bad_entry)?;
        target.write_all(bytes)?;
        self.done += bytes.len() as u64;
        self.job.report(self.done, Some(self.total));
        Ok(())
    }
    fn file(
        &mut self,
        target: &mut dyn Write,
        source: &mut dyn Read,
        entry: &Member,
    ) -> ResultOf<()> {
        let mut left = entry.size;
        loop {
            self.job.checkpoint()?;
            let n = source.read(&mut self.buffer)?;
            if n == 0 {
                break;
            }
            left = left.checked_sub(n as u64).ok_or_else(archive::bad_entry)?;
            target.write_all(&self.buffer[..n])?;
            self.done += n as u64;
            self.job.report(self.done, Some(self.total));
        }
        if left != 0 {
            return Err(archive::bad_entry());
        }
        Ok(())
    }
    fn zip(
        &mut self,
        zip: &mut ZipArchive<File>,
        entry: &Member,
        password: Option<&str>,
        target: &mut dyn Write,
    ) -> ResultOf<()> {
        let mut reader = if entry.encrypted {
            zip.by_index_decrypt(entry.index, password.unwrap_or_default().as_bytes())
        } else {
            zip.by_index(entry.index)
        }
        .map_err(archive::bad_zip)?;
        if archive::safe(reader.name())? != entry.key
            || reader.is_symlink()
            || reader.size() != entry.size
        {
            return Err(archive::bad_entry());
        }
        self.file(target, &mut reader, entry)
    }

    fn tar<R: Read>(
        &mut self,
        mut reader: tar::Entry<'_, R>,
        entry: &Member,
        target: &mut dyn Write,
    ) -> ResultOf<()> {
        if !reader.header().entry_type().is_file()
            || reader.size() != entry.size
            || archive::safe(
                std::str::from_utf8(&reader.path_bytes()).map_err(|_| archive::bad_entry())?,
            )? != entry.key
        {
            return Err(archive::bad_entry());
        }
        self.file(target, &mut reader, entry)
    }

    fn seven(
        &mut self,
        tools: &Tools,
        path: &Path,
        entry: &Member,
        password: Option<&str>,
        target: &mut dyn Write,
    ) -> ResultOf<()> {
        self.job.checkpoint()?;
        let mut cmd = tools.command("7zz")?;
        cmd.args([
            "x",
            "-so",
            "-spd",
            "-bd",
            "-bb0",
            "-bso0",
            "-bse2",
            "-sccUTF-8",
            "--",
        ])
        .arg(path)
        .arg(&entry.key);
        let mut left = entry.size;
        let cancel = self.job.cancel.clone();
        let mut hash = crc32fast::Hasher::new();
        stream(cmd, password, &cancel, |bytes| {
            hash.update(bytes);
            self.block(target, &mut left, bytes)
        })?;
        if left != 0 || entry.crc.is_some_and(|crc| crc != hash.finalize()) {
            return Err(archive::bad_entry());
        }
        Ok(())
    }
}

/// Decode one member into the digest, using the same size and entry checks
/// as extraction. No decrypted file or temporary extraction tree is created.
pub(crate) fn checksum(
    tools: &Tools,
    uri: &VfsUri,
    password: Option<&str>,
    job: &mut Job,
) -> ResultOf<String> {
    use sha2::{Digest, Sha256};
    let VfsUri::Archive { inner_path, .. } = uri else {
        return Err(archive::bad_entry());
    };
    let path = archive::outer_path(uri)?;
    job.checkpoint()?;
    let before = ops::stamp(&path)?;
    let entries = archive::members(tools, &path, password, &job.cancel)?;
    let entry = entries
        .iter()
        .find(|e| !e.dir && e.key == *inner_path)
        .ok_or_else(|| AppError::NotFound("The file is no longer in the archive.".into()))?;
    if entry.size > MAX_OUTPUT {
        return Err(AppError::Unsupported(
            "Choose an entry up to 64 GiB.".into(),
        ));
    }
    if entry.encrypted && password.is_none() {
        return Err(AppError::PasswordRequired(
            "Unlock the archive to calculate a checksum.".into(),
        ));
    }
    job.report(0, Some(entry.size));
    let mut out = Output {
        job,
        done: 0,
        total: entry.size,
        buffer: vec![0; 256 * 1024],
    };
    let mut hash = Sha256::new();
    match archive::format(&path) {
        Format::Zip => {
            let mut zip = ZipArchive::new(File::open(&path)?).map_err(archive::bad_zip)?;
            out.zip(&mut zip, entry, password, &mut hash)?;
        }
        Format::Seven => out.seven(tools, &path, entry, password, &mut hash)?,
        _ => {
            let mut tar = archive::tar_reader(&path)?;
            let mut found = false;
            for (index, reader) in tar.entries()?.enumerate() {
                out.job.checkpoint()?;
                let reader = reader?;
                if entry.index == index {
                    out.tar(reader, entry, &mut hash)?;
                    found = true;
                    break;
                }
            }
            if !found {
                return Err(archive::bad_entry());
            }
        }
    }
    out.job.checkpoint()?;
    if out.done != entry.size || ops::stamp(&path)? != before {
        return Err(AppError::Conflict(
            "Archive changed while calculating the checksum.".into(),
        ));
    }
    Ok(format!("{:x}", hash.finalize()))
}

type Planned<'a> = (&'a Member, PathBuf);

fn seven_extract(
    tools: &Tools,
    path: &Path,
    password: Option<&str>,
    plan: &HashMap<usize, Planned<'_>>,
    complete: bool,
    out: &mut Output<'_>,
) -> ResultOf<()> {
    let mut list = plan.values().collect::<Vec<_>>();
    list.sort_unstable_by_key(|(item, _)| item.index);
    let mut rest = list.as_slice();
    while !rest.is_empty() {
        out.job.checkpoint()?;
        // Keep a partial selection within native command-line limits. All
        // names are separate literal arguments, including spaces and Unicode.
        let count = if complete {
            rest.len()
        } else {
            let mut budget = 16 * 1024;
            rest.iter()
                .take_while(|(entry, _)| {
                    let cost = entry.key.len() + 4;
                    if cost > budget {
                        return false;
                    }
                    budget -= cost;
                    true
                })
                .count()
                .max(1)
        };
        let (batch, next) = rest.split_at(count);
        if !seven_batch(tools, path, password, batch, complete, out)? {
            for (entry, target) in batch {
                out.seven(tools, path, entry, password, &mut File::create_new(target)?)?;
            }
        }
        rest = next;
    }
    Ok(())
}

/// A single 7z process is much faster for solid archives. Only attempt the
/// combined stream when each boundary can be verified independently. If the
/// helper reports files in a different order, retry using explicit names.
fn seven_batch(
    tools: &Tools,
    archive: &Path,
    password: Option<&str>,
    list: &[&Planned<'_>],
    complete: bool,
    out: &mut Output<'_>,
) -> ResultOf<bool> {
    if list.len() < 2
        || list
            .iter()
            .any(|(item, _)| item.size > 0 && item.crc.is_none())
    {
        return Ok(false);
    }
    let start = out.done;
    let mut cmd = tools.command("7zz")?;
    cmd.args([
        "x",
        "-so",
        "-spd",
        "-bd",
        "-bb0",
        "-bso0",
        "-bse2",
        "-sccUTF-8",
        "--",
    ])
    .arg(archive);
    if !complete {
        cmd.args(list.iter().map(|(entry, _)| entry.key.as_str()));
    }
    let mut index = 0;
    let mut current: Option<File> = None;
    let mut left = 0;
    let mut checksum = crc32fast::Hasher::new();
    let mut matched = true;
    let cancel = out.job.cancel.clone();
    let mut accept = |mut bytes: &[u8]| -> ResultOf<()> {
        while let Some((member, path)) = list.get(index) {
            if current.is_none() {
                out.job.checkpoint()?;
                current = Some(File::create_new(path)?);
                left = member.size;
                checksum.reset();
            }
            if left > 0 {
                if bytes.is_empty() {
                    return Ok(());
                }
                let n = left.min(bytes.len() as u64) as usize;
                let (part, remaining) = bytes.split_at(n);
                out.block(current.as_mut().expect("current file"), &mut left, part)?;
                checksum.update(part);
                bytes = remaining;
            }
            if left == 0 {
                if checksum.clone().finalize() != member.crc.unwrap_or(0) {
                    matched = false;
                }
                current.take();
                index += 1;
            }
        }
        if !bytes.is_empty() {
            return Err(archive::bad_entry());
        }
        Ok(())
    };
    stream(cmd, password, &cancel, &mut accept)?;
    accept(&[])?;
    if index != list.len() {
        return Err(archive::bad_entry());
    }
    if !matched {
        for (_, path) in list {
            fs::remove_file(path)?;
        }
        out.done = start;
    }
    Ok(matched)
}

pub fn unpack(request: Unpack<'_>, job: &mut Job) -> ResultOf<Vec<PathBuf>> {
    unpack_inner(request, job, None)
}
pub(crate) fn unpack_inner(
    request: Unpack<'_>,
    job: &mut Job,
    single_limit: Option<u64>,
) -> ResultOf<Vec<PathBuf>> {
    let Unpack {
        tools,
        archive: path,
        password,
        selected,
        dest,
        folder,
        conflict,
    } = request;
    job.checkpoint()?;
    if matches!(conflict, ConflictPolicy::Overwrite) {
        return Err(AppError::Conflict(
            "Extracted items cannot replace existing files. Choose Keep both or Skip.".into(),
        ));
    }
    if let Some(name) = folder {
        local::safe_name(name)?;
        if matches!(conflict, ConflictPolicy::Skip) && ops::existing(&dest.join(name))?.is_some() {
            return Ok(Vec::new());
        }
    }
    let before = ops::stamp(path)?;
    let entries = archive::members(tools, path, password, &job.cancel)?;
    let stage = tempfile::Builder::new()
        .prefix(".truongfiles-")
        .tempdir_in(dest)?;
    let mut paths = HashSet::new();
    let mut plan = HashMap::new();
    let mut total = 0_u64;
    let mut selection = Selection::new(selected);
    for entry in &entries {
        job.checkpoint()?;
        let Some(rel) = selection.relative(&entry.key) else {
            continue;
        };
        if let Some(limit) = single_limit {
            if entry.dir || selected.len() != 1 || entry.key != selected[0] {
                return Err(archive::bad_entry());
            }
            if entry.size > limit {
                return Err(AppError::Unsupported(
                    "This entry exceeds the size limit for this operation.".into(),
                ));
            }
        }
        if entry.encrypted && password.is_none() {
            return Err(AppError::PasswordRequired(
                "This archive requires a password.".into(),
            ));
        }
        let key = if cfg!(target_os = "windows") || cfg!(target_os = "macos") {
            rel.to_lowercase()
        } else {
            rel.to_owned()
        };
        if !paths.insert(key) {
            return Err(AppError::Conflict(
                "Two entries use the same destination name.".into(),
            ));
        }
        let target = stage.path().join(rel);
        if !target.starts_with(stage.path()) {
            return Err(archive::bad_entry());
        }
        if entry.dir {
            fs::create_dir_all(&target)?;
        } else {
            total = total
                .checked_add(entry.size)
                .ok_or_else(archive::bad_entry)?;
            if total > MAX_OUTPUT {
                return Err(AppError::Unsupported(
                    "Extract smaller groups of files, up to 64 GiB per operation.".into(),
                ));
            }
            fs::create_dir_all(ops::parent(&target)?)?;
            plan.insert(entry.index, (entry, target));
        }
    }
    selection.complete()?;
    drop(selection);
    drop(paths);
    job.report(0, Some(total));
    let mut out = Output {
        job,
        done: 0,
        total,
        buffer: vec![0; 256 * 1024],
    };
    match archive::format(path) {
        Format::Zip => {
            let mut zip = ZipArchive::new(File::open(path)?).map_err(archive::bad_zip)?;
            for (entry, target) in plan.values() {
                out.zip(&mut zip, entry, password, &mut File::create_new(target)?)?;
            }
        }
        Format::Seven => {
            let complete = plan.len() == entries.iter().filter(|item| !item.dir).count();
            seven_extract(tools, path, password, &plan, complete, &mut out)?;
        }
        _ => {
            let mut tar = archive::tar_reader(path)?;
            let mut remaining = plan.len();
            for (index, reader) in tar.entries()?.enumerate() {
                out.job.checkpoint()?;
                let reader = reader?;
                let Some((entry, target)) = plan.get(&index) else {
                    continue;
                };
                out.tar(reader, entry, &mut File::create_new(target)?)?;
                remaining -= 1;
                if remaining == 0 {
                    break;
                }
            }
            if remaining != 0 {
                return Err(archive::bad_entry());
            }
        }
    }
    for (entry, target) in plan.values() {
        out.job.checkpoint()?;
        if let Some(ms) = entry.modified_ms {
            let stamp = filetime::FileTime::from_unix_time(
                ms.div_euclid(1000),
                ms.rem_euclid(1000) as u32 * 1_000_000,
            );
            let _ = filetime::set_file_mtime(target, stamp);
        }
    }
    if out.done != total || ops::stamp(path)? != before {
        return Err(AppError::Conflict(
            "Archive changed during extraction.".into(),
        ));
    }
    job.checkpoint()?;
    let mut published = vec![];
    if let Some(name) = folder {
        if let Some(target) = ops::destination(&dest.join(name), conflict, true)? {
            rename_new(stage.path(), &target)?;
            let _ = stage.keep();
            published.push(target);
        }
    } else {
        for result in fs::read_dir(stage.path())? {
            let child = result?;
            job.checkpoint()?;
            let target = dest.join(child.file_name());
            if let Some(committed) = ops::rename(&child.path(), &target, conflict)? {
                published.push(committed);
            }
        }
    }
    Ok(published)
}

pub fn from_virtual(
    tools: &Tools,
    sources: &[VfsUri],
    dest: &Path,
    password: Option<&str>,
    conflict: ConflictPolicy,
    job: &mut Job,
) -> ResultOf<Vec<PathBuf>> {
    let mut keys = vec![];
    let Some(VfsUri::Archive { outer, .. }) = sources.first() else {
        return Err(archive::bad_entry());
    };
    for source in sources {
        source.validate()?;
        if let VfsUri::Archive {
            outer: same,
            inner_path,
        } = source
        {
            if same == outer && !inner_path.is_empty() {
                keys.push(inner_path.clone());
                continue;
            }
        }
        return Err(AppError::Unsupported(
            "Choose items from one archive.".into(),
        ));
    }
    unpack(
        Unpack {
            tools,
            archive: &local::native(outer)?,
            password,
            selected: &keys,
            dest,
            folder: None,
            conflict,
        },
        job,
    )
}

struct Part {
    path: PathBuf,
    key: String,
    dir: bool,
    size: u64,
    stamp: ops::Stamp,
    modified: Option<std::time::SystemTime>,
}
fn parts(sources: &[PathBuf], dest: &Path, job: &Job) -> ResultOf<Vec<Part>> {
    let folder = fs::canonicalize(ops::parent(dest)?)?;
    let mut entries = vec![];
    let mut seen = HashSet::new();
    for source in sources {
        let top = ops::parent(source)?;
        if folder.starts_with(fs::canonicalize(source)?) {
            return Err(AppError::Conflict(
                "Save the archive outside the folders being compressed.".into(),
            ));
        }
        for item in WalkDir::new(source)
            .follow_links(false)
            .follow_root_links(false)
        {
            job.checkpoint()?;
            let path = item.map_err(|e| AppError::Io(e.to_string()))?.into_path();
            let meta = ops::regular(&path)?;
            let name = path
                .strip_prefix(top)
                .map_err(|_| archive::bad_entry())?
                .to_str()
                .ok_or_else(archive::bad_entry)?;
            let key = archive::safe(name)?;
            if key.is_empty() || !seen.insert(key.clone()) {
                return Err(AppError::Conflict(
                    "Select distinct file or folder names.".into(),
                ));
            }
            entries.push(Part {
                path,
                key,
                dir: meta.is_dir(),
                stamp: ops::Stamp::from(&meta),
                modified: meta.modified().ok(),
                size: if meta.is_file() { meta.len() } else { 0 },
            });
        }
    }
    if entries.is_empty() {
        return Err(AppError::InvalidLocation(
            "Select at least one item.".into(),
        ));
    }
    Ok(entries)
}

struct Tracked<'a> {
    input: File,
    job: &'a mut Job,
    done: &'a mut u64,
    total: u64,
}
impl Read for Tracked<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.job.checkpoint().map_err(std::io::Error::other)?;
        let n = self.input.read(buf)?;
        *self.done += n as u64;
        self.job.report(*self.done, Some(self.total));
        Ok(n)
    }
}

fn tar_pack<W: Write>(writer: W, entries: &[Part], job: &mut Job, total: u64) -> ResultOf<W> {
    let mut tar = tar::Builder::new(writer);
    let mut done = 0;
    for item in entries {
        job.checkpoint()?;
        let mut head = tar::Header::new_gnu();
        head.set_size(item.size);
        head.set_mode(if item.dir { 0o755 } else { 0o644 });
        head.set_entry_type(if item.dir {
            tar::EntryType::Directory
        } else {
            tar::EntryType::Regular
        });
        if let Some(modified) = item.modified {
            if let Ok(since) = modified.duration_since(std::time::UNIX_EPOCH) {
                head.set_mtime(since.as_secs());
            }
        }
        head.set_cksum();
        if item.dir {
            tar.append_data(&mut head, &item.key, std::io::empty())?;
        } else {
            let before = done;
            let reader = Tracked {
                input: File::open(&item.path)?,
                job,
                done: &mut done,
                total,
            };
            tar.append_data(&mut head, &item.key, reader)?;
            if done - before != item.size {
                return Err(AppError::Conflict(
                    "Input changed during compression.".into(),
                ));
            }
        }
    }
    Ok(tar.into_inner()?)
}

pub struct Pack<'a> {
    pub tools: &'a Tools,
    pub sources: &'a [PathBuf],
    pub dest: &'a Path,
    pub password: Option<&'a str>,
    pub level: u8,
    pub conflict: ConflictPolicy,
    pub reviewed: &'a [String],
}
pub fn pack(req: Pack<'_>, job: &mut Job) -> ResultOf<Option<PathBuf>> {
    let Pack {
        tools,
        sources,
        dest,
        password,
        level,
        conflict,
        reviewed,
    } = req;
    let fmt = archive::format(dest);
    let name = ops::leaf(dest)?.to_ascii_lowercase();
    if fmt == Format::Seven && !name.ends_with(".7z") {
        return Err(AppError::Unsupported(
            "Use .zip, .7z or a TAR format.".into(),
        ));
    }
    if password.is_some() && !matches!(fmt, Format::Zip | Format::Seven) {
        return Err(AppError::Unsupported(
            "Only ZIP and 7z support passwords.".into(),
        ));
    }
    let Some(target) = ops::destination(dest, conflict, false)? else {
        return Ok(None);
    };
    let initial = if matches!(conflict, ConflictPolicy::Overwrite) {
        let (report, mut stamps) =
            output_review(sources, std::slice::from_ref(&target), || job.checkpoint())?;
        if report.reviewed != reviewed {
            return Err(AppError::Conflict(
                "The destination changed. Review the archive name again before compressing.".into(),
            ));
        }
        stamps.pop().flatten()
    } else {
        None
    };
    let entries = parts(sources, &target, job)?;
    if entries.iter().any(|part| part.path == target) {
        return Err(AppError::Conflict("Choose a different output name.".into()));
    }
    let total = entries.iter().fold(0u64, |n, f| n.saturating_add(f.size));
    job.report(0, Some(total));
    let level = level.min(9);
    let verify = || -> ResultOf<()> {
        for item in &entries {
            if ops::stamp(&item.path)? != item.stamp {
                return Err(AppError::Conflict(
                    "An input changed during compression.".into(),
                ));
            }
        }
        Ok(())
    };
    if fmt == Format::Seven {
        let stage = tempfile::Builder::new()
            .prefix(".truongfiles-")
            .tempdir_in(ops::parent(&target)?)?;
        let temp = stage.path().join("output.7z");
        let parent = ops::parent(&sources[0])?;
        let list = stage.path().join("files.txt");
        let mut names = String::new();
        for src in sources {
            if src.parent() != Some(parent) {
                return Err(AppError::InvalidLocation(
                    "Select files inside one folder for 7z.".into(),
                ));
            }
            names.push_str(ops::leaf(src)?);
            names.push('\n');
        }
        fs::write(&list, names)?;
        let mut cmd = tools.command("7zz")?;
        cmd.current_dir(parent)
            .args([
                "a",
                "-t7z",
                "-bsp0",
                "-bb0",
                "-spd",
                "-scsUTF-8",
                "-sccUTF-8",
                "-mmt=2",
            ])
            .arg(format!("-mx={level}"));
        if password.is_some() {
            cmd.args(["-mhe=on", "-p"]);
        }
        cmd.arg(&temp).arg(format!("@{}", list.display()));
        stream(cmd, password, &job.cancel, |_| Ok(()))?;
        fs::OpenOptions::new().write(true).open(&temp)?.sync_all()?;
        verify()?;
        job.checkpoint()?;
        ops::publish_path(&temp, &target, initial.as_ref())?;
        return Ok(Some(target));
    }
    let mut staged = ops::staging(&target)?;
    let file = staged.as_file_mut();
    match fmt {
        Format::Zip => {
            let mut zip = ZipWriter::new(file);
            let mut done = 0;
            for item in &entries {
                job.checkpoint()?;
                let mut options =
                    SimpleFileOptions::default().large_file(item.size >= u32::MAX as u64);
                if let Some(modified) = item.modified.and_then(crate::vfs::archive_clock::to_zip) {
                    options = options.last_modified_time(modified);
                }
                if item.dir {
                    zip.add_directory(format!("{}/", item.key), options)
                        .map_err(archive::bad_zip)?;
                    continue;
                }
                if level == 0 {
                    options = options.compression_method(zip::CompressionMethod::Stored);
                } else {
                    options = options
                        .compression_method(zip::CompressionMethod::Deflated)
                        .compression_level(Some(level as i64));
                }
                let settings = if let Some(password) = password {
                    options.with_aes_encryption(zip::AesMode::Aes256, password)
                } else {
                    options
                };
                zip.start_file(&item.key, settings)
                    .map_err(archive::bad_zip)?;
                let mut reader = Tracked {
                    input: File::open(&item.path)?,
                    job,
                    done: &mut done,
                    total,
                };
                if std::io::copy(&mut reader, &mut zip)? != item.size {
                    return Err(AppError::Conflict(
                        "Input changed during compression.".into(),
                    ));
                }
            }
            zip.finish().map_err(archive::bad_zip)?;
        }
        Format::Gzip => {
            let encoder =
                flate2::write::GzEncoder::new(file, flate2::Compression::new(level.into()));
            tar_pack(encoder, &entries, job, total)?.finish()?;
        }
        Format::Bzip => {
            let encoder =
                bzip2::write::BzEncoder::new(file, bzip2::Compression::new(level.max(1).into()));
            tar_pack(encoder, &entries, job, total)?.finish()?;
        }
        Format::Xz => {
            let encoder = xz2::write::XzEncoder::new(file, level.into());
            tar_pack(encoder, &entries, job, total)?.finish()?;
        }
        Format::Zstd => {
            let encoder = zstd::stream::write::Encoder::new(file, level.into())?;
            tar_pack(encoder, &entries, job, total)?.finish()?;
        }
        Format::Tar => {
            tar_pack(file, &entries, job, total)?;
        }
        Format::Seven => unreachable!(),
    }
    job.checkpoint()?;
    verify()?;
    ops::commit(staged, &target, initial.as_ref())?;
    Ok(Some(target))
}

// The review only needs names. Passwords stay out of the name check.
#[tauri::command]
pub async fn archive_conflicts(
    window: tauri::WebviewWindow,
    request: u64,
    sources: Vec<VfsUri>,
    dest: VfsUri,
    name: String,
) -> ResultOf<Conflicts> {
    let cancel = window
        .state::<crate::browser::Listings>()
        .begin_paste(window.label(), request)?;
    blocking(move || {
        let check = || {
            if cancel.is_cancelled() {
                return Err(AppError::Cancelled("Destination check cancelled.".into()));
            }
            Ok(())
        };
        local::safe_name(&name)?;
        let paths = sources
            .iter()
            .map(|uri| {
                check()?;
                local::native(uri)
            })
            .collect::<ResultOf<Vec<_>>>()?;
        let target = local::native(&dest)?.join(name);
        Ok(output_review(&paths, &[target], check)?.0)
    })
    .await
}

#[tauri::command]
pub async fn job_archive(
    app: AppHandle,
    state: State<'_, AppState>,
    request: Request,
    on_progress: Channel<Progress>,
) -> ResultOf<u64> {
    let tools = app.state::<Tools>().inner().clone();
    let label = match &request {
        Request::Extract { source, dest, .. } => {
            super::Description::files("Extract", std::slice::from_ref(source), Some(dest), false)
        }
        Request::Compress { name, dest, .. } => {
            super::Description::new(format!("Compress · {name}"), Some(dest.clone()))
        }
    };
    state
        .jobs
        .start(app, label, false, on_progress, move |mut job| {
            blocking(move || {
                let result = match request {
                    Request::Extract {
                        source,
                        dest,
                        folder,
                        password,
                        conflict,
                    } => {
                        let paths = unpack(
                            Unpack {
                                tools: &tools,
                                archive: &local::native(&source)?,
                                password: password.as_deref(),
                                selected: &[],
                                dest: &local::native(&dest)?,
                                folder: folder.as_deref(),
                                conflict,
                            },
                            &mut job,
                        )?;
                        Ok(
                            if paths.is_empty() && matches!(conflict, ConflictPolicy::Skip) {
                                "Skipped existing items".to_string()
                            } else if paths.len() == 1 {
                                format!("Extracted {}", ops::leaf(&paths[0])?)
                            } else {
                                format!("{} top-level items extracted", paths.len())
                            },
                        )
                    }
                    Request::Compress {
                        sources,
                        dest,
                        name,
                        level,
                        password,
                        conflict,
                        reviewed,
                    } => {
                        local::safe_name(&name)?;
                        let paths = sources
                            .iter()
                            .map(local::native)
                            .collect::<ResultOf<Vec<_>>>()?;
                        let target = local::native(&dest)?.join(name);
                        let output = pack(
                            Pack {
                                tools: &tools,
                                sources: &paths,
                                dest: &target,
                                password: password.as_deref(),
                                level,
                                conflict,
                                reviewed: &reviewed,
                            },
                            &mut job,
                        )?;
                        Ok(match output {
                            Some(path) => format!("Created {}", ops::leaf(&path)?),
                            None => "Skipped existing archive".to_string(),
                        })
                    }
                };
                job.checkpoint()?;
                result
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vfs::local::uri;

    #[test]
    fn compression_reviews_exact_archive_and_extraction_never_replaces() {
        let tmp = tempfile::tempdir().unwrap();
        let tools = Tools::fixtures();
        let file = tmp.path().join("notes.txt");
        let target = tmp.path().join("notes.tar.gz");
        fs::write(&file, b"notes").unwrap();
        fs::write(&target, b"previous").unwrap();
        let sources = [file.clone()];
        let create = |conflict, reviewed: &[String]| {
            pack(
                Pack {
                    tools: &tools,
                    sources: &sources,
                    dest: &target,
                    password: None,
                    level: 1,
                    conflict,
                    reviewed,
                },
                &mut Job::for_test(),
            )
        };
        let review = || {
            output_review(&sources, std::slice::from_ref(&target), || Ok(()))
                .unwrap()
                .0
                .reviewed
        };
        assert!(create(ConflictPolicy::Skip, &[]).unwrap().is_none());
        let extra = create(ConflictPolicy::AutoRename, &[]).unwrap().unwrap();
        assert_eq!(ops::leaf(&extra).unwrap(), "notes (2).tar.gz");
        assert!(matches!(archive::format(&extra), Format::Gzip));
        assert!(matches!(
            create(ConflictPolicy::Overwrite, &[]),
            Err(AppError::Conflict(_))
        ));
        let old = review();
        fs::write(&target, b"new version").unwrap();
        assert!(matches!(
            create(ConflictPolicy::Overwrite, &old),
            Err(AppError::Conflict(_))
        ));
        assert_eq!(fs::read(&target).unwrap(), b"new version");
        let done = create(ConflictPolicy::Overwrite, &review())
            .unwrap()
            .unwrap();
        assert_eq!(done, target);
        fs::write(&file, b"edited").unwrap();
        let extract = |conflict| {
            unpack(
                Unpack {
                    tools: &tools,
                    archive: &target,
                    password: None,
                    selected: &[],
                    dest: tmp.path(),
                    folder: None,
                    conflict,
                },
                &mut Job::for_test(),
            )
        };
        assert!(matches!(
            extract(ConflictPolicy::Overwrite),
            Err(AppError::Conflict(_))
        ));
        assert!(extract(ConflictPolicy::Skip).unwrap().is_empty());
        let other = extract(ConflictPolicy::AutoRename).unwrap();
        assert_eq!(fs::read(&other[0]).unwrap(), b"notes");
        assert_eq!(fs::read(&file).unwrap(), b"edited");
    }

    #[test]
    fn selections_check_full_components_missing_items_and_redundant_descendants() {
        let paths = ["a/目录/photos/a.jpg", "a/目录/photos", "b/empty"].map(String::from);
        let mut selection = Selection::new(&paths);
        assert_eq!(
            selection.relative("a/目录/photos/a.jpg"),
            Some("photos/a.jpg")
        );
        assert_eq!(selection.relative("a/目录/photos2/a.jpg"), None);
        assert_eq!(
            selection.relative("a/目录/photos/B/b.jpg"),
            Some("photos/B/b.jpg")
        );
        assert!(matches!(selection.complete(), Err(AppError::NotFound(_))));
        assert_eq!(selection.relative("b/empty"), Some("empty"));
        selection.complete().unwrap();
        assert_eq!(Selection::new(&[]).relative("a/file"), Some("a/file"));
    }

    #[test]
    fn many_selected_entries_resolve_in_one_catalog_pass() {
        let chosen: Vec<_> = (0..25_000).map(|i| format!("album/{i}.png")).collect();
        let mut selection = Selection::new(&chosen);
        let mut count = 0;
        for i in (0..50_000).rev() {
            if selection.relative(&format!("album/{i}.png")).is_some() {
                count += 1;
            }
        }
        assert_eq!(count, chosen.len());
        selection.complete().unwrap();
    }

    fn roundtrip(ext: &str, password: Option<&str>) {
        let root = tempfile::tempdir().unwrap();
        let tools = Tools::fixtures();
        let base = root.path();
        let folder = base.join("photos and clips");
        fs::create_dir_all(folder.join("empty")).unwrap();
        fs::write(folder.join("東京_01.txt"), b"hello!").unwrap();
        fs::write(folder.join("B.bin"), [7u8; 131087]).unwrap();
        fs::write(folder.join("zero.bin"), []).unwrap();
        let target = base.join(format!("pictures.{ext}"));
        let out = base.join("extracted");
        fs::create_dir(&out).unwrap();
        let mut job = Job::for_test();
        pack(
            Pack {
                tools: &tools,
                sources: &[folder],
                dest: &target,
                password,
                level: 1,
                conflict: ConflictPolicy::Skip,
                reviewed: &[],
            },
            &mut job,
        )
        .unwrap();
        let view = VfsUri::Archive {
            outer: Box::new(uri(&target).unwrap()),
            inner_path: "photos and clips".into(),
        };
        let mut files = Vec::new();
        archive::listing(&tools, &view, password, &job.cancel, |batch| {
            files.extend(batch);
            Ok(())
        })
        .unwrap();
        assert_eq!(files.len(), 4);
        let text = files.iter().find(|f| f.name == "東京_01.txt").unwrap();
        assert_eq!(text.encrypted, password.is_some());
        let mut parent = view.clone();
        if let VfsUri::Archive { inner_path, .. } = &mut parent {
            inner_path.clear();
        }
        let mut roots = Vec::new();
        archive::listing(&tools, &parent, password, &job.cancel, |rows| {
            roots.extend(rows);
            Ok(())
        })
        .unwrap();
        assert_eq!(roots.len(), 1);
        assert_eq!(roots[0].encrypted, password.is_some());
        if password.is_some() {
            assert!(matches!(
                checksum(&tools, &text.uri, None, &mut job),
                Err(AppError::PasswordRequired(_))
            ));
            assert!(matches!(
                checksum(&tools, &text.uri, Some("incorrect"), &mut job),
                Err(AppError::PasswordRequired(_))
            ));
        }
        for name in ["東京_01.txt", "B.bin", "zero.bin"] {
            let member = files.iter().find(|f| f.name == name).unwrap();
            let expected =
                ops::checksum(&base.join("photos and clips").join(name), |_| Ok(())).unwrap();
            assert_eq!(
                checksum(&tools, &member.uri, password, &mut job).unwrap(),
                expected
            );
        }
        let mut stopped = Job::for_test();
        stopped.cancel.cancel();
        assert!(matches!(
            checksum(&tools, &files[0].uri, password, &mut stopped),
            Err(AppError::Cancelled(_))
        ));
        assert_eq!(fs::read_dir(&out).unwrap().count(), 0);
        let request = |password| Unpack {
            tools: &tools,
            archive: &target,
            password,
            selected: &[],
            dest: &out,
            folder: None,
            conflict: ConflictPolicy::AutoRename,
        };
        if password.is_some() {
            assert!(unpack(request(Some("not it")), &mut job).is_err());
            assert_eq!(fs::read_dir(&out).unwrap().count(), 0);
        }
        unpack(request(password), &mut job).unwrap();
        assert_eq!(
            fs::read(out.join("photos and clips/東京_01.txt")).unwrap(),
            b"hello!"
        );
        assert!(out.join("photos and clips/empty").is_dir());
        assert_eq!(
            fs::read(out.join("photos and clips/B.bin")).unwrap(),
            vec![7u8; 131087]
        );
        assert_eq!(
            fs::metadata(out.join("photos and clips/zero.bin"))
                .unwrap()
                .len(),
            0
        );
        let partial = base.join("partial");
        fs::create_dir(&partial).unwrap();
        let selected = files
            .iter()
            .filter(|item| matches!(item.name.as_str(), "東京_01.txt" | "B.bin"))
            .map(|item| item.uri.clone())
            .collect::<Vec<_>>();
        let mut missing = selected.clone();
        let mut absent = selected[0].clone();
        if let VfsUri::Archive { inner_path, .. } = &mut absent {
            *inner_path = "photos and clips/disappeared.txt".into();
        }
        missing.push(absent);
        assert!(matches!(
            from_virtual(
                &tools,
                &missing,
                &partial,
                password,
                ConflictPolicy::Skip,
                &mut job
            ),
            Err(AppError::NotFound(_))
        ));
        assert_eq!(fs::read_dir(&partial).unwrap().count(), 0);
        from_virtual(
            &tools,
            &selected,
            &partial,
            password,
            ConflictPolicy::Skip,
            &mut job,
        )
        .unwrap();
        assert_eq!(fs::read(partial.join("東京_01.txt")).unwrap(), b"hello!");
        assert_eq!(fs::read(partial.join("B.bin")).unwrap(), vec![7u8; 131087]);
        assert_eq!(fs::read_dir(&partial).unwrap().count(), 2);
        let file = files.into_iter().find(|f| f.name == "東京_01.txt").unwrap();
        assert!(file.modified_ms.is_some());
        from_virtual(
            &tools,
            &[file.uri],
            &out,
            password,
            ConflictPolicy::Skip,
            &mut job,
        )
        .unwrap();
        assert_eq!(fs::read(out.join("東京_01.txt")).unwrap(), b"hello!");
    }
    #[test]
    fn zip_and_tar_variants_roundtrip() {
        for ext in ["zip", "tar", "tar.gz", "tar.bz2", "tar.xz", "tar.zst"] {
            roundtrip(ext, None);
        }
        roundtrip("zip", Some("test password"));
    }
    #[test]
    #[ignore = "Requires npm run prepare:tools"]
    fn seven_roundtrip() {
        roundtrip("7z", None);
        roundtrip("7z", Some("test password"));
    }
    #[test]
    #[ignore = "Requires npm run prepare:tools"]
    fn read_rar5_fixture() {
        // A tiny stored RAR5 member, generated locally. All lengths use the
        // one-byte subset of https://www.rarlab.com/technote.htm.
        fn header(dest: &mut Vec<u8>, fields: &[u8]) {
            assert!(fields.len() < 128);
            let data = [&[fields.len() as u8][..], fields].concat();
            dest.extend(crc32fast::hash(&data).to_le_bytes());
            dest.extend(data);
        }
        let mut rar = b"Rar!\x1a\x07\x01\x00".to_vec();
        header(&mut rar, &[1, 0, 0]);
        let name = b"fixture.txt";
        let payload = b"hello";
        let mut fields = vec![2, 2, 5, 4, 5, 32];
        fields.extend(crc32fast::hash(payload).to_le_bytes());
        fields.extend([0, 0, name.len() as u8]);
        fields.extend(name);
        header(&mut rar, &fields);
        rar.extend(payload);
        header(&mut rar, &[5, 0, 0]);
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("fixture.rar");
        fs::write(&path, rar).unwrap();
        let mut job = Job::for_test();
        let tools = Tools::fixtures();
        let root = VfsUri::Archive {
            outer: Box::new(uri(&path).unwrap()),
            inner_path: String::new(),
        };
        let mut rows = vec![];
        archive::listing(&tools, &root, None, &job.cancel, |batch| {
            rows.extend(batch);
            Ok(())
        })
        .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "fixture.txt");
        let hash = checksum(&tools, &rows[0].uri, None, &mut job).unwrap();
        from_virtual(
            &tools,
            &[rows.remove(0).uri],
            temp.path(),
            None,
            ConflictPolicy::Skip,
            &mut job,
        )
        .unwrap();
        assert_eq!(fs::read(temp.path().join("fixture.txt")).unwrap(), payload);
        assert_eq!(
            hash,
            ops::checksum(&temp.path().join("fixture.txt"), |_| Ok(())).unwrap()
        );
    }
    #[test]
    #[ignore = "Requires npm run prepare:tools"]
    fn reads_first_volume_of_split_zip_and_seven() {
        let dir = tempfile::tempdir().unwrap();
        let data = vec![7; 25_000];
        let src = dir.path().join("fixture.bin");
        fs::write(&src, &data).unwrap();
        let tools = Tools::fixtures();
        let mut job = Job::for_test();
        for kind in ["zip", "7z"] {
            let path = dir.path().join(format!("split.{kind}"));
            let mut cmd = tools.command("7zz").unwrap();
            cmd.current_dir(dir.path())
                .arg("a")
                .arg(format!("-t{kind}"))
                .args(["-mx=0", "-v10240b"])
                .arg(&path)
                .arg("fixture.bin");
            stream(cmd, None, &job.cancel, |_| Ok(())).unwrap();
            let first = dir.path().join(format!("split.{kind}.001"));
            assert!(dir.path().join(format!("split.{kind}.003")).exists());
            let root = VfsUri::Archive {
                outer: Box::new(uri(&first).unwrap()),
                inner_path: String::new(),
            };
            let mut rows = vec![];
            archive::listing(&tools, &root, None, &job.cancel, |batch| {
                rows.extend(batch);
                Ok(())
            })
            .unwrap();
            assert_eq!(rows.len(), 1);
            assert_eq!(
                checksum(&tools, &rows[0].uri, None, &mut job).unwrap(),
                ops::checksum(&src, |_| Ok(())).unwrap()
            );
            let out = dir.path().join(kind);
            fs::create_dir(&out).unwrap();
            from_virtual(
                &tools,
                &[rows.remove(0).uri],
                &out,
                None,
                ConflictPolicy::Skip,
                &mut job,
            )
            .unwrap();
            assert_eq!(fs::read(out.join("fixture.bin")).unwrap(), data);
        }
    }
    #[test]
    fn invalid_archive_never_writes_a_partial_tree() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("bad.zip");
        let mut zip = ZipWriter::new(File::create(&path).unwrap());
        for entry in ["valid.txt", "../outside.txt"] {
            zip.start_file(entry, SimpleFileOptions::default()).unwrap();
            zip.write_all(b"test").unwrap();
        }
        zip.finish().unwrap();
        let out = tmp.path().join("out");
        fs::create_dir(&out).unwrap();
        let request = Unpack {
            tools: &Tools::fixtures(),
            archive: &path,
            password: None,
            selected: &[],
            dest: &out,
            folder: None,
            conflict: ConflictPolicy::Skip,
        };
        assert!(unpack(request, &mut Job::for_test()).is_err());
        assert_eq!(fs::read_dir(out).unwrap().count(), 0);
        assert!(!tmp.path().join("outside.txt").exists());
    }
}
