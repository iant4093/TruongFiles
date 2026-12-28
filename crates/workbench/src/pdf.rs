//! Local PDF output. Text uses embedded TrueType fonts and a ToUnicode map
//! for selection and search. Every selected image gets an orientation-aware page.
use crate::{documents, pictures, Error, Result};
use pdf_writer::{
    types::{CidFontType, FontFlags, SystemInfo, UnicodeCmap},
    Content, Filter, Finish, Name, Pdf, Rect, Ref, Str,
};
use std::{
    collections::BTreeMap,
    io::Write,
    path::{Path, PathBuf},
};
use ttf_parser::{Face, GlyphId};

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
    face: Face<'a>,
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
        let face = Face::parse(source, 0).map_err(|_| invalid("Invalid document font."))?;
        let scale = 1000. / f32::from(face.units_per_em());
        Ok(Self {
            face,
            source,
            map: BTreeMap::new(),
            scale,
            bold,
        })
    }
    fn glyph(&self, ch: char) -> Result<GlyphId> {
        self.face.glyph_index(ch).ok_or_else(||Error::Invalid(format!("The bundled PDF font lacks the character U+{:04X}. Export to HTML to keep all characters.",ch as u32)))
    }
    fn width(&self, id: GlyphId) -> f32 {
        f32::from(self.face.glyph_hor_advance(id).unwrap_or(0)) * self.scale
    }
    fn refname(&self) -> Name<'static> {
        if self.bold {
            Name(b"F2")
        } else {
            Name(b"F1")
        }
    }
    fn line(&mut self, text: &str) -> Result<Vec<u8>> {
        let mut out = Vec::with_capacity(text.len() * 2);
        for ch in text.chars() {
            let id = self.glyph(ch)?.0;
            self.map.entry(id).or_insert(ch);
            out.extend(id.to_be_bytes());
        }
        Ok(out)
    }
    fn wrap(&self, text: &str, size: f32, limit: f32) -> Result<Vec<String>> {
        let mut lines = Vec::new();
        for source in text.lines() {
            let clean = source.replace('\t', "    ");
            let mut line = String::new();
            let mut width = 0.;
            for word in clean.split_inclusive(' ') {
                let mut advance = 0.;
                for c in word.chars() {
                    advance += self.width(self.glyph(c)?) * size / 1000.;
                }
                if !line.is_empty() && width + advance > limit {
                    lines.push(std::mem::take(&mut line));
                    width = 0.;
                }
                if advance <= limit {
                    line.push_str(word);
                    width += advance;
                } else {
                    for c in word.chars() {
                        let w = self.width(self.glyph(c)?) * size / 1000.;
                        if width + w > limit && !line.is_empty() {
                            lines.push(std::mem::take(&mut line));
                            width = 0.;
                        }
                        line.push(c);
                        width += w;
                    }
                }
            }
            lines.push(line);
        }
        Ok(lines)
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
            widths.consecutive(glyph, [self.width(GlyphId(glyph))]);
            cmap.pair(glyph, ch);
        }
        widths.finish();
        font.finish();
        let rect = self.face.global_bounding_box();
        let scale = |x: i16| f32::from(x) * self.scale;
        pdf.font_descriptor(descriptor)
            .name(name)
            .flags(FontFlags::NON_SYMBOLIC)
            .bbox(Rect::new(
                scale(rect.x_min),
                scale(rect.y_min),
                scale(rect.x_max),
                scale(rect.y_max),
            ))
            .ascent(scale(self.face.ascender()))
            .descent(scale(self.face.descender()))
            .cap_height(scale(
                self.face.capital_height().unwrap_or(self.face.ascender()),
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
    let regular = std::fs::read(fonts.join("NotoSans-Regular.ttf"))?;
    let bold = std::fs::read(fonts.join("NotoSans-Bold.ttf"))?;
    let mut normal = Font::new(&regular, false)?;
    let mut heading = Font::new(&bold, true)?;
    let mut pdf = Book::new();
    let mut page = Content::new();
    let mut y = HEIGHT - MARGIN;
    for block in documents::blocks(text) {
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
        let lines = font.wrap(&block.text, block.size, WIDTH - MARGIN - left - 8.)?;
        y -= block.space;
        for (i, line) in lines.into_iter().enumerate() {
            if y - height - (if block.bold && i == 0 { 20. } else { 0. }) < MARGIN {
                pdf.page(page, None, false)?;
                page = Content::new();
                y = HEIGHT - MARGIN;
            }
            y -= height;
            if block.code {
                page.set_fill_rgb(0.94, 0.95, 0.97)
                    .rect(left - 3., y - 3., WIDTH - MARGIN - left + 3., height + 0.3)
                    .fill_nonzero();
            }
            let bytes = font.line(line.trim_end())?;
            page.set_fill_rgb(0.11, 0.15, 0.21)
                .begin_text()
                .set_font(font.refname(), block.size)
                .set_text_matrix([1., 0., 0., 1., left, y])
                .show(Str(&bytes))
                .end_text();
        }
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
    #[ignore = "requires staged fonts"]
    fn unicode_markdown_wraps_and_paginates() {
        let fonts = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src-tauri/binaries/fonts");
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
