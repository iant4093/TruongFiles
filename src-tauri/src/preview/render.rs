use super::{
    cancelled,
    source::{Input, IMAGE_LIMIT},
    unsupported, Asset, Content, Kind,
};
use crate::{
    cloud::Cloud,
    editor,
    error::{AppError, ResultOf},
    jobs::{convert, media},
    tools::Tools,
    vfs::{local, ops, rclone::RcloneProvider, ArchiveProvider, VfsUri},
};
use std::{io::Cursor, path::Path};
use tokio_util::sync::CancellationToken;
use truongfiles_workbench::{
    pictures::{self, extension},
    raw,
};

const TEXT: u64 = 64 * 1024;
const MAX_ARCHIVE: u64 = 256 * 1024 * 1024;
fn too_big() -> AppError {
    AppError::LargeFile(
        "This file is too large for Quick Preview. Open a local copy in its usual app.".into(),
    )
}
fn snippet(mut bytes: Vec<u8>, truncated: bool) -> ResultOf<Content> {
    // A 64 KiB prefix can end halfway through a Unicode character.
    if truncated {
        if matches!(bytes.get(..2), Some([0xff, 0xfe]) | Some([0xfe, 0xff])) {
            if let Some(last) = bytes.last_chunk::<2>() {
                let unit = if bytes[0] == 0xff {
                    u16::from_le_bytes(*last)
                } else {
                    u16::from_be_bytes(*last)
                };
                if (0xd800..=0xdbff).contains(&unit) {
                    bytes.truncate(bytes.len() - 2);
                }
            }
        } else if let Err(err) = std::str::from_utf8(&bytes) {
            if err.error_len().is_none() {
                bytes.truncate(err.valid_up_to());
            }
        }
    }
    let text = editor::preview_text(bytes).map_err(|_| unsupported())?;
    let controls = text
        .chars()
        .filter(|ch| ch.is_control() && !matches!(ch, '\n' | '\t'))
        .take(8)
        .count();
    if controls >= 8 {
        return Err(unsupported());
    }
    Ok(Content::Text(text, truncated))
}

fn native_mime(ext: &str) -> Option<(Kind, &'static str)> {
    Some(match ext {
        "png" => (Kind::Image, "image/png"),
        "jpg" | "jpeg" | "jfif" => (Kind::Image, "image/jpeg"),
        "webp" => (Kind::Image, "image/webp"),
        "gif" => (Kind::Image, "image/gif"),
        "bmp" => (Kind::Image, "image/bmp"),
        "ico" => (Kind::Image, "image/x-icon"),
        "mp4" | "m4v" => (Kind::Video, "video/mp4"),
        "webm" => (Kind::Video, "video/webm"),
        "mov" => (Kind::Video, "video/quicktime"),
        "avi" => (Kind::Video, "video/x-msvideo"),
        "mkv" => (Kind::Video, "video/x-matroska"),
        "wmv" => (Kind::Video, "video/x-ms-wmv"),
        "flv" => (Kind::Video, "video/x-flv"),
        "3gp" => (Kind::Video, "video/3gpp"),
        "mpg" | "mpeg" => (Kind::Video, "video/mpeg"),
        "ts" | "mts" | "m2ts" => (Kind::Video, "video/mp2t"),
        "flac" => (Kind::Audio, "audio/flac"),
        "mp3" => (Kind::Audio, "audio/mpeg"),
        "m4a" => (Kind::Audio, "audio/mp4"),
        "aac" => (Kind::Audio, "audio/aac"),
        "ogg" | "opus" => (Kind::Audio, "audio/ogg"),
        "wav" => (Kind::Audio, "audio/wav"),
        "wma" => (Kind::Audio, "audio/x-ms-wma"),
        "aiff" | "aif" => (Kind::Audio, "audio/aiff"),
        "ac3" => (Kind::Audio, "audio/ac3"),
        "pdf" => (Kind::Pdf, "application/pdf"),
        _ => return None,
    })
}

pub(super) fn open(
    tools: &Tools,
    cloud: &Cloud,
    uri: VfsUri,
    password: Option<String>,
    cancel: CancellationToken,
) -> ResultOf<Content> {
    uri.validate()?;
    if cancel.is_cancelled() {
        return Err(cancelled());
    }
    match &uri {
        VfsUri::Cloud { path, .. } => {
            let input = Input::remote(RcloneProvider(cloud.clone()), &uri, cancel)?;
            display(tools, input, &extension(Path::new(path)), None)
        }
        VfsUri::Archive { .. } => {
            let provider = ArchiveProvider {
                tools: tools.clone(),
                password,
            };
            let item = provider.inspect(&uri, &cancel)?;
            if item.is_dir || item.is_symlink {
                return Err(unsupported());
            }
            if item.size.is_some_and(|s| s > MAX_ARCHIVE) {
                return Err(too_big());
            }
            let temp = provider.materialize(&uri, MAX_ARCHIVE, cancel.clone())?;
            let input = Input::local(&temp.path, Some(temp.directory), cancel)?;
            display(tools, input, &extension(&temp.path), Some(&temp.path))
        }
        _ => {
            let path = local::native(&uri)?;
            let input = Input::local(&path, None, cancel)?;
            display(tools, input, &extension(&path), Some(&path))
        }
    }
}

fn display(tools: &Tools, input: Input, ext: &str, path: Option<&Path>) -> ResultOf<Content> {
    if input.cancel.is_cancelled() {
        return Err(cancelled());
    }
    if raw::supported(ext) {
        let embedded = raw::from_ranges(input.size, 1440, |start, buf| input.fill(start, buf))?
            .ok_or_else(|| {
                AppError::Unsupported("No embedded JPEG preview was found in this RAW file.".into())
            })?;
        return Ok(Content::File(Asset {
            input: Input::memory(embedded.bytes, input.cancel),
            mime: "image/jpeg",
            kind: Kind::Image,
            raw: true,
        }));
    }
    if ext == "ts" {
        let bytes = input.read(0, TEXT.min(input.size))?;
        if bytes.first() != Some(&0x47) || bytes.get(188) != Some(&0x47) {
            return snippet(bytes, input.size > TEXT);
        }
    }
    if let Some((kind, mime)) = native_mime(ext) {
        if kind == Kind::Image && input.size > IMAGE_LIMIT {
            return Err(too_big());
        }
        if kind == Kind::Pdf && input.size > u32::MAX as u64 {
            return Err(too_big());
        }
        return Ok(Content::File(Asset {
            input,
            mime,
            kind,
            raw: false,
        }));
    }
    if convert::picture(ext) {
        let mut scratch = None;
        let source = if let Some(p) = path {
            p
        } else {
            if input.size > IMAGE_LIMIT {
                return Err(too_big());
            }
            let temp = tempfile::Builder::new()
                .suffix(&format!(".{ext}"))
                .tempfile()?;
            std::fs::write(temp.path(), input.read(0, input.size)?)?;
            scratch.insert(temp).path()
        };
        let (bytes, mime) = if matches!(ext, "avif" | "heic" | "heif") {
            (
                media::still(tools, source, 4096, &input.cancel)?,
                "image/png",
            )
        } else {
            let image = pictures::load(source).map_err(convert::error)?;
            let image = pictures::bounded(image, Some(4096), false).map_err(convert::error)?;
            let mut out = Cursor::new(Vec::new());
            pictures::encode(image, &mut out, "webp", 92).map_err(convert::error)?;
            (out.into_inner(), "image/webp")
        };
        if bytes.len() as u64 > IMAGE_LIMIT {
            return Err(too_big());
        }
        return Ok(Content::File(Asset {
            input: Input::memory(bytes, input.cancel),
            mime,
            kind: Kind::Image,
            raw: false,
        }));
    }
    snippet(input.read(0, TEXT.min(input.size))?, input.size > TEXT)
}

pub(super) fn thumbnail(
    tools: &Tools,
    uri: VfsUri,
    edge: u32,
    (size, modified): (Option<u64>, Option<i64>),
    cancel: &CancellationToken,
) -> ResultOf<Vec<u8>> {
    if !matches!(uri, VfsUri::Local { .. }) || !(32..=640).contains(&edge) {
        return Err(unsupported());
    }
    let path = local::native(&uri)?;
    if path.to_string_lossy().starts_with(r"\\") {
        return Err(unsupported());
    }
    let meta = ops::regular(&path)?;
    if !meta.is_file() {
        return Err(unsupported());
    }
    if cancel.is_cancelled() {
        return Err(cancelled());
    }
    let changed =
        || AppError::Conflict("File changed. Refresh the folder for its new thumbnail.".into());
    if size.is_some_and(|bytes| bytes != meta.len())
        || (modified.is_some() && modified != local::modified_ms(&meta))
    {
        return Err(changed());
    }
    let ext = extension(&path);
    let bytes = if matches!(ext.as_str(), "heif" | "heic" | "avif")
        || convert::video(&ext) && !matches!(ext.as_str(), "gif" | "ts")
    {
        media::still(tools, &path, edge, cancel)?
    } else if convert::picture(&ext) {
        pictures::thumbnail_checked(&path, edge, || cancel.is_cancelled())
            .map_err(convert::error)?
    } else {
        return Err(unsupported());
    };
    if cancel.is_cancelled() {
        return Err(cancelled());
    }
    if ops::stamp(&path)? != ops::Stamp::from(&meta) {
        return Err(changed());
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    fn check(path: &Path) -> ResultOf<Content> {
        let tools = Tools::fixtures();
        let cloud = Cloud::new(tools.clone(), path.parent().unwrap());
        open(
            &tools,
            &cloud,
            local::uri(path)?,
            None,
            CancellationToken::new(),
        )
    }
    #[test]
    fn preview_text_prefix_ends_at_complete_unicode_character() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("index.ts");
        let mut text = "x".repeat(TEXT as usize - 1);
        text.push('ộ');
        fs::write(&path, text).unwrap();
        let Content::Text(short, true) = check(&path).unwrap() else {
            panic!()
        };
        assert_eq!(short.len(), TEXT as usize - 1);
        let mut utf16 = vec![0xff, 0xfe];
        utf16.extend(
            "t".repeat(TEXT as usize / 2 - 2)
                .encode_utf16()
                .flat_map(u16::to_le_bytes),
        );
        utf16.extend("🙂".encode_utf16().flat_map(u16::to_le_bytes));
        fs::write(&path, utf16).unwrap();
        let Content::Text(short, true) = check(&path).unwrap() else {
            panic!()
        };
        assert_eq!(short.len(), TEXT as usize / 2 - 2);
        fs::write(&path, [1, 2, 0, 3]).unwrap();
        assert!(check(&path).is_err());
        fs::write(&path, "<script>alert()</script>").unwrap();
        let Content::Text(short, false) = check(&path).unwrap() else {
            panic!()
        };
        assert_eq!(short, "<script>alert()</script>");
    }
    #[test]
    fn preview_mime_pdf_chunks_and_no_remote_thumbnails() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Board.PDF");
        fs::write(&path, b"%PDF-1.7\n").unwrap();
        let Content::File(pdf) = check(&path).unwrap() else {
            panic!()
        };
        assert_eq!(pdf.kind, Kind::Pdf);
        assert_eq!(pdf.input.read(1, 3).unwrap(), b"PDF");
        assert!(pdf.input.read(u64::MAX, 1).is_err());
        assert!(pdf.input.read(3, u64::MAX).is_err());
        pdf.input.cancel.cancel();
        assert!(matches!(pdf.input.read(0, 1), Err(AppError::Cancelled(_))));
        let remote = VfsUri::Cloud {
            remote: "Test".into(),
            path: "file.png".into(),
        };
        assert!(thumbnail(
            &Tools::fixtures(),
            remote,
            128,
            (None, None),
            &CancellationToken::new()
        )
        .is_err());
    }
    #[test]
    fn preview_local_png_thumbnail_and_tiff_display() {
        let dir = tempfile::tempdir().unwrap();
        for format in ["png", "tiff"] {
            let path = dir.path().join(format!("mini.{format}"));
            let frame = pictures::decode(b"P6\n3 2\n255\n123456789abcdefghi").unwrap();
            pictures::encode(frame, &mut fs::File::create(&path).unwrap(), format, 85).unwrap();
            let Content::File(asset) = check(&path).unwrap() else {
                panic!()
            };
            assert_eq!(asset.kind, Kind::Image);
            assert_eq!(
                asset.mime,
                if format == "png" {
                    "image/png"
                } else {
                    "image/webp"
                }
            );
            let data = asset.input.read(0, asset.input.size).unwrap();
            assert_eq!(pictures::decode(&data).unwrap().width(), 3);
            let version = fs::symlink_metadata(&path).unwrap();
            let uri = local::uri(&path).unwrap();
            assert!(matches!(
                thumbnail(
                    &Tools::fixtures(),
                    uri.clone(),
                    128,
                    (Some(0), None),
                    &CancellationToken::new()
                ),
                Err(AppError::Conflict(_))
            ));
            assert!(matches!(
                thumbnail(
                    &Tools::fixtures(),
                    uri,
                    128,
                    (None, Some(0)),
                    &CancellationToken::new()
                ),
                Err(AppError::Conflict(_))
            ));
            let thumb = thumbnail(
                &Tools::fixtures(),
                local::uri(&path).unwrap(),
                128,
                (Some(version.len()), local::modified_ms(&version)),
                &CancellationToken::new(),
            )
            .unwrap();
            assert_eq!(pictures::decode(&thumb).unwrap().height(), 2);
        }
    }
    #[test]
    #[ignore = "set TRUONGFILES_RAW_FIXTURES to an isolated CC0 fixture folder"]
    fn preview_real_cr3_including_window_request_and_byte_read() {
        let Some(root) = std::env::var_os("TRUONGFILES_RAW_FIXTURES") else {
            return;
        };
        let path = Path::new(&root).join("sample.cr3");
        let session = super::super::Previews::default();
        let tools = Tools::fixtures();
        let cloud = Cloud::new(tools.clone(), path.parent().unwrap());
        let mut times = Vec::new();
        for i in 0..25 {
            let key = ("primary".to_owned(), i);
            let start = std::time::Instant::now();
            let (id, cancel) = session.start(&key).unwrap();
            let content = open(&tools, &cloud, local::uri(&path).unwrap(), None, cancel).unwrap();
            let info = session.publish(&key, id.clone(), content).unwrap();
            assert!(info.raw);
            let asset = session.lookup("primary", &id).unwrap();
            let jpeg = asset.input.read(0, info.length).unwrap();
            times.push(start.elapsed().as_micros());
            assert!(jpeg.starts_with(&[0xff, 0xd8]));
            session.finish(&key, None);
        }
        let first = times[0];
        times.sort_unstable();
        println!(
            "RAW request: first {first} us / median {} us / p95 {} us / max {} us",
            times[12], times[23], times[24]
        );
    }
}
