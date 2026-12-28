//! Archive names never become filesystem paths until every component has
//! passed validation. Navigation is read-only and never expands a file.
use super::{local, FileEntry, VfsUri};
use crate::{
    error::{AppError, ResultOf},
    tools::{self, Tools},
};
use std::sync::Arc;
use std::{
    collections::{BTreeMap, HashSet},
    fs::File,
    io::{BufReader, Read},
    path::{Path, PathBuf},
};
use tokio_util::sync::CancellationToken;
use zip::ZipArchive;

#[derive(PartialEq, Eq, Debug, Clone, Copy)]
pub enum Format {
    Zip,
    Tar,
    Gzip,
    Bzip,
    Xz,
    Zstd,
    Seven,
}
pub fn format(path: &Path) -> Format {
    let s = path.to_string_lossy().to_ascii_lowercase();
    if s.ends_with(".zip") {
        Format::Zip
    } else if s.ends_with(".tar") {
        Format::Tar
    } else if s.ends_with(".tar.gz") || s.ends_with(".tgz") {
        Format::Gzip
    } else if s.ends_with(".tar.bz2") || s.ends_with(".tbz2") {
        Format::Bzip
    } else if s.ends_with(".tar.xz") || s.ends_with(".txz") {
        Format::Xz
    } else if s.ends_with(".tar.zst") || s.ends_with(".tzst") {
        Format::Zstd
    } else {
        Format::Seven
    }
}
pub fn tar_reader(path: &Path) -> ResultOf<tar::Archive<Box<dyn Read>>> {
    let file = File::open(path)?;
    let reader: Box<dyn Read> = match format(path) {
        Format::Gzip => Box::new(flate2::read::MultiGzDecoder::new(file)),
        Format::Bzip => Box::new(bzip2::read::MultiBzDecoder::new(file)),
        Format::Xz => Box::new(xz2::read::XzDecoder::new_multi_decoder(file)),
        Format::Zstd => Box::new(zstd::stream::read::Decoder::new(file)?),
        _ => Box::new(file),
    };
    Ok(tar::Archive::new(reader))
}

pub fn safe(raw: &str) -> ResultOf<String> {
    let path = raw.replace('\\', "/");
    let name = path.trim_end_matches('/').trim_start_matches("./");
    if path.starts_with('/')
        || name.contains(':')
        || name.len() > 32 * 1024
        || name.split('/').count() > 256
    {
        return Err(bad_entry());
    }
    if name.is_empty() || name == "." {
        return Ok(String::new());
    }
    for part in name.split('/') {
        local::safe_name(part).map_err(|_| bad_entry())?;
    }
    Ok(name.to_owned())
}
pub fn bad_entry() -> AppError {
    AppError::InvalidLocation(
        "The archive contains an unsafe path, a link or an unsupported entry.".into(),
    )
}
pub type ZipReader = ZipArchive<BufReader<File>>;
pub fn open_zip(path: &Path) -> ResultOf<ZipReader> {
    let input = BufReader::with_capacity(128 * 1024, File::open(path)?);
    let archive = ZipArchive::new(input).map_err(bad_zip)?;
    // Duplicate raw names collapse into one entry in the library's name map.
    // Reject them before displaying a partial list or choosing a copy to read.
    if archive.has_duplicate_names() {
        return Err(AppError::Conflict(
            "The archive contains duplicate paths.".into(),
        ));
    }
    Ok(archive)
}
pub fn bad_zip(err: zip::result::ZipError) -> AppError {
    let msg = err.to_string();
    if msg.to_ascii_lowercase().contains("password") {
        AppError::PasswordRequired("The archive needs a valid password.".into())
    } else {
        AppError::Io(format!("Couldn’t read the ZIP file. {msg}"))
    }
}
#[derive(Clone, Debug)]
pub struct Member {
    pub key: String,
    pub dir: bool,
    pub size: u64,
    pub encrypted: bool,
    pub crc: Option<u32>,
    pub modified_ms: Option<i64>,
    pub index: usize,
}
pub fn check(cancel: &CancellationToken) -> ResultOf<()> {
    if cancel.is_cancelled() {
        Err(AppError::Cancelled("Archive task cancelled.".into()))
    } else {
        Ok(())
    }
}

fn parse_seven(bytes: &[u8]) -> ResultOf<Vec<Member>> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| bad_entry())?
        .replace("\r\n", "\n");
    let mut files = vec![];
    for block in text.split("\n\n") {
        let mut path = None;
        let mut size = None;
        let mut dir = false;
        let mut encrypted = false;
        let mut crc = None;
        let mut modified_ms = None;
        for line in block.lines() {
            if let Some((field, value)) = line.split_once(" = ") {
                match field {
                    "Path" => {
                        if path.is_some() {
                            return Err(bad_entry());
                        }
                        path = Some(safe(value)?);
                    }
                    "Size" => size = value.parse().ok(),
                    "Attributes" => {
                        dir |= value.starts_with('D') || value.contains(" d");
                        if value.contains(" l") || value.starts_with('L') {
                            return Err(bad_entry());
                        }
                    }
                    "Folder" => dir |= value == "+",
                    "Symbolic Link" | "Hard Link" | "Alternate Stream"
                        if !matches!(value, "" | "-") =>
                    {
                        return Err(bad_entry())
                    }
                    "Encrypted" => encrypted = value == "+",
                    "CRC" => crc = u32::from_str_radix(value, 16).ok(),
                    "Modified" => modified_ms = super::archive_clock::from_seven(value),
                    _ => {}
                }
            }
        }
        if let Some(key) = path.filter(|p| !p.is_empty()) {
            files.push(Member {
                key,
                dir,
                encrypted,
                crc,
                modified_ms,
                size: if dir { 0 } else { size.ok_or_else(bad_entry)? },
                index: files.len(),
            });
        }
    }
    Ok(files)
}

pub fn members(
    tools: &Tools,
    path: &Path,
    password: Option<&str>,
    cancel: &CancellationToken,
) -> ResultOf<Vec<Member>> {
    if !super::ops::regular(path)?.is_file() {
        return Err(bad_entry());
    }
    let mut files = vec![];
    check(cancel)?;
    let max = 250_000;
    let too_many =
        || AppError::Unsupported("Archive has too many entries to preview safely.".into());
    match format(path) {
        Format::Zip => {
            let zip = open_zip(path)?;
            if zip.len() > max {
                return Err(too_many());
            }
            for index in 0..zip.len() {
                check(cancel)?;
                // Listing only needs the central directory. Opening a stream
                // for each entry would also seek through the file contents.
                let entry = zip.by_index_data(index).map_err(bad_zip)?;
                if entry.is_symlink() {
                    return Err(bad_entry());
                }
                let key = safe(&entry.name().map_err(bad_zip)?)?;
                if key.is_empty() {
                    continue;
                }
                files.push(Member {
                    key,
                    dir: entry.is_dir(),
                    size: entry.size(),
                    encrypted: entry.encrypted(),
                    crc: Some(entry.crc32()),
                    modified_ms: entry
                        .last_modified()
                        .and_then(super::archive_clock::from_zip),
                    index,
                });
            }
        }
        Format::Seven => {
            let mut cmd = tools.command("7zz")?;
            cmd.args(["l", "-slt", "-ba", "-sccUTF-8", "-bd", "--"])
                .arg(path);
            let mut raw = Vec::new();
            tools::stream(cmd, password, cancel, |bytes| {
                if raw.len() + bytes.len() > 96 * 1024 * 1024 {
                    return Err(too_many());
                }
                raw.extend_from_slice(bytes);
                Ok(())
            })?;
            files = parse_seven(&raw)?;
            if files.len() > max {
                return Err(too_many());
            }
        }
        _ => {
            let mut archive = tar_reader(path)?;
            for (index, entry) in archive.entries()?.enumerate() {
                check(cancel)?;
                if index >= max {
                    return Err(too_many());
                }
                let entry = entry?;
                let kind = entry.header().entry_type();
                if !kind.is_dir() && !kind.is_file() {
                    return Err(bad_entry());
                }
                let key = safe(std::str::from_utf8(&entry.path_bytes()).map_err(|_| bad_entry())?)?;
                if !key.is_empty() {
                    files.push(Member {
                        key,
                        size: entry.size(),
                        dir: kind.is_dir(),
                        encrypted: false,
                        crc: None,
                        modified_ms: entry
                            .header()
                            .mtime()
                            .ok()
                            .and_then(|s| i64::try_from(s).ok())
                            .and_then(|s| s.checked_mul(1000)),
                        index,
                    });
                }
            }
        }
    }
    let mut seen = HashSet::new();
    for f in &files {
        if !seen.insert(f.key.as_str()) {
            return Err(AppError::Conflict(
                "The archive contains duplicate paths.".into(),
            ));
        }
    }
    Ok(files)
}

pub fn outer_path(uri: &VfsUri) -> ResultOf<PathBuf> {
    if let VfsUri::Archive { outer, .. } = uri {
        uri.validate()?;
        return local::native(outer);
    }
    local::native(uri)
}

// Repeated navigation through a compressed TAR must not decompress it for
// every child folder. Cache only names and metadata. Extraction always checks
// a fresh manifest, and unlock requests never read or populate this cache.
struct Catalog {
    path: PathBuf,
    stamp: super::ops::Stamp,
    items: Arc<Vec<Member>>,
    bytes: usize,
}
static RECENT: parking_lot::Mutex<std::collections::VecDeque<Catalog>> =
    parking_lot::Mutex::new(std::collections::VecDeque::new());
fn catalog(
    tools: &Tools,
    path: &Path,
    password: Option<&str>,
    cancel: &CancellationToken,
) -> ResultOf<Arc<Vec<Member>>> {
    check(cancel)?;
    let stamp = super::ops::stamp(path)?;
    if password.is_none() {
        let mut active = RECENT.lock();
        if let Some(index) = active
            .iter()
            .position(|entry| entry.path == path && entry.stamp == stamp)
        {
            let record = active.remove(index).expect("valid index");
            let cached = record.items.clone();
            active.push_back(record);
            return Ok(cached);
        }
    }
    let mut items = members(tools, path, password, cancel)?;
    if stamp != super::ops::stamp(path)? {
        return Err(AppError::Conflict(
            "Archive changed while reading its directory.".into(),
        ));
    }
    items.sort_unstable_by(|a, b| a.key.cmp(&b.key));
    let items = Arc::new(items);
    const BUDGET: usize = 24 * 1024 * 1024;
    let bytes = items.iter().map(|item| item.key.capacity()).sum::<usize>()
        + items.capacity() * std::mem::size_of::<Member>();
    if password.is_none() && bytes <= BUDGET && !items.iter().any(|item| item.encrypted) {
        let mut active = RECENT.lock();
        active.retain(|entry| entry.path != path);
        while active.len() >= 4 || active.iter().map(|r| r.bytes).sum::<usize>() + bytes > BUDGET {
            active.pop_front();
        }
        active.push_back(Catalog {
            path: path.to_owned(),
            stamp,
            items: items.clone(),
            bytes,
        });
    }
    Ok(items)
}

/// Search only validated archive metadata, including folders implied by
/// member names. No entry is extracted and no password is cached here.
pub(crate) fn search_rows(
    tools: &Tools,
    uri: &VfsUri,
    password: Option<&str>,
    cancel: &CancellationToken,
) -> ResultOf<Vec<truongfiles_search::Record>> {
    let VfsUri::Archive { inner_path, .. } = uri else {
        return Err(bad_entry());
    };
    let items = catalog(tools, &outer_path(uri)?, password, cancel)?;
    let prefix = if inner_path.is_empty() {
        String::new()
    } else {
        format!("{inner_path}/")
    };
    let start = items.partition_point(|entry| entry.key.as_str() < prefix.as_str());
    let mut entries = BTreeMap::new();
    for item in &items[start..] {
        check(cancel)?;
        let Some(relative) = item.key.strip_prefix(&prefix) else {
            break;
        };
        if relative.is_empty() {
            continue;
        }
        for (i, _) in relative.match_indices('/') {
            let parent = &item.key[..prefix.len() + i];
            let (size, _) = entries.entry(parent).or_insert((None::<u64>, None::<i64>));
            if size.is_some() {
                return Err(bad_entry());
            }
        }
        let key = item.key.as_str();
        let size = (!item.dir).then_some(item.size);
        if entries
            .insert(key, (size, item.modified_ms))
            .is_some_and(|(old, _)| old.is_some() != size.is_some())
        {
            return Err(bad_entry());
        }
        if entries.len() > 500_000 {
            return Err(AppError::LargeFile(
                "Search in a smaller archive folder.".into(),
            ));
        }
    }
    entries
        .into_iter()
        .map(|(name, (size, modified))| {
            check(cancel)?;
            Ok(truongfiles_search::Record::new(name.into(), size, modified))
        })
        .collect()
}

pub fn listing(
    tools: &Tools,
    uri: &VfsUri,
    password: Option<&str>,
    cancel: &CancellationToken,
    mut send: impl FnMut(Vec<FileEntry>) -> ResultOf<()>,
) -> ResultOf<local::Listing> {
    let VfsUri::Archive { outer, inner_path } = uri else {
        return Err(bad_entry());
    };
    let path = outer_path(uri)?;
    let items = catalog(tools, &path, password, cancel)?;
    let prefix = if inner_path.is_empty() {
        String::new()
    } else {
        format!("{inner_path}/")
    };
    let mut exists = inner_path.is_empty()
        || items
            .binary_search_by(|item| item.key.cmp(inner_path))
            .is_ok_and(|n| items[n].dir);
    let mut nodes = BTreeMap::new();
    let start = items.partition_point(|entry| entry.key.as_str() < prefix.as_str());
    for item in &items[start..] {
        check(cancel)?;
        let Some(child) = item.key.strip_prefix(&prefix) else {
            break;
        };
        exists = true;
        let (name, is_dir) = child
            .split_once('/')
            .map_or((child, item.dir), |(part, _)| (part, true));

        let entry = nodes.entry(name.to_owned()).or_insert_with(|| FileEntry {
            uri: VfsUri::Archive {
                outer: outer.clone(),
                inner_path: format!("{prefix}{name}"),
            },
            name: name.to_owned(),
            is_dir,
            is_archive: !is_dir && local::is_archive(name),
            is_symlink: false,
            size: (!is_dir).then_some(item.size),
            modified_ms: if child == name {
                item.modified_ms
            } else {
                None
            },
            mime_hint: None,
            hidden: name.starts_with('.'),
            readonly: true,
            online_only: false,
            encrypted: false,
        });
        entry.encrypted |= item.encrypted;
        if entry.is_dir != is_dir {
            return Err(AppError::Conflict(
                "A file and folder have the same archive path.".into(),
            ));
        }
    }
    if !exists {
        return Err(AppError::NotFound(
            "This folder is no longer in the archive.".into(),
        ));
    }
    let count = nodes.len();
    let mut rows = nodes.into_values();
    while rows.len() > 0 {
        check(cancel)?;
        send(rows.by_ref().take(512).collect())?;
    }
    Ok(local::Listing {
        count,
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zip_listing_keeps_unicode_names_and_indices_for_large_directories() {
        use std::io::Write;
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("pictures.zip");
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for index in 0..4096 {
            writer
                .start_file(format!("Ảnh/Đà Nẵng {index}.txt"), options)
                .unwrap();
            writer.write_all(&[1, 2, 3]).unwrap();
        }
        std::fs::write(&path, writer.finish().unwrap().into_inner()).unwrap();
        let token = CancellationToken::new();
        let entries = members(&Tools::fixtures(), &path, None, &token).unwrap();
        assert_eq!(entries.len(), 4096);
        for (index, entry) in entries.iter().enumerate() {
            assert_eq!(entry.key, format!("Ảnh/Đà Nẵng {index}.txt"));
            assert_eq!(
                (entry.index, entry.size, entry.dir, entry.encrypted),
                (index, 3, false, false)
            );
        }
        token.cancel();
        assert!(matches!(
            members(&Tools::fixtures(), &path, None, &token),
            Err(AppError::Cancelled(_))
        ));
    }

    #[test]
    fn duplicate_zip_names_do_not_silently_hide_a_file() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("duplicates.zip");
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for name in ["first.txt", "other.txt"] {
            writer
                .start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
        }
        // The writer enforces unique names. Give the second member the
        // same name in its local header and central directory entry.
        let mut bytes = writer.finish().unwrap().into_inner();
        let other = b"other.txt";
        let offsets: Vec<_> = bytes
            .windows(other.len())
            .enumerate()
            .filter_map(|(i, b)| (b == other).then_some(i))
            .collect();
        assert_eq!(offsets.len(), 2);
        for pos in offsets {
            bytes[pos..pos + other.len()].copy_from_slice(b"first.txt");
        }
        std::fs::write(&path, bytes).unwrap();
        assert!(matches!(open_zip(&path), Err(AppError::Conflict(_))));
    }

    #[test]
    fn archive_search_finds_implicit_folders_within_scope_without_extracting() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("fixture.tar");
        let mut builder = tar::Builder::new(File::create(&archive).unwrap());
        for name in ["art/set/one.txt", "art/set/two.jpg", "artifacts/other.txt"] {
            let mut header = tar::Header::new_gnu();
            header.set_size(3);
            header.set_cksum();
            builder.append_data(&mut header, name, &b"abc"[..]).unwrap();
        }
        builder.finish().unwrap();
        drop(builder);
        let uri = VfsUri::Archive {
            outer: Box::new(local::uri(&archive).unwrap()),
            inner_path: "art".into(),
        };
        let token = CancellationToken::new();
        let rows = search_rows(&Tools::fixtures(), &uri, None, &token).unwrap();
        assert_eq!(
            rows.iter()
                .map(|r| (r.path.as_ref(), r.size))
                .collect::<Vec<_>>(),
            [
                ("art/set", None),
                ("art/set/one.txt", Some(3)),
                ("art/set/two.jpg", Some(3))
            ]
        );
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        token.cancel();
        assert!(search_rows(&Tools::fixtures(), &uri, None, &token).is_err());
    }

    #[test]
    fn nested_tar_reuses_names_but_a_new_archive_invalidates_the_cache() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("files.tar");
        let create = |name: &str, size: u64| {
            let mut tar = tar::Builder::new(File::create(&path).unwrap());
            let mut header = tar::Header::new_gnu();
            header.set_size(size);
            header.set_cksum();
            tar.append_data(&mut header, name, std::io::repeat(4).take(size))
                .unwrap();
            tar.finish().unwrap();
        };
        create("nest/file.txt", 4);
        let token = CancellationToken::new();
        let tools = Tools::fixtures();
        let first = catalog(&tools, &path, None, &token).unwrap();
        assert!(Arc::ptr_eq(
            &first,
            &catalog(&tools, &path, None, &token).unwrap()
        ));
        let uri = VfsUri::Archive {
            outer: Box::new(local::uri(&path).unwrap()),
            inner_path: "nest".into(),
        };
        let mut names = vec![];
        listing(&tools, &uri, None, &token, |rows| {
            names.extend(rows);
            Ok(())
        })
        .unwrap();
        assert_eq!(names[0].name, "file.txt");
        create("changed/second.txt", 1256);
        assert!(listing(&tools, &uri, None, &token, |_| Ok(())).is_err());
        assert_eq!(
            catalog(&tools, &path, None, &token).unwrap()[0].key,
            "changed/second.txt"
        );
        token.cancel();
        assert!(catalog(&tools, &path, None, &token).is_err());
    }
    #[test]
    fn paths_and_seven_listing_are_checked_before_extraction() {
        for name in [
            "../a",
            "a/../../bad",
            "/absolute",
            r"\\nas\share",
            r"C:\file",
            "item:stream",
            "a//b",
            "line\nbreak",
        ] {
            assert!(safe(name).is_err(), "{name}");
        }
        assert_eq!(safe("./foo/bar/").unwrap(), "foo/bar");
        let items =
            parse_seven(b"Path = sub\\name.txt\r\nSize = 31\r\nEncrypted = +\r\n\r\n").unwrap();
        assert_eq!(items[0].key, "sub/name.txt");
        assert!(items[0].encrypted);
        assert!(parse_seven(b"Path = sub\nSymbolic Link = ..\nSize = 0\n").is_err());
    }
}
