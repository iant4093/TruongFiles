//! Markdown is treated as untrusted content. Embedded HTML is displayed
//! literally. Export never dereferences an image, script or stylesheet.
use crate::{Error, Result};
use pulldown_cmark::{html, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use std::{fs::File, io::Read, path::Path};
pub fn read(path: &Path) -> Result<String> {
    const LIMIT: u64 = 8 * 1024 * 1024;
    let mut text = String::new();
    File::open(path)?
        .take(LIMIT + 1)
        .read_to_string(&mut text)?;
    if text.len() as u64 > LIMIT {
        return Err(Error::Invalid("Choose a Markdown file up to 8 MiB.".into()));
    }
    Ok(text.trim_start_matches('\u{feff}').to_owned())
}
fn parser(source: &str) -> Parser<'_> {
    Parser::new_ext(
        source,
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS,
    )
}
pub fn html(source: &str) -> String {
    let mut result = String::from(
        r#"<!doctype html>
<html lang="en"><head><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>Document</title>
<style>
body{font:17px/1.65 system-ui,sans-serif;max-width:48rem;padding:5vw;margin:auto;color:#222630;background:white;overflow-wrap:anywhere}
h1,h2,h3{line-height:1.22;letter-spacing:-.025em}h2{margin-top:1.6em}a{color:#285aa7}
blockquote{margin:1.5em 0;border-left:3px solid #9ab2cd;padding-left:1em;color:#435469}
code,pre{background:#eef2f7;border-radius:5px}pre{padding:1em;white-space:pre-wrap}table{border-collapse:collapse}
th,td{border:1px solid #c5cbd2;padding:.4em .65em}th{background:#eef2f7}
@media print{body{font-size:11pt;padding:0}pre,table,blockquote{break-inside:avoid}}
</style></head><body>
"#,
    );
    let mut link_allowed = false;
    let events = parser(source).filter_map(|event| match event {
        Event::Html(raw) | Event::InlineHtml(raw) => Some(Event::Text(raw)),
        Event::Start(Tag::Image { .. }) | Event::End(TagEnd::Image) => None,
        Event::Start(Tag::Link { ref dest_url, .. }) => {
            link_allowed = ["https://", "http://", "mailto:", "#"]
                .iter()
                .any(|s| dest_url.starts_with(s))
                && !dest_url.chars().any(char::is_control);
            link_allowed.then_some(event)
        }
        Event::End(TagEnd::Link) => link_allowed.then_some(event),
        _ => Some(event),
    });
    html::push_html(&mut result, events);
    result.push_str("</body></html>\n");
    result
}

#[derive(Debug)]
pub(super) struct Block {
    pub text: String,
    pub size: f32,
    pub bold: bool,
    pub indent: f32,
    pub code: bool,
    pub space: f32,
}
#[derive(Default)]
struct Flow {
    text: String,
    heading: Option<HeadingLevel>,
    quote: usize,
    lists: Vec<Option<u64>>,
    code: bool,
    table_head: bool,
}
impl Flow {
    fn flush(&mut self, emit: &mut impl FnMut(Block) -> Result<()>) -> Result<()> {
        let text = std::mem::take(&mut self.text);
        if text.trim().is_empty() {
            return Ok(());
        }
        let size = match self.heading {
            Some(HeadingLevel::H1) => 24.0,
            Some(HeadingLevel::H2) => 19.0,
            Some(HeadingLevel::H3) => 15.0,
            Some(_) => 12.0,
            None if self.code => 9.5,
            None => 11.0,
        };
        let indent = (self.quote + self.lists.len()).min(8) as f32 * 13.0;
        emit(Block {
            text,
            size,
            bold: self.heading.is_some() || self.table_head,
            indent,
            code: self.code,
            space: if self.heading.is_some() {
                13.0
            } else if self.lists.is_empty() {
                7.0
            } else {
                3.0
            },
        })
    }
}

/// Deliver blocks as the parser finishes them. This keeps long exports responsive
/// to cancellation without retaining every paragraph until layout begins.
pub(super) fn for_each_block(
    source: &str,
    mut emit: impl FnMut(Block) -> Result<()>,
) -> Result<()> {
    let mut flow = Flow::default();
    for event in parser(source) {
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                flow.flush(&mut emit)?;
                flow.heading = Some(level)
            }
            Event::End(TagEnd::Heading(_)) => {
                flow.flush(&mut emit)?;
                flow.heading = None
            }
            Event::Start(Tag::CodeBlock(_)) => {
                flow.flush(&mut emit)?;
                flow.code = true;
            }
            Event::End(TagEnd::CodeBlock) => {
                flow.flush(&mut emit)?;
                flow.code = false;
            }
            Event::Start(Tag::BlockQuote(_)) => {
                flow.flush(&mut emit)?;
                flow.quote += 1;
            }
            Event::End(TagEnd::BlockQuote(_)) => {
                flow.flush(&mut emit)?;
                flow.quote = flow.quote.saturating_sub(1);
            }
            Event::Start(Tag::List(n)) => {
                flow.flush(&mut emit)?;
                flow.lists.push(n);
            }
            Event::End(TagEnd::List(_)) => {
                flow.flush(&mut emit)?;
                flow.lists.pop();
            }
            Event::Start(Tag::Item) => {
                flow.flush(&mut emit)?;
                if let Some(Some(n)) = flow.lists.last_mut() {
                    flow.text.push_str(&format!("{n}. "));
                    *n += 1;
                } else {
                    flow.text.push_str("• ")
                }
            }
            Event::Start(Tag::TableHead) => {
                flow.flush(&mut emit)?;
                flow.table_head = true;
            }
            Event::End(TagEnd::TableHead) => {
                flow.flush(&mut emit)?;
                flow.table_head = false;
            }
            Event::End(TagEnd::TableCell) => flow.text.push_str("     "),
            Event::End(TagEnd::TableRow | TagEnd::Paragraph | TagEnd::Item | TagEnd::HtmlBlock) => {
                flow.flush(&mut emit)?
            }
            Event::Text(s) | Event::Code(s) | Event::Html(s) | Event::InlineHtml(s) => {
                flow.text.push_str(&s)
            }
            Event::SoftBreak => flow.text.push(' '),
            Event::HardBreak => flow.text.push('\n'),
            Event::TaskListMarker(done) => flow.text.push_str(if done { "[x] " } else { "[ ] " }),
            Event::Rule => {
                flow.flush(&mut emit)?;
                flow.text.push_str("———");
                flow.flush(&mut emit)?;
            }
            _ => {}
        }
    }
    flow.flush(&mut emit)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn emits_blocks_in_order_and_stops_on_the_first_render_error() {
        let source = "# Title\n\nBody\n\n---\n\n> Quoted\n\n1. First\n2. Last";
        let mut blocks = Vec::new();
        for_each_block(source, |b| {
            blocks.push(b.text);
            Ok(())
        })
        .unwrap();
        assert_eq!(
            blocks,
            ["Title", "Body", "———", "Quoted", "1. First", "2. Last"]
        );

        let mut seen = 0;
        let result = for_each_block(source, |_| {
            seen += 1;
            if seen == 2 {
                return Err(Error::Cancelled);
            }
            Ok(())
        });
        assert!(matches!(result, Err(Error::Cancelled)));
        assert_eq!(seen, 2);
    }

    #[test]
    fn html_never_preserves_active_markup_or_loads_external_images() {
        let result=html("# Heading\n\n<script>danger()</script>\n\n![alt](https://example.invalid/img)\n\n[x](javascript:alert) [ok](https://example.com)");
        assert!(result.contains("<h1>Heading</h1>"));
        assert!(
            !result.contains("<script")
                && !result.contains("<img")
                && !result.contains("javascript:")
        );
        assert!(result.contains("https://example.com"));
        assert!(result.contains("default-src 'none'"));
    }
}
