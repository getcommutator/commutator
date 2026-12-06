//! Copy a rendered selection as Markdown: place the painted text back onto
//! its source and widen the range so any markup it cuts stays whole.

use pulldown_cmark::{Event, Parser, Tag};
use std::ops::Range;

/// `selected` (text as painted, any whitespace) as the Markdown it came from
/// in `source`. Falls back to `selected` when it can't be placed.
pub fn selection_markdown(source: &str, selected: &str) -> String {
    match selection_range(source, selected) {
        Some(range) => source[range].trim_end().to_owned(),
        None => selected.to_owned(),
    }
}

fn selection_range(source: &str, selected: &str) -> Option<Range<usize>> {
    // Painted characters (whitespace aside) and the source bytes of each.
    let mut chars: Vec<(char, Range<usize>)> = Vec::new();
    // Markup that breaks when cut: inline spans, fences, math.
    let mut atoms: Vec<Range<usize>> = Vec::new();
    // Tables (whole once a selection leaves a cell) and their cells.
    let (mut tables, mut cells) = (Vec::new(), Vec::new());
    for (event, range) in Parser::new_ext(source, crate::parser::options()).into_offset_iter() {
        let text = match &event {
            Event::Start(
                Tag::Emphasis
                | Tag::Strong
                | Tag::Strikethrough
                | Tag::Link { .. }
                | Tag::Image { .. }
                | Tag::CodeBlock(_),
            ) => {
                atoms.push(range);
                continue;
            }
            Event::Start(Tag::Table(_)) => {
                tables.push(range);
                continue;
            }
            Event::Start(Tag::TableCell) => {
                cells.push(range);
                continue;
            }
            Event::Code(t) | Event::InlineMath(t) | Event::DisplayMath(t) => {
                atoms.push(range.clone());
                t
            }
            Event::Text(t) => t,
            _ => continue,
        };
        let slice = &source[range.clone()];
        match slice.find(&**text) {
            Some(off) => chars.extend(
                text.char_indices()
                    .map(|(i, c)| (c, range.start + off + i..range.start + off + i + c.len_utf8())),
            ),
            // Escapes and entities: the text isn't verbatim in the source.
            None => chars.extend(text.chars().map(|c| (c, range.clone()))),
        }
    }
    chars.retain(|(c, _)| !c.is_whitespace());
    let have: Vec<char> = chars.iter().map(|(c, _)| *c).collect();
    // Painted glyphs with no source text (bullets) drop out.
    let known: std::collections::HashSet<char> = have.iter().copied().collect();
    let want: Vec<char> = selected.chars().filter(|c| known.contains(c)).collect();
    if want.is_empty() {
        return None;
    }
    let find = |needle: &[char], from: usize, to: usize| {
        (from..(to + 1).saturating_sub(needle.len())).find(|&i| have[i..i + needle.len()] == *needle)
    };
    let rfind = |needle: &[char], from: usize, to: usize| {
        (from..(to + 1).saturating_sub(needle.len())).rev().find(|&i| have[i..i + needle.len()] == *needle)
    };
    // Anchor on the first and last few characters; a painted bullet or
    // number that isn't source text may lead, so allow skipping a couple.
    // ponytail: the first match wins, so a short selection repeated in the
    // message places on the first copy; pass an offset hint if that bites.
    let (start, lead) = (0..want.len().min(3)).find_map(|skip| {
        let k = (want.len() - skip).min(16);
        find(&want[skip..skip + k], 0, have.len()).map(|p| (p, skip))
    })?;
    let limit = (start + want.len() - lead).min(have.len());
    let end = (0..want.len().min(3)).find_map(|skip| {
        let n = want.len() - skip;
        let k = (n - lead).min(16);
        rfind(&want[n - k..n], start, limit).map(|q| q + k)
    })?;
    let (mut s, mut e) = (chars[start].1.start, chars[end - 1].1.end);
    loop {
        let mut grown = false;
        for atom in &atoms {
            let inner = chars.iter().filter(|(_, r)| atom.start <= r.start && r.end <= atom.end);
            let lo = inner.clone().map(|(_, r)| r.start).min().unwrap_or(atom.start);
            let hi = inner.map(|(_, r)| r.end).max().unwrap_or(atom.end);
            let cut = atom.start < e && s < atom.end && (atom.start < s || e < atom.end);
            let inside = atom.start <= s && e <= atom.end;
            // Cut across its edge, or all of its text taken: keep it whole.
            if cut && (!inside || (s <= lo && hi <= e)) {
                s = s.min(atom.start);
                e = e.max(atom.end);
                grown = true;
            }
        }
        for table in &tables {
            let cut = table.start < e && s < table.end && (table.start < s || e < table.end);
            if cut && !cells.iter().any(|c: &Range<usize>| c.start <= s && e <= c.end) {
                (s, e) = (s.min(table.start), e.max(table.end));
                grown = true;
            }
        }
        if !grown {
            break;
        }
    }
    // Starting at a line's first text takes its block markup too.
    let line = source[..s].rfind('\n').map_or(0, |i| i + 1);
    if is_markup(&source[line..s]) {
        s = line;
    }
    Some(s..e)
}

/// Only block or opening markup (`## `, `> - [ ] `, `1. **`).
fn is_markup(mut prefix: &str) -> bool {
    loop {
        prefix = prefix.trim_start();
        let Some(c) = prefix.chars().next() else {
            return true;
        };
        if ["[ ]", "[x]", "[X]"].iter().any(|t| prefix.starts_with(t)) {
            prefix = &prefix[3..];
        } else if "#>-*+_~`[".contains(c) {
            prefix = &prefix[1..];
        } else if c.is_ascii_digit() {
            let digits = prefix.trim_start_matches(|c: char| c.is_ascii_digit());
            let Some(rest) = digits.strip_prefix(['.', ')']) else {
                return false;
            };
            prefix = rest;
        } else {
            return false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::selection_markdown as md;

    #[test]
    fn selections_copy_back_as_their_markdown() {
        let src = "## Title\n\nSome **bold** and `code` here.\n\n- one\n- two *it*\n\n> quoted\n\n```rust\nfn x() {}\n```\n";
        // Whole blocks bring their markup.
        assert_eq!(md(src, "Title"), "## Title");
        assert_eq!(md(src, "Some bold and code here."), "Some **bold** and `code` here.");
        assert_eq!(md(src, "one\ntwo it"), "- one\n- two *it*");
        assert_eq!(md(src, "quoted"), "> quoted");
        assert_eq!(md(src, "fn x() {}"), "```rust\nfn x() {}\n```");
        // A cut through a span keeps the span whole.
        assert_eq!(md(src, "old and co"), "**bold** and `code`");
        // Inside one span: just its text.
        assert_eq!(md(src, "ol"), "ol");
        assert_eq!(md(src, "x()"), "x()");
        // Across blocks.
        assert_eq!(md(src, "Title\nSome bold"), "## Title\n\nSome **bold**");
        // Painted bullets that aren't source text are skipped.
        assert_eq!(md(src, "• one\n• two it"), "- one\n- two *it*");
        // Unplaceable: as painted.
        assert_eq!(md(src, "nowhere"), "nowhere");
    }

    #[test]
    fn links_tables_and_numbers_stay_whole() {
        let src = "See [the docs](https://x.dev) now.\n\n1. first\n2. second\n\n| a | b |\n|---|---|\n| 1 | 2 |\n";
        assert_eq!(md(src, "the docs now"), "[the docs](https://x.dev) now");
        assert_eq!(md(src, "first\nsecond"), "1. first\n2. second");
        assert_eq!(md(src, "b\n1"), "| a | b |\n|---|---|\n| 1 | 2 |");
        // One word in one cell stays a word.
        assert_eq!(md(src, "b"), "b");
    }
}
