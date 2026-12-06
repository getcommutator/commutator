//! Markdown for native views (a pull request's description and comments):
//! the shared parser's tree flattened into blocks, each a paragraph with its
//! indent, marker and styled runs, a code block with its syntax colours, a
//! table's cells or an image. The platforms only paint it.

use commutator_markdown::{Block, InlineRun};

use super::pull_request_detail::PullRequestDiffSpan;

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum MarkdownBlockKind {
    Paragraph,
    Heading { level: u8 },
    /// A fenced or indented block: its runs are the code, one run, coloured
    /// by `spans`.
    Code,
    Rule,
    /// `rows` holds the cells, the header row first.
    Table,
    /// An image on its own (markdown or an HTML `<img>`).
    Image { url: String, alt: String },
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MarkdownRun {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub strike: bool,
    pub link: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MarkdownBlock {
    pub kind: MarkdownBlockKind,
    /// List nesting: 0 outside lists.
    pub depth: u32,
    /// Block quote nesting.
    pub quote: u32,
    /// A list item's first block: the chat's `•`/`◦`/`▪` by depth, or `1.`
    /// (none for a task: `task`).
    pub marker: Option<String>,
    /// A task item's first block: whether it's checked (drawn as a box).
    pub task: Option<bool>,
    pub runs: Vec<MarkdownRun>,
    /// A code block's syntax colours over its text (UTF-16 offsets).
    pub spans: Vec<PullRequestDiffSpan>,
    /// A table's rows of cells.
    pub rows: Vec<Vec<Vec<MarkdownRun>>>,
}

/// The chat's markdown rhythm (points at text scale 1), so native markdown
/// reads as the transcript does.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct MarkdownTypeScale {
    pub body: f32,
    pub body_line: f32,
    /// Heading sizes and line heights, levels 1–4 (deeper ones as 4); semibold.
    pub headings: Vec<f32>,
    pub heading_lines: Vec<f32>,
    pub code: f32,
    pub code_line: f32,
    pub inline_code: f32,
    pub para_gap: f32,
    pub item_gap: f32,
    pub quote_indent: f32,
    pub code_pad_x: f32,
    pub code_radius: f32,
    pub cell_pad_x: f32,
    pub cell_pad_y: f32,
}

#[uniffi::export]
pub fn markdown_type_scale() -> MarkdownTypeScale {
    use crate::layout::geom;
    let t = crate::layout::style::TYPE;
    MarkdownTypeScale {
        body: t.body.0,
        body_line: t.body.1,
        headings: t.h.iter().map(|h| h.0).collect(),
        heading_lines: t.h.iter().map(|h| h.1).collect(),
        code: t.code.0,
        code_line: t.code.1,
        inline_code: t.inline_code,
        para_gap: geom::PARA_GAP,
        item_gap: geom::ITEM_GAP,
        quote_indent: geom::QUOTE_INDENT,
        code_pad_x: geom::CODE_PAD_X,
        code_radius: geom::CODE_RADIUS,
        cell_pad_x: geom::CELL_PAD_X,
        cell_pad_y: geom::CELL_PAD_Y,
    }
}

/// `source` as blocks, GitHub comment style (a newline inside a paragraph
/// breaks the line); HTML comments (PR templates' hints) dropped.
// ponytail: HTML is dropped to its text, `<img>` kept as an image; GitHub's
// sanitizer allows more (details/summary fold), shown here unfolded.
#[uniffi::export]
pub fn markdown_blocks(source: String) -> Vec<MarkdownBlock> {
    let mut text = source;
    while let Some(start) = text.find("<!--") {
        let end = text[start..].find("-->").map_or(text.len(), |e| start + e + 3);
        text.replace_range(start..end, "");
    }
    let tree = commutator_markdown::parse_message(text.trim());
    let mut out = Vec::new();
    for top in &tree.blocks {
        flatten(&top.block, 0, 0, None, &mut out);
    }
    out
}

fn flatten(block: &Block, depth: u32, quote: u32, marker: Option<String>, out: &mut Vec<MarkdownBlock>) {
    let push = |out: &mut Vec<MarkdownBlock>, kind, runs, marker| {
        out.push(MarkdownBlock { kind, depth, quote, marker, task: None, runs, spans: Vec::new(), rows: Vec::new() })
    };
    match block {
        Block::Paragraph { runs } => {
            // Images stand on their own; the text around them stays paragraphs.
            let mut marker = marker;
            let mut text: Vec<MarkdownRun> = Vec::new();
            for piece in convert(runs) {
                match piece {
                    Piece::Run(run) => text.push(run),
                    Piece::Image { url, alt } => {
                        if text.iter().any(|r| !r.text.trim().is_empty()) {
                            push(out, MarkdownBlockKind::Paragraph, std::mem::take(&mut text), marker.take());
                        }
                        text.clear();
                        push(out, MarkdownBlockKind::Image { url, alt }, Vec::new(), marker.take());
                    }
                }
            }
            if text.iter().any(|r| !r.text.trim().is_empty()) {
                push(out, MarkdownBlockKind::Paragraph, trim(text), marker);
            }
        }
        Block::Heading { level, runs } => push(out, MarkdownBlockKind::Heading { level: *level }, runs_only(runs), marker),
        Block::CodeBlock { code, language } => {
            let code = code.trim_end_matches('\n');
            out.push(MarkdownBlock {
                kind: MarkdownBlockKind::Code,
                depth,
                quote,
                marker,
                task: None,
                runs: vec![plain(code, true)],
                spans: code_spans(code, language.as_deref()),
                rows: Vec::new(),
            });
        }
        Block::Math { tex } => push(out, MarkdownBlockKind::Code, vec![plain(tex, true)], marker),
        Block::Rule => push(out, MarkdownBlockKind::Rule, Vec::new(), marker),
        Block::BlockQuote { children, .. } => {
            let mut marker = marker;
            for child in children {
                flatten(child, depth, quote + 1, marker.take(), out);
            }
        }
        Block::List { ordered_start, items } => {
            for (i, item) in items.iter().enumerate() {
                let mut mark = Some(match ordered_start {
                    Some(start) => format!("{}.", start + i as u64),
                    None => ["•", "◦", "▪"][(depth as usize).min(2)].into(),
                });
                // A task item: its box instead of the marker, the `[ ]` run dropped.
                let task = match item.first() {
                    Some(Block::Paragraph { runs }) => runs.first().and_then(|r| r.style.task.as_ref()).map(|t| t.checked),
                    _ => None,
                };
                if task.is_some() {
                    mark = None;
                }
                let first = out.len();
                for child in item {
                    flatten(child, depth + 1, quote, mark.take(), out);
                }
                if let Some(block) = out.get_mut(first) {
                    block.task = task;
                }
            }
        }
        Block::Table { header, rows, .. } => out.push(MarkdownBlock {
            kind: MarkdownBlockKind::Table,
            depth,
            quote,
            marker,
            task: None,
            runs: Vec::new(),
            spans: Vec::new(),
            rows: std::iter::once(header).chain(rows).map(|row| row.iter().map(|cell| runs_only(cell)).collect()).collect(),
        }),
    }
}

/// A code block's colours by its fence's language, as UTF-16 spans over the whole text.
fn code_spans(code: &str, language: Option<&str>) -> Vec<PullRequestDiffSpan> {
    let Ok(doc) = commutator_syntax::highlight(commutator_syntax::HighlightRequest { source: code, path: None, fence_tag: language }) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut base = 0u32;
    for (line, spans) in code.split('\n').zip(&doc.lines) {
        let utf16 = |b: usize| line.get(..b).map(|t| base + t.encode_utf16().count() as u32);
        let mut cursor = 0;
        for span in spans {
            if span.range.start < cursor {
                continue;
            }
            if let (Some(start), Some(end)) = (utf16(span.range.start), utf16(span.range.end)) {
                cursor = span.range.end;
                out.push(PullRequestDiffSpan { start, end, color: crate::layout::syntax_color(span.kind) });
            }
        }
        base += line.encode_utf16().count() as u32 + 1;
    }
    out
}

/// Runs for a place that takes no image block (a heading, a table cell): images by their alt.
fn runs_only(runs: &[InlineRun]) -> Vec<MarkdownRun> {
    trim(convert(runs).into_iter().map(|p| match p {
        Piece::Run(run) => run,
        Piece::Image { url, alt } => MarkdownRun { link: Some(url), ..plain(if alt.is_empty() { "image" } else { &alt }, false) },
    }).collect())
}

/// Without the blank edges dropped HTML leaves.
fn trim(mut runs: Vec<MarkdownRun>) -> Vec<MarkdownRun> {
    if let Some(first) = runs.first_mut() {
        first.text = first.text.trim_start().to_owned();
    }
    if let Some(last) = runs.last_mut() {
        last.text = last.text.trim_end().to_owned();
    }
    runs.retain(|r| !r.text.is_empty());
    runs
}

fn plain(text: &str, code: bool) -> MarkdownRun {
    MarkdownRun { text: text.into(), bold: false, italic: false, code, strike: false, link: None }
}

enum Piece {
    Run(MarkdownRun),
    Image { url: String, alt: String },
}

fn convert(runs: &[InlineRun]) -> Vec<Piece> {
    let mut out = Vec::new();
    let runs: Vec<&InlineRun> = runs.iter().filter(|r| r.style.task.is_none()).collect();
    let mut i = 0;
    while i < runs.len() {
        let r = runs[i];
        i += 1;
        if let Some(image) = &r.style.image {
            out.push(Piece::Image { url: image.source.clone(), alt: image.alt.clone() });
            continue;
        }
        let run = |text: String| MarkdownRun {
            text,
            bold: r.style.bold,
            italic: r.style.italic,
            code: r.style.code || r.style.math,
            strike: r.style.strikethrough,
            link: r.style.link.clone(),
        };
        if r.style.code {
            out.push(Piece::Run(run(r.text.clone())));
            continue;
        }
        // Raw HTML arrives as text, split where the parser autolinked a URL
        // inside a tag: glue the tag back first.
        let mut whole = r.text.clone();
        while open_tag(&whole) && i < runs.len() && !runs[i].style.code {
            whole.push_str(&runs[i].text);
            i += 1;
        }
        // Then tags dropped, `<img>` an image, `<br>` a line break.
        let mut rest = whole.as_str();
        let mut text = String::new();
        while let Some(at) = rest.find('<') {
            let tag_end = rest[at..].find('>').map(|e| at + e);
            let looks = rest[at + 1..].starts_with(|c: char| c.is_ascii_alphabetic() || c == '/' || c == '!');
            let Some(end) = tag_end.filter(|_| looks) else {
                text.push_str(&rest[..=at]);
                rest = &rest[at + 1..];
                continue;
            };
            text.push_str(&rest[..at]);
            let tag = &rest[at + 1..end];
            let name = tag.trim_start_matches('/').split(|c: char| c.is_whitespace() || c == '/').next().unwrap_or("").to_ascii_lowercase();
            match name.as_str() {
                "img" => {
                    if let Some(url) = attr(tag, "src") {
                        if !text.is_empty() {
                            out.push(Piece::Run(run(std::mem::take(&mut text))));
                        }
                        out.push(Piece::Image { url, alt: attr(tag, "alt").unwrap_or_default() });
                    }
                }
                "br" | "p" | "div" | "details" | "summary" | "tr" | "li" => text.push('\n'),
                _ => {}
            }
            rest = &rest[end + 1..];
        }
        text.push_str(rest);
        if !text.is_empty() {
            out.push(Piece::Run(run(text)));
        }
    }
    out
}

/// Whether `text` ends inside a tag (`<img src="` with its `>` still to come).
fn open_tag(text: &str) -> bool {
    text.rfind('<').is_some_and(|at| {
        text[at + 1..].starts_with(|c: char| c.is_ascii_alphabetic() || c == '/' || c == '!') && !text[at..].contains('>')
    })
}

/// An HTML attribute's value, quoted either way.
fn attr(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let at = lower.find(&format!("{name}="))? + name.len() + 1;
    let rest = &tag[at..];
    let quote = rest.chars().next().filter(|c| *c == '"' || *c == '\'')?;
    let value = &rest[1..];
    Some(value[..value.find(quote)?].to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_description_flattens_into_blocks() {
        let blocks = markdown_blocks(
            "<!-- hint -->\n## What is done:\n\n- New spec `a.ts`\n  - nested **bold**\n- [x] done\n\n```ts\nlet a = 1\n```\n> quoted\n".into(),
        );
        let kinds: Vec<_> = blocks.iter().map(|b| (b.kind.clone(), b.depth, b.quote, b.marker.clone())).collect();
        assert_eq!(
            kinds,
            vec![
                (MarkdownBlockKind::Heading { level: 2 }, 0, 0, None),
                (MarkdownBlockKind::Paragraph, 1, 0, Some("•".into())),
                (MarkdownBlockKind::Paragraph, 2, 0, Some("◦".into())),
                (MarkdownBlockKind::Paragraph, 1, 0, None),
                (MarkdownBlockKind::Code, 0, 0, None),
                (MarkdownBlockKind::Paragraph, 0, 1, None),
            ]
        );
        assert_eq!(blocks[3].task, Some(true));
        assert!(blocks[1].runs.iter().any(|r| r.code && r.text == "a.ts"));
        assert!(blocks[2].runs.iter().any(|r| r.bold && r.text == "bold"));
        assert_eq!(blocks[4].runs[0].text, "let a = 1");
        assert!(blocks[4].spans.iter().any(|s| (s.start, s.end) == (0, 3)), "`let` coloured");
    }

    #[test]
    fn tables_and_images_stand_on_their_own() {
        let blocks = markdown_blocks(
            "| a | b |\n|---|---|\n| 1 | **2** |\n\nSee ![shot](https://x/s.png) <img width=\"300\" alt='ui' src=\"https://x/u.png\"><br>done\n".into(),
        );
        assert_eq!(blocks[0].kind, MarkdownBlockKind::Table);
        assert_eq!(blocks[0].rows.len(), 2);
        assert!(blocks[0].rows[1][1][0].bold);
        let kinds: Vec<_> = blocks[1..].iter().map(|b| b.kind.clone()).collect();
        assert_eq!(
            kinds,
            vec![
                MarkdownBlockKind::Paragraph,
                MarkdownBlockKind::Image { url: "https://x/s.png".into(), alt: "shot".into() },
                MarkdownBlockKind::Image { url: "https://x/u.png".into(), alt: "ui".into() },
                MarkdownBlockKind::Paragraph,
            ]
        );
        assert_eq!(blocks[4].runs[0].text, "done");
    }
}
