//! Which files of a pull request the reader marked Viewed, as t3code's code
//! tab keeps them: per file, with what the file's diff was when marked, so a
//! later push to it reads as Changed instead of silently staying ticked.
//! The Changes pane keeps its marks here too, under `diff:{checkout}:{scope}`
//! keys instead of a pull request's link.
//!
//! Kept on this machine in `{data_dir}/pull-request-viewed.json`.
// ponytail: a mark is also sent to GitHub (`set_viewed`), but GitHub's own
// state isn't read back: a file ticked on the web isn't ticked here.

use std::collections::HashMap;
use std::path::PathBuf;

use gpui::{App, Div, Global, SharedString, Stateful, div, prelude::*, px};
use serde::{Deserialize, Serialize};

const FILE_NAME: &str = "pull-request-viewed.json";
/// Pull requests remembered; the least recently touched go first.
const MAX_PULL_REQUESTS: usize = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Viewed {
    No,
    Yes,
    /// Marked, but the file's diff changed since.
    Changed,
}

#[derive(Default, Serialize, Deserialize)]
struct Marks {
    /// When this pull request was last touched, for eviction.
    at: i64,
    /// Path → the hash of its diff when marked.
    files: HashMap<String, u64>,
}

#[derive(Default)]
struct Store {
    dir: Option<PathBuf>,
    loaded: bool,
    pulls: HashMap<String, Marks>,
}

impl Global for Store {}

fn store(cx: &mut App) -> &mut Store {
    if !cx.has_global::<Store>() {
        cx.set_global(Store {
            dir: crate::settings::data_dir(cx),
            ..Default::default()
        });
    }
    let store = cx.global_mut::<Store>();
    if !store.loaded {
        store.loaded = true;
        store.pulls = store
            .dir
            .as_ref()
            .and_then(|dir| std::fs::read(dir.join(FILE_NAME)).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
    }
    store
}

/// A file's diff, reduced to what decides whether it changed.
/// FNV-1a, which (unlike std's hasher) stays the same across Rust releases,
/// so an update never turns every mark into Changed.
pub(crate) fn hash<'a>(lines: impl IntoIterator<Item = &'a str>) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for line in lines {
        for byte in line.bytes().chain([b'\n']) {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    }
    hash
}

fn state_of(marks: Option<&Marks>, path: &str, hash: u64) -> Viewed {
    match marks.and_then(|marks| marks.files.get(path)) {
        None => Viewed::No,
        Some(marked) if *marked == hash => Viewed::Yes,
        Some(_) => Viewed::Changed,
    }
}

pub(crate) fn state(cx: &mut App, url: &str, path: &str, hash: u64) -> Viewed {
    state_of(store(cx).pulls.get(url), path, hash)
}

/// Mark (or clear) `files`, each with its current diff hash, and save.
pub(crate) fn set(cx: &mut App, url: &str, files: &[(String, u64)], viewed: bool) {
    let store = store(cx);
    let marks = store.pulls.entry(url.to_owned()).or_default();
    marks.at = chrono::Utc::now().timestamp();
    for (path, hash) in files {
        if viewed {
            marks.files.insert(path.clone(), *hash);
        } else {
            marks.files.remove(path);
        }
    }
    store.pulls.retain(|_, marks| !marks.files.is_empty());
    if store.pulls.len() > MAX_PULL_REQUESTS {
        let mut ages: Vec<i64> = store.pulls.values().map(|m| m.at).collect();
        ages.sort_unstable();
        let cutoff = ages[store.pulls.len() - MAX_PULL_REQUESTS];
        store.pulls.retain(|_, marks| marks.at >= cutoff);
    }
    if let Some(dir) = &store.dir
        && let Ok(bytes) = serde_json::to_vec(&store.pulls)
    {
        // A lost write only forgets ticks; never worth interrupting a review.
        let _ = std::fs::write(dir.join(FILE_NAME), bytes);
    }
}

/// A file header's Viewed checkbox; Changed (in the warning tone) once the
/// file's diff moved on since it was ticked. The caller adds `on_click`.
pub(crate) fn checkbox(id: String, state: Viewed, theme: &crate::theme::Theme) -> Stateful<Div> {
    let ticked = state != Viewed::No;
    let tone = if state == Viewed::Changed { theme.warning } else { theme.text_muted };
    let hover = theme.ink(0.06);
    let selector = id.clone();
    div()
        .id(SharedString::from(id))
        .debug_selector(move || selector.clone())
        .role(gpui::Role::CheckBox)
        .aria_label(if state == Viewed::Changed { "Changed since viewed" } else { "Viewed" })
        .aria_toggled(if ticked { gpui::Toggled::True } else { gpui::Toggled::False })
        .flex_none()
        .h(px(24.0))
        .px(px(6.0))
        .flex()
        .items_center()
        .gap(px(6.0))
        .rounded(px(6.0))
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .text_size(crate::typography::ui_rems(12.0))
        .text_color(tone)
        .when(state == Viewed::Changed, |el| {
            el.tooltip(crate::settings::widgets::text_tooltip(
                "This file changed since you marked it viewed",
            ))
        })
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .size(px(14.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.0))
                .border_1()
                .map(|el| match state {
                    Viewed::Yes => el.bg(theme.accent).border_color(theme.accent),
                    Viewed::Changed => el.border_color(theme.warning),
                    Viewed::No => el.border_color(theme.border_strong),
                })
                .when(state == Viewed::Yes, |el| {
                    el.child(
                        crate::icons::icon(crate::icons::CHECK)
                            .size(px(11.0))
                            .text_color(theme.on_accent),
                    )
                }),
        )
        .child(if state == Viewed::Changed { "Changed" } else { "Viewed" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mark_holds_until_the_files_diff_changes() {
        let marks = Marks {
            at: 0,
            files: HashMap::from([("a.rs".to_owned(), hash(["+x"]))]),
        };
        assert_eq!(state_of(Some(&marks), "a.rs", hash(["+x"])), Viewed::Yes);
        assert_eq!(state_of(Some(&marks), "a.rs", hash(["+x", "+y"])), Viewed::Changed);
        assert_eq!(state_of(Some(&marks), "b.rs", hash(["+x"])), Viewed::No);
        assert_eq!(state_of(None, "a.rs", 1), Viewed::No);
    }
}
