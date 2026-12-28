//! Decode for the editor and text preview. Keep unchanged UTF-8 input in its
//! original allocation and normalize CRLF without allocating another file.
use super::{binary, check_size, Document, Encoding, Eol, ResultOf, Save};
use sha2::{Digest, Sha256};
use std::borrow::Cow;

fn unicode(bytes: Vec<u8>) -> ResultOf<(String, Encoding)> {
    let (text, encoding) = if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
        let (codec, encoding) = if bytes[0] == 0xff {
            (encoding_rs::UTF_16LE, Encoding::Utf16Le)
        } else {
            (encoding_rs::UTF_16BE, Encoding::Utf16Be)
        };
        let text = codec
            .decode_without_bom_handling_and_without_replacement(&bytes[2..])
            .ok_or_else(binary)?;
        (text.into_owned(), encoding)
    } else {
        let mut text = String::from_utf8(bytes).map_err(|_| binary())?;
        let encoding = if text.starts_with('\u{feff}') {
            text.drain(..3);
            Encoding::Utf8Bom
        } else {
            Encoding::Utf8
        };
        (text, encoding)
    };
    if text.contains('\0') {
        return Err(binary());
    }
    Ok((text, encoding))
}

fn lines(text: String) -> ResultOf<(String, Eol, bool)> {
    if !text.contains('\r') {
        return Ok((text, Eol::Lf, false));
    }
    let mut bytes = text.into_bytes();
    let (mut pairs, mut lf, mut cr) = (0usize, 0usize, 0usize);
    let mut last_cr = false;
    bytes.retain_mut(|byte| {
        let pair = last_cr && *byte == b'\n';
        last_cr = *byte == b'\r';
        if pair {
            pairs += 1;
            cr -= 1;
        } else if last_cr {
            cr += 1;
            *byte = b'\n';
        } else if *byte == b'\n' {
            lf += 1;
        }
        !pair
    });
    let eol = if pairs > 0 && pairs >= lf && pairs >= cr {
        Eol::Crlf
    } else if cr > lf {
        Eol::Cr
    } else {
        Eol::Lf
    };
    let mixed = [pairs, lf, cr].into_iter().filter(|v| *v > 0).count() > 1;
    Ok((String::from_utf8(bytes).map_err(|_| binary())?, eol, mixed))
}

pub(crate) fn preview_text(bytes: Vec<u8>) -> ResultOf<String> {
    let (text, _) = unicode(bytes)?;
    Ok(lines(text)?.0)
}

pub(super) fn decode(bytes: Vec<u8>) -> ResultOf<Document> {
    let size = bytes.len() as u64;
    let version = format!("{:x}", Sha256::digest(&bytes));
    let (text, encoding) = unicode(bytes)?;
    let (content, eol, mixed) = lines(text)?;
    Ok(Document {
        content,
        encoding,
        eol,
        mixed,
        size,
        version,
    })
}

impl Save {
    pub(super) fn encode(&self) -> ResultOf<Cow<'_, [u8]>> {
        let content = self.content.as_str();
        if content.contains('\0') {
            return Err(binary());
        }
        // CodeMirror sends LF. Normalize other callers once, including CR-only
        // files. The size limit applies to the actual bytes that will be saved.
        let lf = if content.contains('\r') {
            Cow::Owned(lines(content.to_owned())?.0)
        } else {
            Cow::Borrowed(content)
        };
        let pairs = if self.eol == Eol::Crlf {
            lf.matches('\n').count()
        } else {
            0
        };
        let size = match self.encoding {
            Encoding::Utf8 => lf.len() + pairs,
            Encoding::Utf8Bom => 3 + lf.len() + pairs,
            Encoding::Utf16Le | Encoding::Utf16Be => 2 + 2 * (lf.encode_utf16().count() + pairs),
        };
        check_size(size as u64, true)?;
        if self.encoding == Encoding::Utf8 && (self.eol == Eol::Lf || !lf.contains('\n')) {
            return Ok(match lf {
                Cow::Borrowed(s) => Cow::Borrowed(s.as_bytes()),
                Cow::Owned(s) => Cow::Owned(s.into_bytes()),
            });
        }
        let mut out = Vec::with_capacity(size);
        match self.encoding {
            Encoding::Utf8 | Encoding::Utf8Bom => {
                if self.encoding == Encoding::Utf8Bom {
                    out.extend_from_slice(b"\xef\xbb\xbf");
                }
                if self.eol == Eol::Lf {
                    out.extend_from_slice(lf.as_bytes());
                } else {
                    let ending: &[u8] = if self.eol == Eol::Crlf {
                        b"\r\n"
                    } else {
                        b"\r"
                    };
                    for line in lf.split_inclusive('\n') {
                        if let Some(body) = line.strip_suffix('\n') {
                            out.extend_from_slice(body.as_bytes());
                            out.extend_from_slice(ending);
                        } else {
                            out.extend_from_slice(line.as_bytes());
                        }
                    }
                }
            }
            Encoding::Utf16Le | Encoding::Utf16Be => {
                let little = self.encoding == Encoding::Utf16Le;
                let mut push = |unit: u16| {
                    let bytes = if little {
                        unit.to_le_bytes()
                    } else {
                        unit.to_be_bytes()
                    };
                    out.extend_from_slice(&bytes);
                };
                push(0xfeff);
                for unit in lf.encode_utf16() {
                    if unit == 10 && self.eol != Eol::Lf {
                        push(13);
                        if self.eol == Eol::Cr {
                            continue;
                        }
                    }
                    push(unit);
                }
            }
        }
        debug_assert_eq!(out.len(), size);
        Ok(Cow::Owned(out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_place_normalization_preserves_unicode_and_all_mixed_line_breaks() {
        for i in 0..512 {
            let mut source = String::from("東京🎨");
            for j in 0..5 {
                source.push_str(["\n", "\r", "\r\n", "ß"][(i >> (j * 2)) & 3]);
            }
            let normalized = source.replace("\r\n", "\n").replace('\r', "\n");
            let content = preview_text(source.as_bytes().to_vec()).unwrap();
            let doc = decode(source.into_bytes()).unwrap();
            assert_eq!(content, normalized);
            assert_eq!(doc.content, normalized);
        }
        assert_eq!(
            lines("x\r\ry\r".into()).unwrap(),
            ("x\n\ny\n".into(), Eol::Cr, false)
        );
        assert_eq!(
            lines("\r\n\r\n\n".into()).unwrap(),
            ("\n\n\n".into(), Eol::Crlf, true)
        );
    }

    #[test]
    fn utf8_lf_save_borrows_input_and_other_encodings_keep_exact_bytes() {
        let mut request = Save {
            uri: crate::vfs::VfsUri::Local {
                path: "/file".into(),
            },
            content: "📄\nx\n".into(),
            encoding: Encoding::Utf8,
            eol: Eol::Lf,
            version: None,
        };
        assert!(matches!(request.encode().unwrap(), Cow::Borrowed(_)));
        request.content = "📄\r\nx\r".into();
        for (eol, ending) in [(Eol::Lf, "\n"), (Eol::Cr, "\r"), (Eol::Crlf, "\r\n")] {
            request.eol = eol;
            let text = format!("📄{ending}x{ending}");
            for encoding in [
                Encoding::Utf8,
                Encoding::Utf8Bom,
                Encoding::Utf16Be,
                Encoding::Utf16Le,
            ] {
                request.encoding = encoding;
                let expected = match encoding {
                    Encoding::Utf8 => text.as_bytes().to_vec(),
                    Encoding::Utf8Bom => format!("\u{feff}{text}").into_bytes(),
                    Encoding::Utf16Be => format!("\u{feff}{text}")
                        .encode_utf16()
                        .flat_map(u16::to_be_bytes)
                        .collect(),
                    Encoding::Utf16Le => format!("\u{feff}{text}")
                        .encode_utf16()
                        .flat_map(u16::to_le_bytes)
                        .collect(),
                };
                assert_eq!(request.encode().unwrap().as_ref(), expected.as_slice());
            }
        }
    }
}
