//! Markdown for native text views (a pull request's description and
//! comments): the shared parser's tree flattened into blocks, each one
//! paragraph with its indent, marker and styled runs. The platforms only
//! paint it, in their own text views (selectable, links tappable).

use commutator_markdown::{Block, InlineRun};

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum MarkdownBlockKind {
    Paragraph,
    Heading { level: u8 },
    /// A fenced or indented block: its runs are the code, one run.
    Code,
    Rule,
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
    /// A list item's first block: `•`, `1.`, `☐`/`☑` for tasks.
    pub marker: Option<String>,
    pub runs: Vec<MarkdownRun>,
}

/// `source` as blocks, GitHub comment style (a newline inside a paragraph
/// breaks the line); HTML comments (PR templates' hints) dropped.
// ponytail: tables read as rows of cells joined by " │ "; images by their alt text.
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
    let push = |out: &mut Vec<MarkdownBlock>, kind, runs, marker| out.push(MarkdownBlock { kind, depth, quote, marker, runs });
    match block {
        Block::Paragraph { runs } => push(out, MarkdownBlockKind::Paragraph, convert(runs), marker),
        Block::Heading { level, runs } => push(out, MarkdownBlockKind::Heading { level: *level }, convert(runs), marker),
        Block::CodeBlock { code, .. } => push(out, MarkdownBlockKind::Code, vec![plain(code.trim_end_matches('\n'), true)], marker),
        Block::Math { tex } => push(out, MarkdownBlockKind::Code, vec![plain(tex, true)], marker),
        Block::Rule => push(out, MarkdownBlockKind::Rule, Vec::new(), marker),
        Block::BlockQuote { children } => {
            let mut marker = marker;
            for child in children {
                flatten(child, depth, quote + 1, marker.take(), out);
            }
        }
        Block::List { ordered_start, items } => {
            for (i, item) in items.iter().enumerate() {
                let mut mark = Some(match ordered_start {
                    Some(start) => format!("{}.", start + i as u64),
                    None => "•".into(),
                });
                // A task item: its box for the marker, the `[ ]` run dropped.
                if let Some(Block::Paragraph { runs }) = item.first()
                    && let Some(task) = runs.first().and_then(|r| r.style.task.as_ref())
                {
                    mark = Some(if task.checked { "☑" } else { "☐" }.into());
                }
                for child in item {
                    flatten(child, depth + 1, quote, mark.take(), out);
                }
            }
        }
        Block::Table { header, rows, .. } => {
            for (i, row) in std::iter::once(header).chain(rows).enumerate() {
                let mut runs = Vec::new();
                for (c, cell) in row.iter().enumerate() {
                    if c > 0 {
                        runs.push(plain(" │ ", false));
                    }
                    let mut cell = convert(cell);
                    if i == 0 {
                        cell.iter_mut().for_each(|r| r.bold = true);
                    }
                    runs.extend(cell);
                }
                push(out, MarkdownBlockKind::Paragraph, runs, None);
            }
        }
    }
}

fn plain(text: &str, code: bool) -> MarkdownRun {
    MarkdownRun { text: text.into(), bold: false, italic: false, code, strike: false, link: None }
}

fn convert(runs: &[InlineRun]) -> Vec<MarkdownRun> {
    runs.iter()
        .filter(|r| r.style.task.is_none())
        .map(|r| MarkdownRun {
            text: match &r.style.image {
                Some(image) if !image.alt.is_empty() => image.alt.clone(),
                Some(_) => "image".into(),
                None => r.text.clone(),
            },
            bold: r.style.bold,
            italic: r.style.italic,
            code: r.style.code || r.style.math,
            strike: r.style.strikethrough,
            link: r.style.link.clone().or_else(|| r.style.image.as_ref().map(|i| i.source.clone())),
        })
        .collect()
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
                (MarkdownBlockKind::Paragraph, 2, 0, Some("•".into())),
                (MarkdownBlockKind::Paragraph, 1, 0, Some("☑".into())),
                (MarkdownBlockKind::Code, 0, 0, None),
                (MarkdownBlockKind::Paragraph, 0, 1, None),
            ]
        );
        assert!(blocks[1].runs.iter().any(|r| r.code && r.text == "a.ts"));
        assert!(blocks[2].runs.iter().any(|r| r.bold && r.text == "bold"));
        assert_eq!(blocks[4].runs[0].text, "let a = 1");
    }
}
