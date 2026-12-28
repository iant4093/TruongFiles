//! Optional warm start for explicitly selected *whole* NTFS volumes. This is
//! a provisional list of names. The normal walk then fills in exact sizes,
//! hard links and missing metadata. Never ask for elevation or enable a journal.
use ::windows::Win32::{
    Foundation::{ERROR_HANDLE_EOF, HANDLE},
    System::{
        Ioctl::{FSCTL_ENUM_USN_DATA, MFT_ENUM_DATA_V0},
        IO::DeviceIoControl,
    },
};
use globset::GlobSet;
use std::{collections::HashMap, fs::File, os::windows::io::AsRawHandle, path::Path};
use tokio_util::sync::CancellationToken;
use truongfiles_search::Record;

struct Name {
    parent: u64,
    attrs: u32,
    name: String,
}
const MAX_NAMES: usize = 1_500_000;
const ROOT: u64 = 5;
const ID_MASK: u64 = 0x0000_ffff_ffff_ffff;
fn u16_at(src: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(src.get(at..at + 2)?.try_into().ok()?))
}
fn u32_at(src: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(src.get(at..at + 4)?.try_into().ok()?))
}
fn u64_at(src: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(src.get(at..at + 8)?.try_into().ok()?))
}

fn parse(mut block: &[u8], out: &mut HashMap<u64, Name>) -> Option<()> {
    while !block.is_empty() {
        let size = u32_at(block, 0)? as usize;
        if size < 60 || size > block.len() || u16_at(block, 4)? != 2 || out.len() >= MAX_NAMES {
            return None;
        }
        let record = &block[..size];
        let id = u64_at(record, 8)? & ID_MASK;
        let parent = u64_at(record, 16)? & ID_MASK;
        let attrs = u32_at(record, 52)?;
        let start = u16_at(record, 58)? as usize;
        let length = u16_at(record, 56)? as usize;
        if start < 60 || !length.is_multiple_of(2) {
            return None;
        }
        let utf16 = record
            .get(start..start + length)?
            .chunks_exact(2)
            .map(|p| u16::from_le_bytes([p[0], p[1]]))
            .collect::<Vec<_>>();
        if attrs & (0x400 | 0x1000 | 0x40000 | 0x400000) == 0 && id > ROOT {
            if let Ok(name) = String::from_utf16(&utf16) {
                if !name.starts_with('$') && crate::vfs::local::safe_name(&name).is_ok() {
                    out.insert(
                        id,
                        Name {
                            parent,
                            attrs,
                            name,
                        },
                    );
                }
            }
        }
        block = &block[size..];
    }
    Some(())
}

pub(crate) fn warm_names(
    root: &Path,
    filters: &GlobSet,
    cancel: &CancellationToken,
) -> Option<Vec<Record>> {
    let drive = root.to_str()?;
    let b = drive.as_bytes();
    if b.len() != 3 || !b[0].is_ascii_alphabetic() || b[1] != b':' || !matches!(b[2], b'\\' | b'/')
    {
        return None;
    }
    let file = File::open(format!(r"\\.\{}:", b[0] as char)).ok()?;
    let handle = HANDLE(file.as_raw_handle());
    let mut request = MFT_ENUM_DATA_V0 {
        StartFileReferenceNumber: 0,
        LowUsn: 0,
        HighUsn: i64::MAX,
    };
    let mut buffer = vec![0u8; 256 * 1024];
    let mut names = HashMap::new();
    while !cancel.is_cancelled() {
        let mut written = 0;
        // SAFETY: the handle is owned by File. Buffers have their stated sizes
        // and the call is synchronous. We only accept well-formed V2 records.
        let result = unsafe {
            DeviceIoControl(
                handle,
                FSCTL_ENUM_USN_DATA,
                Some(std::ptr::from_ref(&request).cast()),
                std::mem::size_of_val(&request) as u32,
                Some(buffer.as_mut_ptr().cast()),
                buffer.len() as u32,
                Some(&mut written),
                None,
            )
        };
        if let Err(err) = result {
            if err.code() == ERROR_HANDLE_EOF.to_hresult() {
                break;
            }
            return None;
        }
        let block = buffer.get(..written as usize)?;
        let next = u64_at(block, 0)?;
        if next <= request.StartFileReferenceNumber {
            return None;
        }
        request.StartFileReferenceNumber = next;
        parse(&block[8..], &mut names)?;
    }
    let mut rows = vec![];
    let mut pieces = Vec::new();
    for node in names.values() {
        if cancel.is_cancelled() {
            return None;
        }
        let mut at = node;
        pieces.clear();
        for _ in 0..256 {
            pieces.push(&at.name);
            if at.parent == ROOT {
                break;
            }
            let Some(parent) = names.get(&at.parent) else {
                break;
            };
            at = parent;
        }
        if at.parent != ROOT {
            continue;
        }
        let mut path = root.to_owned();
        if pieces.iter().rev().any(|item| {
            path.push(item);
            filters.is_match(&path)
        }) {
            continue;
        }
        rows.push(Record::new(
            path.into_os_string().into_string().ok()?,
            (node.attrs & 0x10 == 0).then_some(0),
            None,
        ));
    }
    Some(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parser_rejects_truncated_and_non_v2_records() {
        let mut out = HashMap::new();
        let mut record = [0u8; 64];
        assert!(parse(&record, &mut out).is_none());
        record[0] = 64;
        record[4] = 2;
        record[8] = 29;
        record[16] = 5;
        record[56] = 2;
        record[58] = 60;
        record[60] = b'a';
        parse(&record, &mut out).unwrap();
        assert_eq!(out[&29].name, "a");
        record[56] = 90;
        assert!(parse(&record, &mut out).is_none());
        record[4] = 3;
        assert!(parse(&record, &mut out).is_none());
    }
}
