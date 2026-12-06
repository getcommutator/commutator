//! GitHub references in prose, linked as GitHub links them: `owner/repo#123`
//! anywhere, and `#123` and commit SHAs against the chat's own repository.
//! The text stays as written (copy maps runs back to the source); only the
//! run's link is set. Code, math and existing links are left alone.

use std::sync::Arc;

use crate::parser::{Block, BlockTree, InlineRun, TopBlock};

/// `tree` with its references linked, or `None` when nothing changed.
/// `repo` is the chat's `owner/name`, if its project has one.
pub fn link_github_refs(tree: &BlockTree, repo: Option<&str>) -> Option<BlockTree> {
    let mut changed = false;
    let blocks = tree
        .blocks
        .iter()
        .map(|top| match block(&top.block, repo) {
            Some(block) => {
                changed = true;
                Arc::new(TopBlock { range: top.range.clone(), block })
            }
            None => top.clone(),
        })
        .collect();
    changed.then_some(BlockTree { blocks })
}

fn block(b: &Block, repo: Option<&str>) -> Option<Block> {
    let children = |list: &[Block]| -> Option<Vec<Block>> {
        let mapped: Vec<Option<Block>> = list.iter().map(|c| block(c, repo)).collect();
        mapped.iter().any(Option::is_some).then(|| {
            mapped.into_iter().zip(list).map(|(new, old)| new.unwrap_or_else(|| old.clone())).collect()
        })
    };
    match b {
        Block::Paragraph { runs: r } => runs(r, repo).map(|runs| Block::Paragraph { runs }),
        Block::Heading { level, runs: r } => runs(r, repo).map(|runs| Block::Heading { level: *level, runs }),
        Block::BlockQuote { alert, children: c } => {
            children(c).map(|children| Block::BlockQuote { alert: *alert, children })
        }
        Block::List { ordered_start, items } => {
            let mapped: Vec<Option<Vec<Block>>> = items.iter().map(|item| children(item)).collect();
            mapped.iter().any(Option::is_some).then(|| Block::List {
                ordered_start: *ordered_start,
                items: mapped.into_iter().zip(items).map(|(new, old)| new.unwrap_or_else(|| old.clone())).collect(),
            })
        }
        Block::Table { header, rows, align } => {
            let cell = |c: &Vec<InlineRun>| runs(c, repo);
            let any = header.iter().any(|c| cell(c).is_some()) || rows.iter().flatten().any(|c| cell(c).is_some());
            any.then(|| Block::Table {
                header: header.iter().map(|c| cell(c).unwrap_or_else(|| c.clone())).collect(),
                rows: rows.iter().map(|r| r.iter().map(|c| cell(c).unwrap_or_else(|| c.clone())).collect()).collect(),
                align: align.clone(),
            })
        }
        Block::CodeBlock { .. } | Block::Math { .. } | Block::Rule => None,
    }
}

fn runs(list: &[InlineRun], repo: Option<&str>) -> Option<Vec<InlineRun>> {
    let mut out = Vec::with_capacity(list.len());
    let mut changed = false;
    for run in list {
        let s = &run.style;
        let refs = if s.code || s.math || s.link.is_some() || s.image.is_some() {
            Vec::new()
        } else {
            find_refs(&run.text, repo)
        };
        if refs.is_empty() {
            out.push(run.clone());
            continue;
        }
        changed = true;
        let mut end = 0;
        for (range, url) in refs {
            if range.start > end {
                out.push(InlineRun { text: run.text[end..range.start].into(), style: s.clone() });
            }
            let mut linked = s.clone();
            linked.link = Some(url);
            out.push(InlineRun { text: run.text[range.clone()].into(), style: linked });
            end = range.end;
        }
        if end < run.text.len() {
            out.push(InlineRun { text: run.text[end..].into(), style: s.clone() });
        }
    }
    changed.then_some(out)
}

/// Every reference in `text`: its byte range and the GitHub URL it opens.
pub fn find_refs(text: &str, repo: Option<&str>) -> Vec<(std::ops::Range<usize>, String)> {
    let bytes = text.as_bytes();
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        // A reference starts a word: nothing word-like, `/`, `#`, `.` or `@` before it.
        let rest = &text[i..];
        let step = rest.chars().next().map_or(1, char::len_utf8);
        if i > 0 && (word(bytes[i - 1]) || matches!(bytes[i - 1], b'/' | b'#' | b'.' | b'@' | b'-')) {
            i += step;
            continue;
        }
        let digits = |s: &str| s.bytes().take_while(u8::is_ascii_digit).count();
        let ends_word = |at: usize| bytes.get(at).is_none_or(|b| !word(*b));
        // `#123`
        if let (Some(repo), Some(num)) = (repo, rest.strip_prefix('#')) {
            let n = digits(num);
            if (1..=7).contains(&n) && ends_word(i + 1 + n) {
                out.push((i..i + 1 + n, format!("https://github.com/{repo}/issues/{}", &num[..n])));
                i += 1 + n;
                continue;
            }
        }
        // `owner/repo#123`
        let owner = rest.bytes().take_while(|b| b.is_ascii_alphanumeric() || *b == b'-').count();
        if owner > 0 && rest.as_bytes().get(owner) == Some(&b'/') {
            let name = rest[owner + 1..]
                .bytes()
                .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
                .count();
            let hash = owner + 1 + name;
            if name > 0 && rest.as_bytes().get(hash) == Some(&b'#') {
                let n = digits(&rest[hash + 1..]);
                if (1..=7).contains(&n) && ends_word(i + hash + 1 + n) {
                    let end = hash + 1 + n;
                    let full = &rest[..hash];
                    out.push((i..i + end, format!("https://github.com/{full}/issues/{}", &rest[hash + 1..end])));
                    i += end;
                    continue;
                }
            }
        }
        // A commit SHA: 7–40 lowercase hex, with a digit and a letter.
        if let Some(repo) = repo {
            let n = rest.bytes().take_while(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')).count();
            let sha = &rest[..n];
            if (7..=40).contains(&n)
                && ends_word(i + n)
                && sha.bytes().any(|b| b.is_ascii_digit())
                && sha.bytes().any(|b| b.is_ascii_alphabetic())
            {
                out.push((i..i + n, format!("https://github.com/{repo}/commit/{sha}")));
                i += n;
                continue;
            }
        }
        i += step;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_references() {
        let found = |text: &str, repo| {
            find_refs(text, repo).into_iter().map(|(r, url)| (text[r].to_owned(), url)).collect::<Vec<_>>()
        };
        assert_eq!(
            found("Fixed in #12 and acme/api#7 by ef1e118.", Some("acme/web")),
            [
                ("#12".into(), "https://github.com/acme/web/issues/12".into()),
                ("acme/api#7".into(), "https://github.com/acme/api/issues/7".into()),
                ("ef1e118".into(), "https://github.com/acme/web/commit/ef1e118".into()),
            ]
        );
        // No repository: only fully qualified references.
        assert_eq!(found("#12 ef1e118 acme/api#7", None).len(), 1);
        // Not references: anchors, words, all-digit or short hex, paths.
        assert!(found("a#1 c#12 deadbeef 1234567 abc12 x/y.md #1a", Some("o/r")).is_empty());
        // Multibyte text around a reference.
        assert_eq!(found("ü «ef1e118» ¹", Some("o/r")).len(), 1);
    }

    #[test]
    fn links_runs_but_not_code() {
        let tree = crate::parse_full("See #3 and `#4`.");
        let linked = link_github_refs(&tree, Some("o/r")).unwrap();
        let Block::Paragraph { runs } = &linked.blocks[0].block else { panic!() };
        let links: Vec<_> = runs.iter().filter_map(|r| r.style.link.as_deref().map(|l| (r.text.as_str(), l))).collect();
        assert_eq!(links, [("#3", "https://github.com/o/r/issues/3")]);
    }
}
