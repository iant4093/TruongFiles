//! Local PDF output. Text uses embedded TrueType fonts and a ToUnicode map
//! for selection and search. Every selected image gets an orientation-aware page.
use crate::{documents, pictures, Error, Result};
use pdf_writer::{
    types::{CidFontType, FontFlags, SystemInfo, UnicodeCmap},
    Content, Filter, Finish, Name, Pdf, Rect, Ref, Str,
};
use skrifa::{
    charmap::Charmap,
    metrics::{GlyphMetrics, Metrics},
    prelude::{FontRef, GlyphId, LocationRef, MetadataProvider, Size},
};
use std::{
    collections::BTreeMap,
    io::Write,
    path::{Path, PathBuf},
};

fn missing_glyph(ch: char) -> Error {
    Error::Invalid(format!(
        "The bundled PDF font lacks the character U+{:04X}. Export to HTML to keep all characters.",
        ch as u32
    ))
}

fn invalid(s: &str) -> Error {
    Error::Invalid(s.into())
}
fn deflate(bytes: &[u8]) -> Result<Vec<u8>> {
    let mut w = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    w.write_all(bytes)?;
    Ok(w.finish()?)
}
const WIDTH: f32 = 595.28;
const HEIGHT: f32 = 841.89;
const MARGIN: f32 = 52.;
const MAX_PAGES: usize = 4096;
struct Book {
    pdf: Pdf,
    tree: Ref,
    pages: Vec<Ref>,
}
impl Book {
    fn new() -> Self {
        let mut pdf = Pdf::new();
        let tree = Ref::new(2);
        pdf.catalog(Ref::new(1)).pages(tree);
        Self {
            pdf,
            tree,
            pages: vec![],
        }
    }
    fn next_id(&self) -> Ref {
        Ref::new(30 + self.pages.len() as i32 * 3)
    }
    fn page(&mut self, content: Content, image: Option<Ref>, landscape: bool) -> Result<()> {
        if self.pages.len() >= MAX_PAGES {
            return Err(invalid("This document has too many pages."));
        }
        let id = self.next_id();
        let stream = Ref::new(id.get() + 1);
        let (w, h) = if landscape {
            (HEIGHT, WIDTH)
        } else {
            (WIDTH, HEIGHT)
        };
        let mut page = self.pdf.page(id);
        page.parent(self.tree)
            .media_box(Rect::new(0., 0., w, h))
            .contents(stream);
        if let Some(image) = image {
            page.resources().x_objects().pair(Name(b"Photo"), image);
        } else {
            let mut resources = page.resources();
            resources
                .fonts()
                .pair(Name(b"F1"), Ref::new(10))
                .pair(Name(b"F2"), Ref::new(15));
        }
        page.finish();
        let data = deflate(&content.finish())?;
        self.pdf.stream(stream, &data).filter(Filter::FlateDecode);
        self.pages.push(id);
        Ok(())
    }
    fn finish(mut self) -> Vec<u8> {
        self.pdf
            .pages(self.tree)
            .kids(self.pages.iter().copied())
            .count(self.pages.len() as i32);
        self.pdf.finish()
    }
}

struct Font<'a> {
    chars: Charmap<'a>,
    ascii: [GlyphId; 128],
    advances: GlyphMetrics<'a>,
    metrics: Metrics,
    source: &'a [u8],
    map: BTreeMap<u16, char>,
    scale: f32,
    bold: bool,
}
fn system_info() -> SystemInfo<'static> {
    SystemInfo {
        registry: Str(b"Adobe"),
        ordering: Str(b"Identity"),
        supplement: 0,
    }
}
impl<'a> Font<'a> {
    fn new(source: &'a [u8], bold: bool) -> Result<Self> {
        let face = FontRef::new(source).map_err(|_| invalid("Invalid document font."))?;
        let size = Size::unscaled();
        let location = LocationRef::default();
        let metrics = face.metrics(size, location);
        if !(16..=16384).contains(&metrics.units_per_em) {
            return Err(invalid("Invalid document font."));
        }
        let scale = 1000. / f32::from(metrics.units_per_em);
        let chars = face.charmap();
        if !chars.has_map() || metrics.glyph_count == 0 {
            return Err(invalid("Invalid document font."));
        }
        // Layout and encoding both look up every character. Cache common IDs
        // once per font and use its Unicode map for everything else.
        let ascii = std::array::from_fn(|code| chars.map(code as u32).unwrap_or(GlyphId::NOTDEF));
        Ok(Self {
            chars,
            ascii,
            advances: face.glyph_metrics(size, location),
            metrics,
            source,
            map: BTreeMap::new(),
            scale,
            bold,
        })
    }
    fn glyph(&self, ch: char) -> Result<u16> {
        let id = if ch.is_ascii() {
            self.ascii[ch as usize]
        } else {
            self.chars.map(ch).unwrap_or(GlyphId::NOTDEF)
        };
        if id == GlyphId::NOTDEF || id.to_u32() >= self.metrics.glyph_count {
            return Err(missing_glyph(ch));
        }
        u16::try_from(id.to_u32()).map_err(|_| missing_glyph(ch))
    }
    fn width(&self, id: u16) -> f32 {
        self.advances
            .advance_width(GlyphId::new(u32::from(id)))
            .unwrap_or(0.)
            * self.scale
    }
    fn refname(&self) -> Name<'static> {
        if self.bold {
            Name(b"F2")
        } else {
            Name(b"F1")
        }
    }
    fn write_lines(
        &mut self,
        text: &str,
        size: f32,
        limit: f32,
        cancel: &impl Fn() -> bool,
        mut write: impl FnMut(&[u8]) -> Result<()>,
    ) -> Result<()> {
        // Only keep the current line and reuse both buffers across the block.
        let mut line = String::new();
        let mut encoded = Vec::new();
        let mut flush = |font: &mut Self, line: &mut String| -> Result<()> {
            if cancel() {
                return Err(Error::Cancelled);
            }
            encoded.clear();
            for ch in line.trim_end().chars() {
                let id = font.glyph(ch)?;
                font.map.entry(id).or_insert(ch);
                encoded.extend(id.to_be_bytes());
            }
            line.clear();
            write(&encoded)
        };
        for source in text.lines() {
            let expanded;
            let text = if source.contains('\t') {
                expanded = source.replace('\t', "    ");
                &expanded
            } else {
                source
            };
            let mut width = 0.;
            for word in text.split_inclusive(' ') {
                let mut advance = 0.;
                for (i, ch) in word.chars().enumerate() {
                    if i != 0 && i.is_multiple_of(4096) && cancel() {
                        return Err(Error::Cancelled);
                    }
                    advance += self.width(self.glyph(ch)?) * size / 1000.;
                    // Once a word is too long we lay it out character by character.
                    if advance > limit {
                        break;
                    }
                }
                if !line.is_empty() && width + advance > limit {
                    flush(self, &mut line)?;
                    width = 0.;
                }
                if advance <= limit {
                    line.push_str(word);
                    width += advance;
                } else {
                    for ch in word.chars() {
                        let w = self.width(self.glyph(ch)?) * size / 1000.;
                        if width + w > limit && !line.is_empty() {
                            flush(self, &mut line)?;
                            width = 0.;
                        }
                        line.push(ch);
                        width += w;
                    }
                }
            }
            flush(self, &mut line)?;
        }
        Ok(())
    }
    fn embed(&self, pdf: &mut Pdf) -> Result<()> {
        let n = if self.bold { 15 } else { 10 };
        let name = if self.bold {
            Name(b"NotoSans-Bold")
        } else {
            Name(b"NotoSans-Regular")
        };
        let cid = Ref::new(n + 1);
        let descriptor = Ref::new(n + 2);
        let fontfile = Ref::new(n + 3);
        let unicode = Ref::new(n + 4);
        pdf.type0_font(Ref::new(n))
            .base_font(name)
            .encoding_predefined(Name(b"Identity-H"))
            .descendant_font(cid)
            .to_unicode(unicode);
        let mut font = pdf.cid_font(cid);
        font.subtype(CidFontType::Type2)
            .base_font(name)
            .system_info(system_info())
            .font_descriptor(descriptor)
            .cid_to_gid_map_predefined(Name(b"Identity"));
        let mut widths = font.widths();
        let mut cmap = UnicodeCmap::<u16>::new(Name(b"TruongFiles-Unicode"), system_info());
        for (&glyph, &ch) in &self.map {
            widths.consecutive(glyph, [self.width(glyph)]);
            cmap.pair(glyph, ch);
        }
        widths.finish();
        font.finish();
        let rect = self
            .metrics
            .bounds
            .ok_or_else(|| invalid("Invalid document font."))?;
        let scale = |x: f32| x * self.scale;
        pdf.font_descriptor(descriptor)
            .name(name)
            .flags(FontFlags::NON_SYMBOLIC)
            .bbox(Rect::new(
                scale(rect.x_min),
                scale(rect.y_min),
                scale(rect.x_max),
                scale(rect.y_max),
            ))
            .ascent(scale(self.metrics.ascent))
            .descent(scale(self.metrics.descent))
            .cap_height(scale(
                self.metrics.cap_height.unwrap_or(self.metrics.ascent),
            ))
            .italic_angle(0.)
            .stem_v(if self.bold { 140. } else { 80. })
            .font_file2(fontfile);
        let bytes = deflate(self.source)?;
        pdf.stream(fontfile, &bytes)
            .filter(Filter::FlateDecode)
            .pair(Name(b"Length1"), self.source.len() as i32);
        pdf.stream(unicode, &cmap.finish());
        Ok(())
    }
}
pub fn markdown(text: &str, fonts: &Path, cancel: impl Fn() -> bool) -> Result<Vec<u8>> {
    if cancel() {
        return Err(Error::Cancelled);
    }
    let regular = std::fs::read(fonts.join("NotoSans-Regular.ttf"))?;
    let bold = std::fs::read(fonts.join("NotoSans-Bold.ttf"))?;
    let mut normal = Font::new(&regular, false)?;
    let mut heading = Font::new(&bold, true)?;
    let mut pdf = Book::new();
    let mut page = Content::new();
    let mut y = HEIGHT - MARGIN;
    documents::for_each_block(text, |block| {
        if cancel() {
            return Err(Error::Cancelled);
        }
        let font = if block.bold {
            &mut heading
        } else {
            &mut normal
        };
        let left = MARGIN + block.indent;
        let height = block.size * 1.48;
        let name = font.refname();
        let mut first = true;
        y -= block.space;
        font.write_lines(
            &block.text,
            block.size,
            WIDTH - MARGIN - left - 8.,
            &cancel,
            |bytes| {
                if y - height - (if block.bold && first { 20. } else { 0. }) < MARGIN {
                    pdf.page(std::mem::replace(&mut page, Content::new()), None, false)?;
                    y = HEIGHT - MARGIN;
                }
                y -= height;
                if block.code {
                    page.set_fill_rgb(0.94, 0.95, 0.97)
                        .rect(left - 3., y - 3., WIDTH - MARGIN - left + 3., height + 0.3)
                        .fill_nonzero();
                }
                first = false;
                page.set_fill_rgb(0.11, 0.15, 0.21)
                    .begin_text()
                    .set_font(name, block.size)
                    .set_text_matrix([1., 0., 0., 1., left, y])
                    .show(Str(bytes))
                    .end_text();
                Ok(())
            },
        )
    })?;
    if cancel() {
        return Err(Error::Cancelled);
    }
    pdf.page(page, None, false)?;
    normal.embed(&mut pdf.pdf)?;
    heading.embed(&mut pdf.pdf)?;
    Ok(pdf.finish())
}

pub fn photos(
    files: &[PathBuf],
    quality: u8,
    edge: Option<u32>,
    mut checkpoint: impl FnMut(usize) -> Result<()>,
) -> Result<Vec<u8>> {
    if files.is_empty() || files.len() > MAX_PAGES {
        return Err(invalid("Select between 1 and 4,096 images."));
    }
    let mut book = Book::new();
    let mut total = 0usize;
    for (idx, file) in files.iter().enumerate() {
        checkpoint(idx)?;
        let photo = pictures::bounded(pictures::load(file)?, edge, false)?;
        let (w, h) = (photo.width(), photo.height());
        let bytes = pictures::jpeg(photo, quality)?;
        total = total.saturating_add(bytes.len());
        if total > 384 * 1024 * 1024 {
            return Err(invalid(
                "This PDF would exceed 384 MiB. Reduce image size or select fewer files.",
            ));
        }
        let image_id = Ref::new(book.next_id().get() + 2);
        let mut image = book.pdf.image_xobject(image_id, &bytes);
        image.filter(Filter::DctDecode);
        image.width(w as i32).height(h as i32).bits_per_component(8);
        image.color_space().device_rgb();
        image.finish();
        let (width, height) = if w > h {
            (HEIGHT, WIDTH)
        } else {
            (WIDTH, HEIGHT)
        };
        let scale = ((width - 48.) / (w as f32)).min((height - 48.) / (h as f32));
        let (dw, dh) = (w as f32 * scale, h as f32 * scale);
        let mut content = Content::new();
        content
            .save_state()
            .transform([dw, 0., 0., dh, (width - dw) / 2., (height - dh) / 2.])
            .x_object(Name(b"Photo"))
            .restore_state();
        book.page(content, Some(image_id), w > h)?;
    }
    checkpoint(files.len())?;
    Ok(book.finish())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn combines_portrait_and_landscape_in_selection_order() {
        let tmp = tempfile::tempdir().unwrap();
        let files = [
            tmp.path().join("portrait.png"),
            tmp.path().join("landscape.png"),
        ];
        image::RgbImage::new(4, 8).save(&files[0]).unwrap();
        image::RgbImage::new(14, 6).save(&files[1]).unwrap();
        let mut seen = vec![];
        let bytes = photos(&files, 90, None, |n| {
            seen.push(n);
            Ok(())
        })
        .unwrap();
        let pdf = String::from_utf8_lossy(&bytes);
        assert!(pdf.starts_with("%PDF-") && pdf.trim_end().ends_with("%%EOF"));
        assert_eq!(pdf.matches("/Subtype /Image").count(), 2);
        assert!(pdf.contains("/Count 2"));
        assert_eq!(seen, [0, 1, 2]);
        assert!(matches!(
            photos(&files, 80, None, |_| Err(Error::Cancelled)),
            Err(Error::Cancelled)
        ));
    }
    #[test]
    fn cancelled_markdown_skips_font_io_and_invalid_fonts_return_an_error() {
        let empty = tempfile::tempdir().unwrap();
        assert!(matches!(
            markdown("A note", empty.path(), || true),
            Err(Error::Cancelled)
        ));
        assert!(matches!(Font::new(&[0; 64], false), Err(Error::Invalid(_))));
    }

    #[test]
    #[ignore = "requires staged fonts"]
    fn unicode_markdown_wraps_and_paginates() {
        let fonts = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src-tauri/binaries/fonts");
        for name in ["Regular", "Bold"] {
            let bytes = std::fs::read(fonts.join(format!("NotoSans-{name}.ttf"))).unwrap();
            let mut font = Font::new(&bytes, name == "Bold").unwrap();
            assert!(font.glyph('Đ').is_ok() && font.glyph('ẵ').is_ok());
            assert!(matches!(font.glyph('\u{ffff}'), Err(Error::Invalid(_))));
            let mut lines = 0;
            let result = font.write_lines(&"a".repeat(80_000), 12., 200., &|| false, |_| {
                lines += 1;
                if lines == 3 {
                    return Err(Error::Cancelled);
                }
                Ok(())
            });
            assert!(matches!(result, Err(Error::Cancelled)));
            assert_eq!(lines, 3);
        }
        let checks = std::cell::Cell::new(0);
        let result = markdown(&"ĐàNẵng".repeat(15_000), &fonts, || {
            checks.set(checks.get() + 1);
            checks.get() == 5
        });
        assert!(matches!(result, Err(Error::Cancelled)));
        assert_eq!(checks.get(), 5);

        let doc = format!(
            "# Chào Trương\n\n{}",
            "Longer paragraph with an accented letter.\n\n".repeat(200)
        );
        let bytes = markdown(&doc, &fonts, || false).unwrap();
        let pdf = String::from_utf8_lossy(&bytes);
        assert!(pdf.contains("/ToUnicode") && pdf.contains("/FontFile2"));
        assert!(pdf.matches("/Type /Page\n").count() > 3);
        if let Some(output) = std::env::var_os("TRUONGFILES_PDF_FIXTURE") {
            std::fs::write(output, bytes).unwrap();
        }
    }
}
