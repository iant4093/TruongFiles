//! Still-image conversion and orientation-aware preview thumbnails.
use crate::{raw, Error, Result};
use image::{
    codecs::{
        avif::AvifEncoder,
        ico::{IcoEncoder, IcoFrame},
        jpeg::JpegEncoder,
    },
    imageops::{self, FilterType},
    DynamicImage, ExtendedColorType, GenericImageView, ImageDecoder, ImageEncoder, ImageFormat,
    ImageReader, Limits, RgbImage, RgbaImage,
};
use std::{
    io::{BufRead, Cursor, Seek, Write},
    path::Path,
};
pub const DECODE_LIMIT: u64 = 512 * 1024 * 1024;
const MAX_PIXELS: u64 = 100_000_000;

pub fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}
fn invalid(msg: &str) -> Error {
    Error::Invalid(msg.into())
}
fn pixels<R: BufRead + Seek>(mut reader: ImageReader<R>) -> Result<DynamicImage> {
    let mut limits = Limits::default();
    limits.max_image_width = Some(65535);
    limits.max_image_height = Some(65535);
    limits.max_alloc = Some(DECODE_LIMIT);
    reader.limits(limits);
    let mut decoder = reader.into_decoder()?;
    let (w, h) = decoder.dimensions();
    if w == 0
        || h == 0
        || u64::from(w) * u64::from(h) > MAX_PIXELS
        || decoder.total_bytes() > DECODE_LIMIT
    {
        return Err(invalid("This image is too large to process safely."));
    }
    let orientation = decoder.orientation()?;
    let mut frame = DynamicImage::from_decoder(decoder)?;
    frame.apply_orientation(orientation);
    Ok(frame)
}
pub fn decode(bytes: &[u8]) -> Result<DynamicImage> {
    pixels(ImageReader::new(Cursor::new(bytes)).with_guessed_format()?)
}
pub fn load(path: &Path) -> Result<DynamicImage> {
    if raw::supported(&extension(path)) {
        let preview = raw::extract(path, u32::MAX)
            .ok_or_else(|| invalid("No embedded RAW preview was found."))?;
        return decode(&preview.bytes);
    }
    pixels(ImageReader::open(path)?.with_guessed_format()?)
}

pub fn bounded(image: DynamicImage, edge: Option<u32>, fast: bool) -> Result<DynamicImage> {
    let Some(max) = edge else { return Ok(image) };
    if !(1..=32768).contains(&max) {
        return Err(invalid(
            "Maximum dimension must be between 1 and 32,768 pixels.",
        ));
    }
    if image.width().max(image.height()) <= max {
        return Ok(image);
    }
    Ok(if fast {
        image.thumbnail(max, max)
    } else {
        image.resize(max, max, FilterType::Lanczos3)
    })
}

fn on_white(image: DynamicImage) -> RgbImage {
    if !image.color().has_alpha() {
        return image.into_rgb8();
    }
    let src = image.into_rgba8();
    RgbImage::from_fn(src.width(), src.height(), |x, y| {
        let [r, g, b, a] = src.get_pixel(x, y).0;
        let blend = |v: u8| 255 - (((255 - v as u32) * u32::from(a) + 127) / 255) as u8;
        image::Rgb([blend(r), blend(g), blend(b)])
    })
}

pub fn jpeg(image: DynamicImage, quality: u8) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    JpegEncoder::new_with_quality(&mut bytes, quality).encode_image(&on_white(image))?;
    Ok(bytes)
}

pub fn encode<W: Write + Seek>(
    image: DynamicImage,
    output: &mut W,
    format: &str,
    quality: u8,
) -> Result<()> {
    if !(1..=100).contains(&quality) {
        return Err(invalid("Quality must be between 1 and 100."));
    }
    let (w, h) = image.dimensions();
    match format {
        "png" => image.write_to(output, ImageFormat::Png)?,
        "jpeg" | "jpg" => {
            JpegEncoder::new_with_quality(output, quality).encode_image(&on_white(image))?
        }
        "webp" => {
            if w > 16383 || h > 16383 {
                return Err(invalid(
                    "WebP supports edges up to 16,383 px. Choose a smaller maximum dimension.",
                ));
            }
            let data = image.into_rgba8();
            let buf = webp::Encoder::from_rgba(&data, w, h)
                .encode_simple(quality == 100, f32::from(quality))
                .map_err(|_| invalid("Couldn’t encode WebP."))?;
            output.write_all(&buf)?;
        }
        "tiff" | "tif" => image.write_to(output, ImageFormat::Tiff)?,
        "avif" => {
            let encoder =
                AvifEncoder::new_with_speed_quality(output, 7, quality).with_num_threads(Some(2));
            encoder.write_image(&image.into_rgba8(), w, h, ExtendedColorType::Rgba8)?;
        }
        "ico" => {
            let mut frames = Vec::new();
            for edge in [16, 24, 32, 48, 64, 128, 256] {
                let thumb = image.resize(edge, edge, FilterType::Lanczos3).into_rgba8();
                let mut square = RgbaImage::new(edge, edge);
                imageops::overlay(
                    &mut square,
                    &thumb,
                    ((edge - thumb.width()) / 2).into(),
                    ((edge - thumb.height()) / 2).into(),
                );
                frames.push(IcoFrame::as_png(
                    &square,
                    edge,
                    edge,
                    ExtendedColorType::Rgba8,
                )?);
            }
            IcoEncoder::new(output).encode_images(&frames)?;
        }
        _ => return Err(invalid("Choose a supported image format.")),
    }
    Ok(())
}

pub fn convert<W: Write + Seek>(
    path: &Path,
    output: &mut W,
    format: &str,
    quality: u8,
    edge: Option<u32>,
) -> Result<()> {
    let image = bounded(load(path)?, edge, false)?;
    encode(image, output, format, quality)
}

pub fn thumbnail(path: &Path, edge: u32) -> Result<Vec<u8>> {
    thumbnail_checked(path, edge, || false)
}

pub fn thumbnail_checked(
    path: &Path,
    edge: u32,
    mut cancelled: impl FnMut() -> bool,
) -> Result<Vec<u8>> {
    let mut check = || {
        if cancelled() {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    };
    check()?;
    let frame = if raw::supported(&extension(path)) {
        let p = raw::extract(path, edge).ok_or_else(|| invalid("Missing embedded preview."))?;
        check()?;
        decode(&p.bytes)?
    } else {
        load(path)?
    };
    check()?;
    let thumb = bounded(frame, Some(edge), true)?;
    check()?;
    let mut output = Cursor::new(Vec::new());
    encode(thumb, &mut output, "webp", 82)?;
    Ok(output.into_inner())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scrolled_past_tiles_stop_between_decode_resize_and_encode() {
        let root = tempfile::tempdir().unwrap();
        let input = root.path().join("source.png");
        RgbaImage::new(128, 64).save(&input).unwrap();
        for stop in 1..=3 {
            let mut steps = 0;
            let result = thumbnail_checked(&input, 80, || {
                steps += 1;
                steps == stop
            });
            assert!(matches!(result, Err(Error::Cancelled)));
            assert_eq!(steps, stop);
        }
    }
    #[test]
    fn png_webp_jpeg_ico_and_tiff_roundtrip() {
        let root = tempfile::tempdir().unwrap();
        let input = root.path().join("source.png");
        let mut src = RgbaImage::new(128, 64);
        for (x, y, p) in src.enumerate_pixels_mut() {
            *p = image::Rgba([x as u8, y as u8, 33, if x < 32 { 0 } else { 255 }]);
        }
        src.save(&input).unwrap();
        for format in ["webp", "jpeg", "tiff", "ico", "png", "avif"] {
            let mut bytes = Cursor::new(vec![]);
            convert(&input, &mut bytes, format, 88, Some(64)).unwrap();
            let result = bytes.into_inner();
            if format == "avif" {
                assert!(result.windows(4).any(|s| s == b"avif"));
                continue;
            }
            let output = decode(&result).unwrap();
            if format == "ico" {
                assert_eq!(output.dimensions(), (256, 256));
                continue;
            }
            assert_eq!(output.dimensions(), (64, 32));
            if format == "jpeg" {
                assert!(output.to_rgb8().get_pixel(0, 0).0.iter().all(|v| *v > 240));
            } else {
                assert_eq!(output.to_rgba8().get_pixel(0, 0)[3], 0);
            }
        }
        assert_eq!(
            decode(&thumbnail(&input, 96).unwrap())
                .unwrap()
                .dimensions(),
            (96, 48)
        );
    }
    #[test]
    fn rejects_out_of_range_options_and_truncated_data() {
        assert!(decode(b"GIF89a\xff\xff\xff\xff").is_err());
        assert!(bounded(DynamicImage::new_rgb8(1, 1), Some(0), true).is_err());
        assert!(encode(
            DynamicImage::new_rgb8(1, 1),
            &mut Cursor::new(Vec::new()),
            "webp",
            0
        )
        .is_err());
    }
}
