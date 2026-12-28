//! Bounded embedded-preview reader. The JPEG marker walk is adapted from
//! TruongPhoto's raw.rs. No photo catalog, RAW decoder or shared app state.
use std::{fs::File, io::Read, path::Path};
const MAX_RAW_SCAN_BYTES: u64 = 64 * 1024 * 1024;
const MAX_PIXELS: u64 = 100_000_000;
pub fn supported(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "cr3"
            | "cr2"
            | "dng"
            | "arw"
            | "nef"
            | "nrw"
            | "raf"
            | "rw2"
            | "orf"
            | "pef"
            | "srw"
            | "3fr"
            | "rwl"
            | "iiq"
            | "sr2"
    )
}
fn dct_jpeg_dims(stream: &[u8]) -> Option<(u32, u32)> {
    if stream.len() < 4 || stream[0] != 0xFF || stream[1] != 0xD8 {
        return None;
    }
    let mut i = 2usize;
    while i + 3 < stream.len() {
        if stream[i] != 0xFF {
            return None;
        }
        let marker = stream[i + 1];
        match marker {
            0xFF => {
                i += 1;
                continue;
            }
            0xC0..=0xC2 => {
                let h = u16::from_be_bytes([*stream.get(i + 5)?, *stream.get(i + 6)?]);
                let w = u16::from_be_bytes([*stream.get(i + 7)?, *stream.get(i + 8)?]);
                return (w > 0 && h > 0).then_some((u32::from(w), u32::from(h)));
            }
            // SOF3 (lossless), SOF5..SOF15 (hierarchical / arithmetic): not supported.
            0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => return None,
            0xD8 | 0x01 | 0xD0..=0xD7 => {
                i += 2;
                continue;
            }
            0xDA | 0xD9 => return None,
            _ => {
                let seg_len = u16::from_be_bytes([stream[i + 2], stream[i + 3]]) as usize;
                if seg_len < 2 {
                    return None;
                }
                i += 2 + seg_len;
            }
        }
    }
    None
}

/// Walks a JPEG bitstream starting at `start` (`FF D8 FF`) by skipping segment lengths
/// (so embedded EXIF APP1 thumbnails' `FF D9` markers do not prematurely truncate the stream)
/// and scanning entropy-coded data after `FF DA` (SOS) until the true `FF D9` (EOI).
fn find_jpeg_end_offset(data: &[u8], start: usize) -> Option<usize> {
    if start + 4 > data.len() || data[start] != 0xFF || data[start + 1] != 0xD8 {
        return None;
    }
    let mut i = start + 2;
    while i + 1 < data.len() {
        // Advance to next marker prefix 0xFF (skip padding 0xFF bytes).
        if data[i] != 0xFF {
            return None;
        }
        while i < data.len() && data[i] == 0xFF {
            i += 1;
        }
        if i >= data.len() {
            return None;
        }
        let marker = data[i];
        i += 1;
        match marker {
            0xD9 => return Some(i),         // EOI
            0x01 | 0xD0..=0xD8 => continue, // Standalone markers (TEM, RST0..7, SOI)
            0xDA => {
                // SOS header length + entropy-coded scan until unstuffed non-RST marker.
                if i + 2 > data.len() {
                    return None;
                }
                let seg_len = u16::from_be_bytes([data[i], data[i + 1]]) as usize;
                if seg_len < 2 || i + seg_len > data.len() {
                    return None;
                }
                i += seg_len;
                while i + 1 < data.len() {
                    i += memchr::memchr(0xff, &data[i..])?;
                    if i + 1 >= data.len() {
                        return None;
                    }
                    if data[i] == 0xFF {
                        let next = data[i + 1];
                        if next == 0x00 || (0xD0..=0xD7).contains(&next) {
                            i += 2;
                            continue;
                        }
                        if next == 0xFF {
                            i += 1;
                            continue;
                        }
                        if next == 0xD9 {
                            return Some(i + 2);
                        }
                        // Another marker (e.g., progressive JPEG DHT/SOS/DRI): resume outer marker loop.
                        break;
                    }
                    i += 1;
                }
            }
            _ => {
                if i + 2 > data.len() {
                    return None;
                }
                let seg_len = u16::from_be_bytes([data[i], data[i + 1]]) as usize;
                if seg_len < 2 || i + seg_len > data.len() {
                    return None;
                }
                i += seg_len;
            }
        }
    }
    None
}

#[derive(Debug)]
pub struct Preview {
    pub bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
}
impl Preview {
    fn long_edge(&self) -> u32 {
        self.width.max(self.height)
    }
}
/// Prefer the smallest complete displayable stream above the requested
/// resolution. If only smaller ones exist, pick the largest of those.
pub fn embedded(data: &[u8], target: u32) -> Option<Preview> {
    let mut best: Option<(&[u8], u32, u32)> = None;
    let mut start = 0;
    let search = memchr::memmem::Finder::new(b"\xff\xd8\xff");
    for _ in 0..1024 {
        let Some(relative) = search.find(&data[start..]) else {
            break;
        };
        let at = start + relative;
        start = at + 3;
        let Some((width, height)) = dct_jpeg_dims(&data[at..]) else {
            continue;
        };
        if u64::from(width) * u64::from(height) > MAX_PIXELS {
            continue;
        }
        let Some(end) = find_jpeg_end_offset(data, at) else {
            continue;
        };
        let long = width.max(height);
        if best.is_none_or(|(_, w, h)| {
            let prev = w.max(h);
            if prev < target {
                long > prev
            } else {
                long >= target && long < prev
            }
        }) {
            best = Some((&data[at..end], width, height));
        }
        start = end;
    }
    let (jpeg, width, height) = best?;
    Some(Preview {
        bytes: jpeg.to_vec(),
        width,
        height,
    })
}
pub fn extract(path: &Path, target: u32) -> Option<Preview> {
    let mut file = File::open(path).ok()?;
    let size = file.metadata().ok()?.len();
    from_ranges(size, target, |_, buf| file.read_exact(buf))
        .ok()
        .flatten()
}

// A RAF header specifies its display JPEG explicitly. A 1280px stream
// in an older camera file can be its largest available preview. Once that
// complete stream is present, there is no need to scan the sensor data.
// https://exiv2.org/book/index.html (Fujifilm RAF)
fn raf_preview(data: &[u8], target: u32) -> Option<Preview> {
    if !data.starts_with(b"FUJIFILMCCD-RAW ") {
        return None;
    }
    let offset = u32::from_be_bytes(data.get(84..88)?.try_into().ok()?) as usize;
    let length = u32::from_be_bytes(data.get(88..92)?.try_into().ok()?) as usize;
    if offset < 92 || length < 4 {
        return None;
    }
    let jpeg = data.get(offset..offset.checked_add(length)?)?;
    let (width, height) = dct_jpeg_dims(jpeg)?;
    if width.max(height) < target.min(1024) || u64::from(width) * u64::from(height) > MAX_PIXELS {
        return None;
    }
    let end = find_jpeg_end_offset(jpeg, 0)?;
    Some(Preview {
        bytes: jpeg[..end].to_vec(),
        width,
        height,
    })
}

/// Extend one prefix, in order, without reopening the file. This lets a
/// preview use its existing handle and stop pending local or cloud reads.
/// Each request is at most two MiB even when a large preview is near the end.
pub fn from_ranges<E>(
    size: u64,
    target: u32,
    mut read: impl FnMut(u64, &mut [u8]) -> Result<(), E>,
) -> Result<Option<Preview>, E> {
    let size = size.min(MAX_RAW_SCAN_BYTES);
    let mut data = Vec::new();
    let mut preview = None;
    for head in [512u64 << 10, 2u64 << 20, 8u64 << 20, MAX_RAW_SCAN_BYTES] {
        let end = head.min(size) as usize;
        if end <= data.len() {
            break;
        }
        let mut start = data.len();
        data.resize(end, 0);
        while start < end {
            let next = (start + (2 << 20)).min(end);
            read(start as u64, &mut data[start..next])?;
            start = next;
        }
        if let Some(ready) = raf_preview(&data, target) {
            return Ok(Some(ready));
        }
        preview = embedded(&data, target);
        if preview
            .as_ref()
            .is_some_and(|p| p.long_edge() >= target || (head >= 8 << 20 && p.long_edge() >= 1024))
            || end == size as usize
        {
            break;
        }
    }
    Ok(preview)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{codecs::jpeg::JpegEncoder, ExtendedColorType, ImageEncoder};
    fn jpeg(size: u32) -> Vec<u8> {
        let mut out = Vec::new();
        JpegEncoder::new_with_quality(&mut out, 75)
            .write_image(
                &vec![97; size as usize * 12],
                size,
                4,
                ExtendedColorType::Rgb8,
            )
            .unwrap();
        out
    }
    #[test]
    fn chooses_a_complete_stream_and_skips_nested_exif_thumbnails() {
        let a = jpeg(144);
        let b = jpeg(720);
        let c = jpeg(1920);
        let mut bytes = b"\0\0\0\x18ftypcrx ".to_vec();
        bytes.extend_from_slice(&a);
        bytes.extend_from_slice(&[0xff, 0xd8, 0xff, 0xe1]);
        bytes.extend_from_slice(&((a.len() + 2) as u16).to_be_bytes());
        bytes.extend_from_slice(&a);
        bytes.extend_from_slice(&b[2..]);
        bytes.extend_from_slice(&c);
        let p = embedded(&bytes, 500).unwrap();
        assert_eq!((p.width, p.height), (720, 4));
        assert_eq!(image::load_from_memory(&p.bytes).unwrap().width(), 720);
        assert_eq!(embedded(&bytes, 1500).unwrap().width, 1920);
        assert_eq!(
            embedded(&bytes[..bytes.len() - 2], 1500).unwrap().width,
            720
        );
        assert!(embedded(b"\xff\xd8\xff\xc3bad", 1).is_none());
        assert!(embedded(&a[..a.len() - 1], 1).is_none());
    }
    #[test]
    fn range_reads_stop_after_the_first_suitable_preview_or_cancellation() {
        let jpeg = jpeg(1620);
        let mut reads = vec![];
        let image = from_ranges(128 << 20, 1440, |start, buf| {
            reads.push((start, buf.len()));
            buf[..jpeg.len()].copy_from_slice(&jpeg);
            Ok::<_, ()>(())
        })
        .unwrap()
        .unwrap();
        assert_eq!(reads, [(0, 512 << 10)]);
        assert_eq!(image.bytes, jpeg);

        let mut end = 0;
        let failed = from_ranges(80 << 20, 1440, |start, buf| {
            assert_eq!(start, end);
            assert!(buf.len() <= 2 << 20);
            end += buf.len() as u64;
            if end > 2 << 20 {
                return Err("cancelled");
            }
            Ok(())
        });
        assert_eq!(failed.unwrap_err(), "cancelled");
        assert_eq!(end, 4 << 20);
    }
    #[test]
    fn raf_preview_stops_at_the_declared_jpeg_and_rejects_bad_bounds() {
        let jpeg = jpeg(1280);
        let mut data = vec![0; 512 << 10];
        data[..16].copy_from_slice(b"FUJIFILMCCD-RAW ");
        data[84..88].copy_from_slice(&148u32.to_be_bytes());
        data[88..92].copy_from_slice(&(jpeg.len() as u32).to_be_bytes());
        data[148..148 + jpeg.len()].copy_from_slice(&jpeg);
        let item = from_ranges(25 << 20, 1440, |start, buf| {
            assert_eq!(start, 0);
            buf.copy_from_slice(&data);
            Ok::<_, ()>(())
        })
        .unwrap()
        .unwrap();
        assert_eq!(item.bytes, jpeg);
        assert!(raf_preview(&data[..88], 1440).is_none());
        data[88..92].copy_from_slice(&16u32.to_be_bytes());
        assert!(raf_preview(&data, 1440).is_none());
        data[84..92].fill(0xff);
        assert!(raf_preview(&data, 1440).is_none());
        let fallback = from_ranges(data.len() as u64, 1440, |_, buf| {
            buf.copy_from_slice(&data);
            Ok::<_, ()>(())
        })
        .unwrap()
        .unwrap();
        assert_eq!(fallback.bytes, jpeg);
    }

    #[test]
    fn reads_cr3_headers_across_scan_blocks() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("photo.CR3");
        let mut bytes = b"\0\0\0\x18ftypcrx ".to_vec();
        bytes.resize(512 * 1024 - 1, 0);
        bytes.extend_from_slice(&jpeg(1450));
        std::fs::write(&path, bytes).unwrap();
        assert_eq!(extract(&path, 1024).unwrap().width, 1450);
    }
    #[test]
    #[ignore = "optional external camera fixtures"]
    fn real_camera_previews_decode() {
        let Some(folder) = std::env::var_os("TRUONGFILES_RAW_FIXTURES") else {
            return;
        };
        for ext in ["cr3", "arw", "dng", "nef", "raf"] {
            let path = Path::new(&folder).join(format!("sample.{ext}"));
            let item = extract(&path, 1440).unwrap_or_else(|| panic!("Missing JPEG in {ext}"));
            let decoded = image::load_from_memory(&item.bytes).unwrap();
            assert_eq!(
                (item.width, item.height),
                (decoded.width(), decoded.height())
            );
            println!("{ext} {} x {}", item.width, item.height);
        }
    }
}
