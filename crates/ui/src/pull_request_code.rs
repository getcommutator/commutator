//! The Code tab: a file tree beside one continuous review stream. Every file
//! keeps its place in the stream under a foldable header (the Changes pane's
//! convention), the current file's header stays pinned while its body
//! scrolls, and the tree follows the scroll position.
use super::*;
use crate::comments::{CommentSide, ReviewComment};
use std::ops::Range;

const FILES_WIDTH: f32 = 260.0;
const WORKSPACE_GAP: f32 = 16.0;
const WIDE_MIN: f32 = 760.0;
const TREE_ROW_HEIGHT: f32 = 28.0;
const TREE_INDENT: f32 = 14.0;
const PICKER_WIDTH: f32 = 320.0;
const PICKER_HEIGHT: f32 = 360.0;
/// Frosted pinned header: blur and veil strong enough to erase the text
/// scrolling under it, light enough to keep the header rows' tone.
const STICKY_BLUR: f32 = 32.0;
const STICKY_VEIL: f32 = 0.18;
const CARD_RADIUS: f32 = 12.0;
// Rows run flush to the card's 1px border. Whatever scrolls past a corner is
// clipped along the inner arc per pixel (`rounded_clip`); a painted corner
// cover can't do that on frost, which has no solid backdrop color.
const CARD_CLIP_RADIUS: f32 = CARD_RADIUS - 1.0;
/// An image file's preview row, as the Changes pane draws one.
const IMAGE_ROW_HEIGHT: f32 = 280.0;
/// Decoded image previews kept per page; the oldest is released past this.
const IMAGES_KEPT: usize = 8;

/// An image file of the patch, read from the host at its commit.
pub(super) enum CodeImage {
    Loading,
    Ready(crate::image_media::MediaImage),
    Failed(String),
}

fn stream_frame(theme: &Theme, content: impl IntoElement) -> impl IntoElement {
    div()
        .id("pr-code-viewport")
        .debug_selector(|| "pr-code-viewport".into())
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .rounded(px(CARD_RADIUS))
        .border_1()
        .border_color(theme.border)
        .child(crate::rounded_clip::rounded_clip(CARD_CLIP_RADIUS, content))
}

fn stream_viewport() -> gpui::Stateful<gpui::Div> {
    div()
        .id("pr-code-scroll")
        .debug_selector(|| "pr-code-scroll".into())
        .relative()
        .flex_1()
        .min_h_0()
        .overflow_hidden()
}

/// A line comment being written: where it goes and its words.
pub(super) struct LineDraft {
    path: String,
    side: CommentSide,
    line: u32,
    input: Entity<crate::composer::ComposerInput>,
    _events: Subscription,
}

/// One entry of the virtualized review stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StreamRow {
    /// A file's header (fold toggle, path, counts).
    File(usize),
    /// A unified notice, hunk header, or line: an index into the patch rows.
    Row(usize),
    /// A split row: a file and an index into its cached pairs.
    Pair(usize, usize),
    /// An image file's picture, under its header and notices (the patch
    /// only says "binary").
    Image(usize),
}

/// Flatten every file into stream rows plus each file's span. A folded
/// file contributes only its header.
pub(super) fn stream(
    diff: &ParsedDiff,
    split: bool,
    collapsed: &std::collections::HashSet<usize>,
) -> (Vec<StreamRow>, Vec<Range<usize>>) {
    let mut rows = Vec::with_capacity(diff.rows.len());
    let mut ranges = Vec::with_capacity(diff.files.len());
    for (file, (_, start)) in diff.files.iter().enumerate() {
        let first = rows.len();
        rows.push(StreamRow::File(file));
        if !collapsed.contains(&file) {
            if split {
                let pairs = diff.pairs.get(file).map_or(0, Vec::len);
                rows.extend((0..pairs).map(|pair| StreamRow::Pair(file, pair)));
            } else {
                let end = diff
                    .files
                    .get(file + 1)
                    .map_or(diff.rows.len(), |(_, end)| *end);
                rows.extend((start + 1..end).map(StreamRow::Row));
            }
            // After its notices (New file, Renamed from…): a binary file has
            // no hunks.
            if crate::files::image_preview::is_image(&diff.files[file].0) {
                rows.push(StreamRow::Image(file));
            }
        }
        ranges.push(first..rows.len());
    }
    (rows, ranges)
}

/// A Markdown or Mermaid file's whole text, when its patch holds all of it:
/// an added file, one hunk from `-0,0`.
fn full_source(diff: &ParsedDiff, file: usize) -> Option<String> {
    let (path, start) = diff.files.get(file)?;
    if !crate::files::markdown_preview::is_markdown(path) {
        return None;
    }
    let end = diff.files.get(file + 1).map_or(diff.rows.len(), |(_, end)| *end);
    let rows = &diff.rows[start + 1..end];
    let mut hunks = rows.iter().filter(|row| row.role == RowRole::Hunk);
    if !hunks.next()?.text.starts_with("@@ -0,0 ") || hunks.next().is_some() {
        return None;
    }
    Some(
        rows.iter()
            .filter(|row| row.role == RowRole::Line && row.kind == crate::changes::LineKind::Add)
            .map(|row| &*row.text)
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

/// A Markdown or Mermaid file with something to preview: any but a deleted
/// one (a modified file's text is read at the head, see
/// [`PullRequestDetailPage::open_markdown_preview`]).
fn previewable(diff: &ParsedDiff, file: usize) -> bool {
    let Some((path, start)) = diff.files.get(file) else {
        return false;
    };
    let end = diff.files.get(file + 1).map_or(diff.rows.len(), |(_, end)| *end);
    crate::files::markdown_preview::is_markdown(path)
        && !diff.rows[*start..end]
            .iter()
            .any(|row| row.role == RowRole::Notice && &*row.text == "Deleted file")
}

/// Height of the divider above a file header; the first file has none.
fn header_divider(file: usize) -> f32 {
    if file > 0 { 1.0 } else { 0.0 }
}

/// The file whose span holds stream row `row`.
fn file_at(ranges: &[Range<usize>], row: usize) -> Option<usize> {
    ranges
        .partition_point(|range| range.start <= row)
        .checked_sub(1)
}

pub(super) fn code_gutter(rows: &[CodeRow]) -> f32 {
    let digits = rows
        .iter()
        .flat_map(|row| [row.old, row.new])
        .flatten()
        .map(|number| number.checked_ilog10().unwrap_or(0) as usize + 1)
        .max()
        .unwrap_or(1);
    (digits as f32 * crate::changes::GUTTER_DIGIT_WIDTH + 14.0).max(crate::changes::GUTTER_WIDTH)
}

fn diff_line(row: &CodeRow) -> crate::changes::DiffLine {
    crate::changes::DiffLine {
        kind: row.kind,
        old_no: row.old,
        new_no: row.new,
        text: row.text.to_string(),
    }
}

/// Cache index pairs once per patch, using the Changes pane's hunk pairing.
pub(super) fn split_files(
    rows: &[CodeRow],
    files: &[(String, usize)],
) -> Vec<Vec<crate::changes::LinePair>> {
    files
        .iter()
        .enumerate()
        .map(|(file, (_, start))| {
            let end = files.get(file + 1).map_or(rows.len(), |(_, start)| *start);
            let mut cursor = start + 1; // The path is the file's header row.
            let mut pairs = Vec::new();
            while cursor < end {
                if rows[cursor].role != RowRole::Line {
                    pairs.push((Some(cursor as u32), Some(cursor as u32)));
                    cursor += 1;
                    continue;
                }
                let first = cursor;
                while cursor < end && rows[cursor].role == RowRole::Line {
                    cursor += 1;
                }
                let lines = rows[first..cursor]
                    .iter()
                    .map(diff_line)
                    .collect::<Vec<_>>();
                pairs.extend(crate::changes::split_pairs(&lines).into_iter().map(
                    |(left, right)| {
                        (
                            left.map(|i| i + first as u32),
                            right.map(|i| i + first as u32),
                        )
                    },
                ));
            }
            pairs
        })
        .collect()
}

/// Directory rows and file rows of the tree, in patch order. A directory
/// row names the whole path segment it stands for, so single-child chains
/// (`crates/ui/src`) stay one row, as in GitHub's file tree.
#[derive(Debug, PartialEq, Eq)]
enum TreeEntry<'a> {
    Directory {
        path: &'a str,
        depth: usize,
    },
    File {
        index: usize,
        name: &'a str,
        depth: usize,
    },
}

fn tree<'a>(files: &'a [(String, usize)], query: &str) -> Vec<TreeEntry<'a>> {
    let mut entries = Vec::new();
    let mut current: Option<&str> = None;
    for (index, (path, _)) in files.iter().enumerate() {
        if !query.is_empty() && !path.to_lowercase().contains(query) {
            continue;
        }
        let (directory, name) = match path.rsplit_once('/') {
            Some((directory, name)) => (Some(directory), name),
            None => (None, path.as_str()),
        };
        if directory != current {
            if let Some(path) = directory {
                entries.push(TreeEntry::Directory { path, depth: 0 });
            }
            current = directory;
        }
        entries.push(TreeEntry::File {
            index,
            name,
            depth: usize::from(directory.is_some()),
        });
    }
    entries
}

fn counts(additions: u64, deletions: u64, size: f32, theme: &Theme) -> gpui::Div {
    div()
        .flex_none()
        .flex()
        .gap(px(6.0))
        .font_family(theme.font_mono.clone())
        .text_size(crate::typography::ui_rems(size))
        .when(additions > 0, |el| {
            el.child(
                div()
                    .text_color(crate::changes::add_color(theme))
                    .child(format!("+{additions}")),
            )
        })
        .when(deletions > 0, |el| {
            el.child(
                div()
                    .text_color(crate::changes::del_color(theme))
                    .child(format!("−{deletions}")),
            )
        })
}

impl PullRequestDetailPage {
    /// Rebuild the stream after the patch, layout, or folds change, keeping
    /// the file at the top of the viewport in place.
    pub(super) fn rebuild_stream(&mut self, cx: &mut Context<Self>) {
        let Some(diff) = &self.diff else {
            return;
        };
        let anchor = self.active_file();
        let (rows, ranges) = stream(diff, self.review.split, &self.review.collapsed);
        self.review.list.reset(rows.len());
        self.review.stream = Rc::new(rows);
        self.review.ranges = ranges;
        self.review.horizontal.set_offset(gpui::Point::default());
        if let Some(file) = anchor.filter(|file| *file > 0) {
            self.scroll_to_file(file);
        }
        cx.notify();
    }

    /// The file under the top of the viewport, or the one just jumped to
    /// (the last files may be too short to reach the top).
    pub(super) fn active_file(&self) -> Option<usize> {
        if self.review.ranges.is_empty() {
            return None;
        }
        self.review
            .jumped
            .or_else(|| {
                file_at(
                    &self.review.ranges,
                    self.review.list.logical_scroll_top().item_ix,
                )
            })
            .map(|file| file.min(self.review.ranges.len() - 1))
    }

    fn scroll_to_file(&self, file: usize) {
        if let Some(range) = self.review.ranges.get(file) {
            // Land just below the divider every header after the first
            // carries, so it never doubles the stream card's own border.
            self.review.list.scroll_to(gpui::ListOffset {
                item_ix: range.start,
                offset_in_item: px(header_divider(file)),
            });
        }
    }

    /// Arrow keys in the file tree: the previous or next file it shows.
    fn step_tree(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let files: Vec<usize> = tree(&self.parsed_diff().files, &self.file_query)
            .into_iter()
            .filter_map(|entry| match entry {
                TreeEntry::File { index, .. } => Some(index),
                TreeEntry::Directory { .. } => None,
            })
            .collect();
        let current = self
            .active_file()
            .and_then(|file| files.iter().position(|index| *index == file));
        let next = match (key, current) {
            ("down", Some(at)) => (at + 1).min(files.len().saturating_sub(1)),
            ("up", Some(at)) => at.saturating_sub(1),
            ("down" | "up" | "home", None) | ("home", _) => 0,
            ("end", _) => files.len().saturating_sub(1),
            _ => return false,
        };
        if let Some(index) = files.get(next) {
            self.select_code_file(*index, cx);
        }
        true
    }

    pub(super) fn select_code_file(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.review.ranges.len() {
            return;
        }
        self.scroll_to_file(index);
        self.review.jumped = Some(index);
        cx.notify();
    }

    fn toggle_fold(&mut self, file: usize, cx: &mut Context<Self>) {
        if !self.review.collapsed.remove(&file) {
            self.review.collapsed.insert(file);
        }
        // Keep the toggled header where the reader is looking.
        let anchor = self.active_file();
        self.review.jumped = None;
        self.rebuild_stream(cx);
        if anchor == Some(file) {
            self.scroll_to_file(file);
        }
    }

    /// Tick or untick `file`'s Viewed; with shift, every file from the last
    /// one ticked. Ticking folds the file, unticking opens it (t3code's).
    fn set_viewed(&mut self, file: usize, viewed: bool, range: bool, cx: &mut Context<Self>) {
        let Some(diff) = self.diff.clone() else {
            return;
        };
        let files = match self.review.last_viewed.filter(|_| range) {
            Some(anchor) => anchor.min(file)..=anchor.max(file),
            None => file..=file,
        };
        let marks: Vec<(String, u64)> = files
            .clone()
            .filter_map(|f| Some((diff.files.get(f)?.0.clone(), *diff.hashes.get(f)?)))
            .collect();
        crate::pull_request_viewed::set(cx, &self.viewed_key(), &marks, viewed);
        // GitHub's Files tab shows the marks too. Best effort: an older engine
        // or a failed write only leaves the web as it was.
        if let Some(engine) = self.state.read(cx).engine().cloned() {
            let mut params = self.params(false);
            params["action"] = "viewed".into();
            params["paths"] = marks.iter().map(|(path, _)| path.as_str()).collect();
            params["viewed"] = viewed.into();
            cx.background_executor()
                .spawn(async move {
                    let _ = engine.client().call(methods::ACT_ON_CHANGE_REQUEST, params).await;
                })
                .detach();
        }
        for f in files {
            if viewed {
                self.review.collapsed.insert(f);
            } else {
                self.review.collapsed.remove(&f);
            }
        }
        self.review.last_viewed = Some(file);
        self.rebuild_stream(cx);
    }

    fn toggle_all_folds(&mut self, cx: &mut Context<Self>) {
        if self.review.collapsed.len() == self.review.ranges.len() {
            self.review.collapsed.clear();
        } else {
            self.review.collapsed = (0..self.review.ranges.len()).collect();
        }
        self.review.jumped = None;
        self.rebuild_stream(cx);
    }

    pub(super) fn toggle_split(&mut self, cx: &mut Context<Self>) {
        self.review.split = !self.review.split;
        let split = self.review.split;
        crate::settings::update(crate::settings::SavePolicy::Immediate, cx, |settings| {
            settings.diff_split = split;
        });
        self.rebuild_stream(cx);
    }

    /// The line stream row `index` takes comments on: its file's path, the
    /// side and the number. A split row comments on its new side when it
    /// has one, as the Changes pane does.
    fn comment_anchor(&self, index: usize) -> Option<(String, CommentSide, u32)> {
        let diff = self.diff.as_ref()?;
        let line = |ix: u32| {
            let row = diff.rows.get(ix as usize)?;
            (row.role == RowRole::Line)
                .then(|| crate::changes::line_anchor(&diff_line(row)))
                .flatten()
        };
        let (side, number) = match *self.review.stream.get(index)? {
            StreamRow::File(_) | StreamRow::Image(_) => None,
            StreamRow::Row(ix) => line(ix as u32),
            StreamRow::Pair(file, pair) => {
                let (left, right) = *diff.pairs.get(file)?.get(pair)?;
                right.and_then(line).or_else(|| left.and_then(line))
            }
        }?;
        let file = file_at(&self.review.ranges, index)?;
        Some((diff.files.get(file)?.0.clone(), side, number))
    }

    /// Re-measure the stream rows on one line after its cards change.
    fn remeasure_line(&self, path: &str, side: CommentSide, line: u32) {
        // ponytail: a scan of the stream per change, an index map if diffs get huge.
        for index in 0..self.review.stream.len() {
            if self
                .comment_anchor(index)
                .is_some_and(|(p, s, l)| p == path && s == side && l == line)
            {
                self.review.list.remeasure_items(index..index + 1);
            }
        }
    }

    fn open_line_draft(
        &mut self,
        path: String,
        side: CommentSide,
        line: u32,
        body: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cancel_line_draft(cx);
        let input = cx.new(|cx| crate::composer::ComposerInput::new("Add a comment…", cx));
        if let Some(body) = body {
            input.update(cx, |input, cx| input.set_text(body, cx));
        }
        let events = cx.subscribe(&input, |page: &mut Self, _, event, cx| {
            if matches!(event, crate::composer::ComposerInputEvent::Submitted) {
                page.stage_line_draft(cx);
            }
        });
        window.focus(&input.read(cx).focus_handle(cx), cx);
        self.remeasure_line(&path, side, line);
        self.review.line_draft = Some(LineDraft {
            path,
            side,
            line,
            input,
            _events: events,
        });
        cx.notify();
    }

    fn cancel_line_draft(&mut self, cx: &mut Context<Self>) {
        if let Some(draft) = self.review.line_draft.take() {
            self.remeasure_line(&draft.path, draft.side, draft.line);
            cx.notify();
        }
    }

    /// The draft's words, or `None` (and the draft stays) when it has none.
    fn line_draft_body(&self, cx: &App) -> Option<String> {
        let draft = self.review.line_draft.as_ref()?;
        let body = draft.input.read(cx).text().trim().to_owned();
        (!body.is_empty()).then_some(body)
    }

    /// "Add to agent": keep the comment on the page for a later handoff.
    fn stage_line_draft(&mut self, cx: &mut Context<Self>) {
        let Some(body) = self.line_draft_body(cx) else {
            return;
        };
        let Some(draft) = self.review.line_draft.take() else {
            return;
        };
        self.review
            .agent_comments
            .push(ReviewComment::new(draft.path.clone(), draft.side, draft.line, body));
        self.remeasure_line(&draft.path, draft.side, draft.line);
        cx.notify();
    }

    /// Post the draft on the pull request's line at its head commit.
    fn post_line_draft(&mut self, cx: &mut Context<Self>) {
        if self.review.posting.is_some() {
            return;
        }
        let Some(body) = self.line_draft_body(cx) else {
            return;
        };
        let Some(draft) = &self.review.line_draft else {
            return;
        };
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            crate::toast::error(cx, "Connect to the pull request’s device first.");
            return;
        };
        let Some(detail) = &self.detail else {
            return;
        };
        let mut params = serde_json::json!({
            "url": detail.url,
            "commitId": detail.head_ref_oid,
            "path": draft.path,
            "line": draft.line,
            "side": match draft.side {
                CommentSide::Old => "LEFT",
                CommentSide::New => "RIGHT",
            },
            "body": body,
        });
        if let Some(target) = &self.target {
            params["targetDeviceId"] = target.clone().into();
        }
        self.review.posting = Some(cx.spawn(async move |page, cx| {
            let result = engine
                .client()
                .call(methods::POST_CHANGE_REQUEST_REVIEW_COMMENT, params)
                .await;
            let _ = page.update(cx, |page, cx| {
                page.review.posting = None;
                match result {
                    Ok(_) => {
                        crate::toast::success(cx, "Comment posted");
                        page.cancel_line_draft(cx);
                        page.refresh(cx);
                    }
                    // The draft stays, so nothing typed is lost.
                    Err(commutator_rpc::RpcError::Failed(why)) => crate::toast::error(cx, why),
                    Err(error) => crate::toast::error(cx, failure_reason(&error)),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn remove_line_comment(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(at) = self.review.agent_comments.iter().position(|c| c.id == id) else {
            return;
        };
        let comment = self.review.agent_comments.remove(at);
        if let Some((side, line)) = comment.diff_anchor() {
            self.remeasure_line(&comment.path, side, line);
        }
        cx.notify();
    }

    fn edit_line_comment(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(comment) = self.review.agent_comments.iter().find(|c| c.id == id).cloned() else {
            return;
        };
        let Some((side, line)) = comment.diff_anchor() else {
            return;
        };
        self.remove_line_comment(id, cx);
        self.open_line_draft(comment.path, side, line, Some(comment.body), window, cx);
    }

    pub(super) fn clear_agent_comments(&mut self) {
        for comment in std::mem::take(&mut self.review.agent_comments) {
            if let Some((side, line)) = comment.diff_anchor() {
                self.remeasure_line(&comment.path, side, line);
            }
        }
    }

    /// Hand every kept comment to an agent in a new session on a checkout
    /// of the pull request.
    fn send_line_comments(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.review.agent_comments.is_empty() {
            return;
        }
        let (url, branch) = self
            .detail
            .as_ref()
            .map_or((self.url.clone(), String::new()), |d| {
                (d.url.clone(), d.head_ref_name.clone())
            });
        let intro = if branch.is_empty() {
            format!("Address these review comments on {url}.")
        } else {
            format!("Address these review comments on {url} (branch `{branch}`).")
        };
        let prompt = crate::comments::with_comments(&intro, &self.review.agent_comments);
        self.review.sending_comments = true;
        self.prepare_handoff(prompt, window, cx);
        if self.handoff_task.is_none() {
            self.review.sending_comments = false;
        }
    }

    /// A line row with its `+` (shown on hover), its kept comments and the
    /// open draft under it.
    fn commentable(
        &self,
        index: usize,
        row: AnyElement,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some((path, side, line)) = self.comment_anchor(index) else {
            return row;
        };
        let gutter = self.parsed_diff().gutter;
        let group = SharedString::from(format!("pr-line-{index}"));
        let target = path.clone();
        let adder = crate::comment_ui::render_comment_adder(
            format!("pr-cmt-add-{index}").into(),
            theme,
            cx,
            move |page, window, cx| {
                page.open_line_draft(target.clone(), side, line, None, window, cx)
            },
        );
        let left = crate::changes::comment_adder_left(gutter);
        // A split row's new side starts past the middle and its divider.
        let right_column = self.review.split && side == CommentSide::New;
        let adder = div()
            .absolute()
            .top(px(0.0))
            .h_full()
            .flex()
            .items_center()
            .when(right_column, |el| {
                el.left(gpui::relative(0.5))
                    .pl(px(crate::changes::SPLIT_DIVIDER_WIDTH / 2.0 + left))
            })
            .when(!right_column, |el| el.left(px(left)))
            .opacity(0.0)
            .group_hover(group.clone(), |style| style.opacity(1.0))
            .child(adder);
        let cards = self
            .review
            .agent_comments
            .iter()
            .filter(|c| c.path == path && c.diff_anchor() == Some((side, line)))
            .map(|comment| {
                crate::comment_ui::render_comment_card(
                    comment,
                    theme,
                    cx,
                    Self::edit_line_comment,
                    Self::remove_line_comment,
                    None,
                )
            })
            .collect::<Vec<_>>();
        let gitlab = handoff::is_gitlab(&self.url);
        let draft = self
            .review
            .line_draft
            .as_ref()
            .filter(|d| d.path == path && d.side == side && d.line == line)
            .map(|draft| {
                crate::comment_ui::render_comment_draft(
                    &draft.path,
                    draft.line,
                    draft.input.clone(),
                    false,
                    theme,
                    cx,
                    Self::cancel_line_draft,
                    Self::stage_line_draft,
                    None,
                    Some((
                        if gitlab { "Comment on MR" } else { "Comment on PR" },
                        Self::post_line_draft,
                    )),
                )
            });
        div()
            .w_full()
            .flex()
            .flex_col()
            .child(div().group(group).relative().w_full().child(row).child(adder))
            .children(cards)
            .children(draft)
            .into_any_element()
    }

    /// An image file's picture, fitted inside a fixed-height row (never
    /// enlarged); a click opens it full size. A deleted file shows the base's.
    fn code_image_row(
        &mut self,
        file: usize,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(diff) = self.diff.clone() else {
            return div().into_any_element();
        };
        let (path, start) = diff.files[file].clone();
        let end = diff.files.get(file + 1).map_or(diff.rows.len(), |(_, end)| *end);
        let deleted = diff.rows[start..end]
            .iter()
            .any(|row| row.role == RowRole::Notice && &*row.text == "Deleted file");
        let rev = self.detail.as_ref().map(|d| {
            if deleted { d.base_ref_oid.clone() } else { d.head_ref_oid.clone() }
        });
        let key = format!("{}:{path}", rev.clone().unwrap_or_default());
        if !self.code_images.contains_key(&key)
            && let Some(rev) = rev.filter(|rev| !rev.is_empty())
        {
            self.load_code_image(key.clone(), path.clone(), rev, cx);
        }
        let body = match self.code_images.get(&key) {
            Some(CodeImage::Ready(media)) => {
                let (image, name) = (media.image.clone(), path.clone());
                div()
                    .id(SharedString::from(format!("pr-code-image-{file}")))
                    .debug_selector(move || format!("pr-code-image-{file}"))
                    .max_w_full()
                    .max_h_full()
                    .w(px(media.width))
                    .h(px(media.height))
                    .cursor_pointer()
                    .child(
                        gpui::img(media.image.clone())
                            .size_full()
                            .object_fit(gpui::ObjectFit::Contain),
                    )
                    .on_click(cx.listener(move |page, _, window, cx| {
                        page.image_previous_focus = window.focused(cx);
                        page.image_preview =
                            Some(crate::attachments::PreviewImage::new(name.clone(), image.clone()));
                        window.focus(&page.image_focus, cx);
                        cx.notify();
                    }))
                    .into_any_element()
            }
            Some(CodeImage::Failed(why)) => div()
                .text_size(crate::typography::ui_rems(12.0))
                .text_color(theme.text_muted)
                .child(why.clone())
                .into_any_element(),
            _ => crate::loaders::grid_spinner(
                SharedString::from(format!("pr-code-image-loading-{file}")),
                16.0,
                theme.text_muted,
            )
            .into_any_element(),
        };
        div()
            .w_full()
            .h(px(IMAGE_ROW_HEIGHT))
            .p(px(12.0))
            .flex()
            .items_center()
            .justify_center()
            .bg(theme.ink(0.025))
            .child(body)
            .into_any_element()
    }

    /// Read one image file of the patch at `rev` through the engine (the
    /// host's file, so a private repository's work too) and decode it off
    /// the UI thread.
    fn load_code_image(&mut self, key: String, path: String, rev: String, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        self.code_images.insert(key.clone(), CodeImage::Loading);
        self.code_image_order.push_back(key.clone());
        while self.code_image_order.len() > IMAGES_KEPT {
            if let Some(old) = self.code_image_order.pop_front()
                && let Some(CodeImage::Ready(media)) = self.code_images.remove(&old)
            {
                crate::image_media::release_media([media], cx);
            }
        }
        let mut params = self.params(false);
        params["path"] = path.clone().into();
        params["ref"] = rev.into();
        let mime = if path.to_ascii_lowercase().ends_with(".svg") {
            "image/svg+xml"
        } else {
            // Raster formats are told apart by their bytes.
            "image/png"
        };
        cx.spawn(async move |page, cx| {
            let result = match engine.client().call(methods::GET_CHANGE_REQUEST_FILE, params).await {
                Ok(value) => {
                    use base64::Engine as _;
                    let bytes = value["data"]
                        .as_str()
                        .and_then(|data| base64::engine::general_purpose::STANDARD.decode(data).ok());
                    match bytes {
                        Some(bytes) => cx
                            .background_executor()
                            .spawn(async move { crate::image_media::decode_image(mime, bytes) })
                            .await
                            .map_err(|_| "This image couldn’t be shown.".to_owned()),
                        None => Err("This image couldn’t be read.".to_owned()),
                    }
                }
                Err(commutator_rpc::RpcError::UnknownMethod(_)) => Err(
                    "Update Commutator on the device that reads this pull request to preview its images.".to_owned(),
                ),
                Err(error) => Err(format!("Couldn’t load this image. {}", super::failure_reason(&error))),
            };
            let _ = page.update(cx, |page, cx| {
                // Released while it loaded: don't bring it back.
                if !page.code_images.contains_key(&key) {
                    return;
                }
                page.code_images.insert(
                    key,
                    match result {
                        Ok(media) => CodeImage::Ready(media),
                        Err(why) => CodeImage::Failed(why),
                    },
                );
                cx.notify();
            });
        })
        .detach();
    }

    /// A stream row. The list owns virtualization; rows are pure functions
    /// of the cached patch.
    pub(super) fn render_code_row(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::of(cx).clone();
        let Some(row) = self.review.stream.get(index).copied() else {
            return div().into_any_element();
        };
        let Some(diff) = &self.diff else {
            return div().into_any_element();
        };
        let text_width = self.code_text_width(&theme, window);
        let gutter = diff.gutter;
        let rows = &diff.rows;
        // The last new-side line before a hunk, within its file.
        let unchanged = |ix: usize| {
            let previous = rows[..ix]
                .iter()
                .rev()
                .take_while(|r| r.role != RowRole::File)
                .find_map(|r| if r.role == RowRole::Line { r.new } else { None });
            crate::changes::unchanged_before(&rows[ix].text, previous)
        };
        let meta = |ix: usize, theme: &Theme| match rows[ix].role {
            RowRole::Hunk => Some(crate::changes::hunk_header_row(&rows[ix].text, unchanged(ix), theme)),
            RowRole::Notice => Some(crate::changes::notice_row(rows[ix].text.to_string(), theme)),
            RowRole::Line if rows[ix].kind == crate::changes::LineKind::Meta => Some(
                crate::changes::readonly_diff_line(&diff_line(&rows[ix]), &[], theme, gutter),
            ),
            _ => None,
        };
        let element = match row {
            StreamRow::File(file) => self.file_header(file, false, &theme, cx),
            StreamRow::Image(file) => self.code_image_row(file, &theme, cx),
            StreamRow::Row(ix) => {
                let row = &rows[ix];
                meta(ix, &theme).unwrap_or_else(|| {
                    crate::changes::readonly_scrolled_diff_line(
                        &diff_line(row),
                        &row.spans,
                        &diff.emphasis[ix],
                        &theme,
                        gutter,
                        text_width,
                        &self.review.horizontal,
                        index,
                    )
                })
            }
            StreamRow::Pair(file, pair) => {
                let (left, right) = diff.pairs[file][pair];
                let first = left.or(right).unwrap_or_default() as usize;
                let old_emphasis = left
                    .map(|index| diff.emphasis[index as usize].as_slice())
                    .unwrap_or_default();
                let new_emphasis = right
                    .map(|index| diff.emphasis[index as usize].as_slice())
                    .unwrap_or_default();
                meta(first, &theme).unwrap_or_else(|| {
                    let left_row = left.map(|i| &rows[i as usize]);
                    let right_row = right.map(|i| &rows[i as usize]);
                    let left_line = left_row.map(diff_line);
                    let right_line = right_row.map(diff_line);
                    crate::changes::readonly_split_line(
                        left_line
                            .as_ref()
                            .zip(left_row)
                            .map(|(line, row)| (line, row.spans.as_slice())),
                        right_line
                            .as_ref()
                            .zip(right_row)
                            .map(|(line, row)| (line, row.spans.as_slice())),
                        old_emphasis,
                        new_emphasis,
                        &theme,
                        gutter,
                        text_width,
                        &self.review.horizontal,
                        index,
                    )
                })
            }
        };
        self.commentable(index, element, &theme, cx)
    }

    /// The shared horizontal extent of every code plane in the stream.
    fn code_text_width(&self, theme: &Theme, window: &Window) -> f32 {
        let mono = gpui::font(theme.font_mono.clone());
        let size = px(crate::changes::diff_text_size(theme));
        let text = window.text_system();
        let advance = text
            .ch_advance(text.resolve_font(&mono), size)
            .map(|advance| advance.as_f32())
            .unwrap_or(size.as_f32() * 0.6);
        // Slack covers ligatures and wide glyphs the column count misses.
        self.parsed_diff().columns as f32 * advance * 1.05
    }

    fn file_header(
        &self,
        file: usize,
        sticky: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let path = self
            .parsed_diff()
            .files
            .get(file)
            .map(|(path, _)| path.clone())
            .unwrap_or_default();
        let (directory, name) = match path.rsplit_once('/') {
            Some((directory, name)) => (format!("{directory}/"), name.to_owned()),
            None => (String::new(), path.clone()),
        };
        let collapsed = self.review.collapsed.contains(&file);
        let (additions, deletions) = self
            .parsed_diff()
            .stats
            .get(file)
            .copied()
            .unwrap_or_default();
        let paint = crate::changes::sticky_file_header_paint(theme);
        // Frosted: the pinned copy blurs what scrolls beneath it and keeps the
        // rows' own translucent wash, so both read as one header. Opaque
        // surfaces need the solid equivalent to hide the rows.
        let (rest, hover) = if sticky && !theme.is_frost() {
            (paint.rest_bg, paint.hover_bg)
        } else {
            (theme.ink(0.025), theme.ink(0.05))
        };
        let prefix = if sticky {
            "pr-sticky-file"
        } else {
            "pr-file-header"
        };
        let copy_path = path.clone();
        div()
            .id(SharedString::from(format!("{prefix}-{file}")))
            .debug_selector(move || format!("{prefix}-{file}"))
            .role(gpui::Role::Button)
            .aria_label(format!(
                "{path}, {} ",
                if collapsed { "collapsed" } else { "expanded" }
            ))
            .aria_expanded(!collapsed)
            .tab_index(0)
            .w_full()
            .h(px(crate::changes::FILE_HEADER_HEIGHT))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(8.0))
            .px(px(Theme::SPACE_MD))
            .bg(rest)
            .when(!sticky && file > 0, |el| {
                el.border_t_1().border_color(theme.border)
            })
            .when(sticky || collapsed, |el| {
                el.border_b_1()
                    .border_color(paint.border.opacity(if sticky { 1.0 } else { 0.0 }))
            })
            .when(sticky, |el| el.block_mouse_except_scroll())
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .focus_visible(|style| style.border_2().border_color(theme.accent))
            .on_click(cx.listener(move |page, _, _, cx| page.toggle_fold(file, cx)))
            .child(
                crate::icons::icon(if collapsed {
                    crate::icons::ALT_ARROW_RIGHT
                } else {
                    crate::icons::ALT_ARROW_DOWN
                })
                .size(px(13.0))
                .flex_none()
                .text_color(theme.text_muted.opacity(0.7)),
            )
            .child(
                crate::file_icons::icon(
                    crate::file_icons::FileIconIdentity::file(&path),
                    theme.appearance,
                )
                .size(px(14.0))
                .flex_none(),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .overflow_hidden()
                    .font_family(theme.font_mono.clone())
                    .text_size(crate::typography::ui_rems(12.0))
                    .whitespace_nowrap()
                    .gap(px(6.0))
                    // Linear's order: the name, then where it lives.
                    .child(div().flex_none().text_color(theme.text).child(name))
                    .child(
                        div()
                            .flex_shrink(1.0)
                            .min_w_0()
                            .truncate()
                            .text_color(theme.text_muted)
                            .child(directory),
                    ),
            )
            .child(counts(additions, deletions, 12.0, theme))
            .child(self.viewed_toggle(file, prefix, theme, cx))
            .when(previewable(self.parsed_diff(), file), |el| {
                el.child(action("pr-preview", "Preview", theme).on_click(cx.listener(
                    move |page, _, _, cx| {
                        cx.stop_propagation();
                        page.open_markdown_preview(file, cx);
                    },
                )))
            })
            .child(
                action("pr-copy-path", "Copy path", theme).on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy_path.clone()));
                }),
            )
            .into_any_element()
    }

    /// The Preview sheet over the page, for a Markdown or Mermaid file. An
    /// added file's text is in the patch; a modified one's is read at the
    /// pull request's head through the engine, and the sheet opens once it's in.
    fn open_markdown_preview(&mut self, file: usize, cx: &mut Context<Self>) {
        let diff = self.parsed_diff();
        let Some((path, _)) = diff.files.get(file) else {
            return;
        };
        let path = path.clone();
        if let Some(source) = full_source(diff, file) {
            self.show_markdown_preview(path, source, cx);
            return;
        }
        let rev = self.detail.as_ref().map(|d| d.head_ref_oid.clone()).unwrap_or_default();
        let Some(engine) = self.state.read(cx).engine().cloned().filter(|_| !rev.is_empty())
        else {
            crate::toast::error(cx, "Connect to the pull request’s device first.");
            return;
        };
        let mut params = self.params(false);
        params["path"] = path.clone().into();
        params["ref"] = rev.into();
        cx.spawn(async move |page, cx| {
            let result = engine.client().call(methods::GET_CHANGE_REQUEST_FILE, params).await;
            let _ = page.update(cx, |page, cx| {
                use base64::Engine as _;
                let source = result.as_ref().ok().and_then(|value| {
                    let data = value["data"].as_str()?;
                    let bytes = base64::engine::general_purpose::STANDARD.decode(data).ok()?;
                    String::from_utf8(bytes).ok()
                });
                match (source, result) {
                    (Some(source), _) => page.show_markdown_preview(path, source, cx),
                    (None, Err(commutator_rpc::RpcError::UnknownMethod(_))) => crate::toast::error(
                        cx,
                        "Update Commutator on the pull request’s device to preview this file.",
                    ),
                    (None, Err(error)) => crate::toast::error(cx, super::failure_reason(&error)),
                    (None, Ok(_)) => crate::toast::error(cx, "This file couldn’t be read."),
                }
            });
        })
        .detach();
    }

    fn show_markdown_preview(&mut self, path: String, source: String, cx: &mut Context<Self>) {
        let view = cx.new(|cx| {
            let mut view = crate::files::markdown_preview::MarkdownPreview::new(
                path.clone(),
                Rc::new(|_, _| {}),
                cx,
            );
            view.set_source(source, false, cx);
            view
        });
        self.markdown_preview = Some((path, view));
        cx.notify();
    }

    /// The header's Viewed checkbox; Changed (in the warning tone) once the
    /// file's diff moved on since it was ticked.
    fn viewed_toggle(
        &self,
        file: usize,
        prefix: &'static str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use crate::pull_request_viewed::Viewed;
        let diff = self.parsed_diff();
        let state = match (diff.files.get(file), diff.hashes.get(file)) {
            (Some((path, _)), Some(&hash)) => {
                let (path, url) = (path.clone(), self.viewed_key());
                crate::pull_request_viewed::state(cx, &url, &path, hash)
            }
            _ => Viewed::No,
        };
        let ticked = state != Viewed::No;
        let tone = if state == Viewed::Changed { theme.warning } else { theme.text_muted };
        let hover = theme.ink(0.06);
        div()
            .id(SharedString::from(format!("{prefix}-viewed-{file}")))
            .debug_selector(move || format!("{prefix}-viewed-{file}"))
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
            .on_click(cx.listener(move |page, event: &gpui::ClickEvent, _, cx| {
                cx.stop_propagation();
                // A Changed file ticks again against what it is now.
                let viewed = state != Viewed::Yes;
                page.set_viewed(file, viewed, event.modifiers().shift, cx);
            }))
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
                        el.child(icon(icons::CHECK).size(px(11.0)).text_color(theme.on_accent))
                    }),
            )
            .child(if state == Viewed::Changed { "Changed" } else { "Viewed" })
            .into_any_element()
    }

    /// The current file's header, pinned over the stream while its body
    /// scrolls and pushed up by the next file's header.
    fn sticky_header(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let top = self.review.list.logical_scroll_top();
        let file = file_at(&self.review.ranges, top.item_ix)?;
        let range = self.review.ranges.get(file)?;
        if !range.contains(&top.item_ix)
            || (top.item_ix == range.start && top.offset_in_item <= px(header_divider(file)))
        {
            return None;
        }
        let next = self.review.ranges.get(file + 1).and_then(|next| {
            let bounds = self.review.list.bounds_for_item(next.start)?;
            Some((bounds.origin.y - self.review.list.viewport_bounds().origin.y).as_f32())
        });
        let header = self.file_header(file, true, theme, cx);
        // A faint veil of the content plane melts the blurred glyphs beneath
        // without lifting the header above the rows' own tone.
        let header = if theme.is_frost() {
            div()
                .w_full()
                .bg(theme.bg.opacity(STICKY_VEIL))
                .child(header)
                .into_any_element()
        } else {
            header
        };
        Some(
            div()
                .absolute()
                .top(px(crate::changes::sticky_header_push_offset(next)))
                .left_0()
                .w_full()
                .child(crate::frost::layered(crate::frost::frosted(
                    0.0,
                    STICKY_BLUR,
                    header,
                )))
                .into_any_element(),
        )
    }

    fn file_tree(
        &mut self,
        active: Option<usize>,
        wide: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tree_rail = crate::popover::rail_for(
            self,
            crate::popover::RailAccess {
                bar: |page: &mut Self| &mut page.review.tree_bar,
                scroll: |page: &Self| page.review.tree_scroll.clone(),
            },
            "pr-tree-scrollbar",
            theme,
            cx,
        );
        let entries = tree(&self.parsed_diff().files, &self.file_query);
        let mut list = div()
            .id("pr-file-list")
            .debug_selector(|| "pr-file-list".into())
            .role(gpui::Role::Tree)
            .aria_label("Changed files")
            .track_focus(&self.tree_focus)
            .rounded(px(6.0))
            // A resting transparent ring, so focusing never shifts the rows.
            .border_2()
            .border_color(gpui::transparent_black())
            .focus_visible(|style| style.border_color(theme.accent))
            .on_key_down(cx.listener(|page, event: &gpui::KeyDownEvent, _, cx| {
                if page.step_tree(&event.keystroke.key, cx) {
                    cx.stop_propagation();
                }
            }))
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.review.tree_scroll)
            .flex()
            .flex_col()
            .gap(px(1.0))
            .pt(px(4.0))
            .pb(px(if wide { NAV_CLEARANCE } else { 8.0 }));
        let loading = self.diff.is_none();
        if loading {
            list = list.child(crate::pull_request_skeleton::tree(
                cx.entity_id(),
                theme,
                cx,
            ));
        } else if entries.is_empty() {
            list = list.child(
                div()
                    .px(px(8.0))
                    .py(px(6.0))
                    .text_size(crate::typography::ui_rems(12.0))
                    .text_color(theme.text_muted)
                    .child("No matching files"),
            );
        }
        for entry in entries {
            list = list.child(match entry {
                TreeEntry::Directory { path, depth } => div()
                    .h(px(TREE_ROW_HEIGHT))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .pl(px(8.0 + depth as f32 * TREE_INDENT))
                    .pr(px(8.0))
                    .text_size(crate::typography::ui_rems(12.0))
                    .text_color(theme.text_muted)
                    .child(
                        crate::file_icons::icon(
                            crate::file_icons::FileIconIdentity::directory(path, true),
                            theme.appearance,
                        )
                        .size(px(14.0))
                        .flex_none(),
                    )
                    .child(div().min_w_0().truncate().child(path.to_owned()))
                    .into_any_element(),
                TreeEntry::File { index, name, depth } => {
                    let selected = active == Some(index);
                    let (additions, deletions) = self
                        .parsed_diff()
                        .stats
                        .get(index)
                        .copied()
                        .unwrap_or_default();
                    let path = &self.parsed_diff().files[index].0;
                    div()
                        .id(SharedString::from(format!("pr-file-{index}")))
                        .debug_selector(move || format!("pr-file-{index}"))
                        .role(gpui::Role::TreeItem)
                        .aria_label(format!("Open diff for {path}"))
                        .aria_selected(selected)
                        .h(px(TREE_ROW_HEIGHT))
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .pl(px(8.0 + depth as f32 * TREE_INDENT))
                        .pr(px(8.0))
                        .rounded(px(6.0))
                        .text_size(crate::typography::ui_rems(12.0))
                        .text_color(if selected { theme.text } else { theme.text_dim })
                        .when(selected, |el| el.bg(theme.glass_hover()))
                        .cursor_pointer()
                        .hover(|style| style.bg(theme.glass_hover()))
                        .child(
                            crate::file_icons::icon(
                                crate::file_icons::FileIconIdentity::file(path),
                                theme.appearance,
                            )
                            .size(px(14.0))
                            .flex_none(),
                        )
                        .child(div().flex_1().min_w_0().truncate().child(name.to_owned()))
                        .child(counts(additions, deletions, 11.0, theme))
                        .on_click(cx.listener(move |page, _, window, cx| {
                            page.select_code_file(index, cx);
                            if !wide {
                                page.files_expanded = false;
                                window.focus(&page.files_focus, cx);
                            }
                        }))
                        .into_any_element()
                }
            });
        }
        // The PR detail already knows the totals while the patch loads.
        let (file_count, additions, deletions) = match (&self.detail, loading) {
            (Some(detail), true) => (detail.files.len(), detail.additions, detail.deletions),
            _ => self.parsed_diff().stats.iter().fold(
                (self.parsed_diff().files.len(), 0, 0),
                |(files, a, d), (add, del)| (files, a + add, d + del),
            ),
        };
        div()
            .id("pr-file-browser")
            .debug_selector(|| "pr-file-browser".into())
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .h(px(crate::surface_chrome::CONTROL_SIZE))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .px(px(8.0))
                    .text_size(crate::typography::ui_rems(12.0))
                    .child(div().font_weight(gpui::FontWeight::MEDIUM).child("Files"))
                    .child(
                        div()
                            .flex_1()
                            .text_color(theme.text_muted)
                            .child(file_count.to_string()),
                    )
                    .child(counts(additions, deletions, 12.0, theme)),
            )
            .child(
                // The shared input grows along its parent axis; this parent is a column.
                crate::surface_chrome::input()
                    .flex_none()
                    .id("pr-file-search")
                    .debug_selector(|| "pr-file-search".into())
                    .child(div().flex_1().min_w_0().child(self.file_search.clone())),
            )
            .child(
                div()
                    .id("pr-tree-frame")
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .on_hover(cx.listener(|page, hovered: &bool, _, cx| {
                        if page.review.tree_bar.set_list_hovered(*hovered) {
                            cx.notify();
                        }
                    }))
                    .child(crate::overscroll::overscroll(
                        "pr-tree-overscroll",
                        crate::overscroll::OverscrollSource::Handle(
                            self.review.tree_scroll.clone(),
                        ),
                        crate::edge_fade::edge_faded(16.0, true, true, list)
                            .fade_overflow_y(&self.review.tree_scroll),
                    ))
                    .children(tree_rail),
            )
            .into_any_element()
    }

    pub(super) fn code_workspace(
        &mut self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let _ = window;
        let stream_rail = crate::popover::list_rail_for(
            self,
            crate::popover::ListRailAccess {
                bar: |page: &mut Self| &mut page.review.stream_bar,
                list: |page: &Self| page.review.list.clone(),
            },
            "pr-code-scrollbar",
            theme,
            cx,
        );
        let wide = self.code_pane_width.is_some_and(|width| width >= WIDE_MIN);
        let loading = self.diff.is_none();
        let active = self.active_file();
        let file_count = self.parsed_diff().files.len();
        let all_folded = file_count > 0 && self.review.collapsed.len() == file_count;
        let diff = self.diff.clone();
        let measure = {
            let page = cx.weak_entity();
            gpui::canvas(
                move |bounds, window, cx| {
                    let width = f32::from(bounds.size.width);
                    window.defer(cx, move |_, cx| {
                        let _ = page.update(cx, |page, cx| {
                            if page
                                .code_pane_width
                                .is_none_or(|old| (old - width).abs() > 0.5)
                            {
                                page.code_pane_width = Some(width);
                                cx.notify();
                            }
                        });
                    });
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0()
        };
        let position = active.map_or(0, |file| file + 1);
        let toolbar = div()
            .id("pr-file-navigation")
            .debug_selector(|| "pr-file-navigation".into())
            .h(px(crate::surface_chrome::CONTROL_SIZE))
            .flex_none()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(4.0))
            .when(!wide, |el| {
                el.child(
                    action("pr-files", "Choose a changed file", theme)
                        .track_focus(&self.files_focus)
                        .aria_expanded(self.files_expanded)
                        .when(self.files_expanded, |el| el.bg(theme.glass_hover()))
                        .on_click(cx.listener(move |page, _, window, cx| {
                            page.toggle_files(cx);
                            if page.files_expanded {
                                window.focus(&page.file_search.read(cx).focus_handle(cx), cx);
                            }
                        })),
                )
            })
            .child(
                action("pr-previous-file", "Previous file", theme)
                    .when(position <= 1, |el| el.opacity(0.4))
                    .on_click(cx.listener(move |page, _, _, cx| {
                        if let Some(file) = page.active_file().filter(|file| *file > 0) {
                            page.select_code_file(file - 1, cx);
                        }
                    })),
            )
            .child(
                action("pr-next-file", "Next file", theme)
                    .when(position >= file_count, |el| el.opacity(0.4))
                    .on_click(cx.listener(move |page, _, _, cx| {
                        let next = page.active_file().map_or(0, |file| file + 1);
                        page.select_code_file(next, cx);
                    })),
            )
            .child(
                div()
                    .id("pr-file-position")
                    .debug_selector(|| "pr-file-position".into())
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .px(px(4.0))
                    .text_size(crate::typography::ui_rems(12.0))
                    .text_color(theme.text_muted)
                    .child(if loading {
                        "Loading changes…".to_owned()
                    } else if file_count == 0 {
                        "No changed files".to_owned()
                    } else {
                        format!("File {position} of {file_count}")
                    }),
            )
            .when(!self.review.agent_comments.is_empty(), |el| {
                let count = self.review.agent_comments.len();
                el.child(
                    widgets::ghost_action(theme)
                        .id("pr-send-comments")
                        .debug_selector(|| "pr-send-comments".into())
                        .role(gpui::Role::Button)
                        .tab_index(0)
                        .flex_none()
                        .cursor_pointer()
                        .gap(px(6.0))
                        .child(
                            icon(icons::CHAT_ROUND_LINE)
                                .size(px(14.0))
                                .text_color(theme.text_muted),
                        )
                        .child(format!("Send {} to agent", crate::comments::chip_label(count)))
                        .when(self.handoff_task.is_some(), |el| el.opacity(0.5))
                        .on_click(cx.listener(|page, _, window, cx| {
                            page.send_line_comments(window, cx)
                        })),
                )
            })
            .child(
                action(
                    "pr-fold-all",
                    if all_folded {
                        "Expand all files"
                    } else {
                        "Collapse all files"
                    },
                    theme,
                )
                .on_click(cx.listener(|page, _, _, cx| page.toggle_all_folds(cx))),
            )
            .child(
                action(
                    "pr-split",
                    if self.review.split {
                        "Show unified diff"
                    } else {
                        "Show split diff"
                    },
                    theme,
                )
                .aria_selected(self.review.split)
                .when(self.review.split, |el| el.bg(theme.glass_hover()))
                .on_click(cx.listener(|page, _, _, cx| page.toggle_split(cx))),
            )
            .child(
                action("pr-copy-patch", "Copy diff", theme).on_click(move |_, _, cx| {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                        diff.as_ref()
                            .map_or_else(String::new, |diff| diff.patch.clone()),
                    ));
                }),
            );
        let viewport = stream_viewport().map(|el| {
            if loading {
                el.child(crate::pull_request_skeleton::diff(
                    self.review.split,
                    cx.entity_id(),
                    theme,
                    cx,
                ))
            } else {
                el.child(crate::overscroll::overscroll(
                    "pr-code-overscroll",
                    crate::overscroll::OverscrollSource::List(self.review.list.clone()),
                    gpui::list(
                        self.review.list.clone(),
                        cx.processor(Self::render_code_row),
                    )
                    .size_full()
                    .with_sizing_behavior(gpui::ListSizingBehavior::Auto),
                ))
                .children(self.sticky_header(theme, cx))
                .children(stream_rail)
                // Code rows expose the shared horizontal plane while their
                // text is under the pointer. Keep the same gesture working
                // over gutters, headers, and the empty space between rows.
                // The list keeps every y delta; this only moves x, and skips
                // events a code viewport already applied (see Changes' rows).
                .on_scroll_wheel(cx.listener(|page, event: &gpui::ScrollWheelEvent, window, cx| {
                    if crate::changes::code_scrolled(event) {
                        return;
                    }
                    let delta = event.delta.pixel_delta(window.line_height());
                    let handle = &page.review.horizontal;
                    let offset = handle.offset();
                    let x = (offset.x + delta.x).clamp(-handle.max_offset().x, px(0.0));
                    if x != offset.x {
                        handle.set_offset(gpui::point(x, offset.y));
                        cx.notify();
                    }
                }))
                .on_hover(cx.listener(|page, hovered: &bool, _, cx| {
                    if page.review.stream_bar.set_list_hovered(*hovered) {
                        cx.notify();
                    }
                }))
            }
        });
        let editor = div()
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .pb(px(NAV_CLEARANCE))
            .child(toolbar)
            .child(stream_frame(theme, viewport))
            .when(!wide && self.files_expanded, |el| {
                el.child(
                    // Dismiss layer, then the picker anchored under the toolbar.
                    div()
                        .id("pr-file-picker-dismiss")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(|page, _, _, cx| {
                                page.files_expanded = false;
                                cx.notify();
                            }),
                        ),
                )
                .child(
                    div()
                        .id("pr-file-picker")
                        .debug_selector(|| "pr-file-picker".into())
                        .absolute()
                        .top(px(crate::surface_chrome::CONTROL_SIZE + 4.0))
                        .left_0()
                        .w(px(PICKER_WIDTH))
                        .max_w_full()
                        .h(px(PICKER_HEIGHT))
                        .max_h(gpui::relative(0.9))
                        .p(px(8.0))
                        .rounded(px(12.0))
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.surface_raised)
                        .shadow_lg()
                        .occlude()
                        .on_key_down(cx.listener(|page, event: &gpui::KeyDownEvent, window, cx| {
                            if event.keystroke.key == "escape" {
                                page.files_expanded = false;
                                window.focus(&page.files_focus, cx);
                                cx.stop_propagation();
                                cx.notify();
                            }
                        }))
                        .child(self.file_tree(active, false, theme, cx)),
                )
            });
        div()
            .id("pr-code-workspace")
            .debug_selector(|| "pr-code-workspace".into())
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .flex()
            .gap(px(WORKSPACE_GAP))
            .child(measure)
            .when(wide, |el| {
                el.child(
                    div()
                        .w(px(FILES_WIDTH))
                        .flex_none()
                        .h_full()
                        .min_h_0()
                        .child(self.file_tree(active, true, theme, cx)),
                )
            })
            .child(editor)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pull_request_split_pairs_preserve_hunks_files_and_missing_newlines() {
        let patch = "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1,3 +1,2 @@\n same\n-old\n-removed\n+new\n@@ -10 +9 @@\n-before\n\\ No newline at end of file\n+after\n\\ No newline at end of file\ndiff --git a/b.rs b/b.rs\n--- a/b.rs\n+++ b/b.rs\n@@ -0,0 +1 @@\n+added\n";
        let parsed = ParsedDiff::new(patch.into());
        let text = |side: Option<u32>| side.map(|i| parsed.rows[i as usize].text.as_ref());
        let first = parsed.pairs[0]
            .iter()
            .map(|(a, b)| (text(*a), text(*b)))
            .collect::<Vec<_>>();
        assert_eq!(
            first,
            vec![
                (Some("@@ -1,3 +1,2 @@"), Some("@@ -1,3 +1,2 @@")),
                (Some("same"), Some("same")),
                (Some("old"), Some("new")),
                (Some("removed"), None),
                (Some("@@ -10 +9 @@"), Some("@@ -10 +9 @@")),
                (Some("before"), Some("after")),
                (
                    Some("No newline at end of file"),
                    Some("No newline at end of file")
                ),
            ]
        );
        assert_eq!(parsed.pairs[1].len(), 2);
        assert_eq!(parsed.pairs[1][1].0, None);
        assert_eq!(text(parsed.pairs[1][1].1), Some("added"));
    }

    #[test]
    fn only_an_added_markdown_file_has_a_full_source() {
        let patch = "diff --git a/README.md b/README.md\nnew file mode 100644\n--- /dev/null\n+++ b/README.md\n@@ -0,0 +1,2 @@\n+# Title\n+body\n\
                     diff --git a/docs/a.md b/docs/a.md\n--- a/docs/a.md\n+++ b/docs/a.md\n@@ -1 +1 @@\n-old\n+new\n\
                     diff --git a/new.rs b/new.rs\n--- /dev/null\n+++ b/new.rs\n@@ -0,0 +1 @@\n+fn main() {}\n";
        let parsed = ParsedDiff::new(patch.to_owned());
        let source = |name: &str| {
            let file = parsed.files.iter().position(|(path, _)| path == name).unwrap();
            full_source(&parsed, file)
        };
        assert_eq!(source("README.md").as_deref(), Some("# Title\nbody"));
        assert_eq!(source("docs/a.md"), None);
        assert_eq!(source("new.rs"), None);
        // A modified one previews too (read at the head), a deleted one doesn't.
        let gone = ParsedDiff::new(
            "diff --git a/old.md b/old.md\ndeleted file mode 100644\n--- a/old.md\n+++ /dev/null\n@@ -1 +0,0 @@\n-bye\n".to_owned(),
        );
        let can = |diff: &ParsedDiff, name: &str| {
            previewable(diff, diff.files.iter().position(|(path, _)| path == name).unwrap())
        };
        assert!(can(&parsed, "README.md") && can(&parsed, "docs/a.md"));
        assert!(!can(&parsed, "new.rs") && !can(&gone, "old.md"));
    }

    #[test]
    fn pull_request_stream_keeps_every_file_and_folds_to_headers() {
        let patch = ["a.rs", "b.rs"]
            .iter()
            .map(|name| format!("diff --git a/{name} b/{name}\n--- a/{name}\n+++ b/{name}\n@@ -1 +1 @@\n-old\n+new\n"))
            .collect::<String>();
        let parsed = ParsedDiff::new(patch);
        assert_eq!(parsed.stats, vec![(1, 1), (1, 1)]);
        let order = ["crates/ui/build.rs", "crates/ui/assets/a.svg", "Cargo.toml", "crates/ui/Cargo.toml"]
            .iter()
            .map(|name| format!("diff --git a/{name} b/{name}\n--- a/{name}\n+++ b/{name}\n@@ -1 +1 @@\n-old\n+new\n"))
            .collect::<String>();
        let paths: Vec<_> = ParsedDiff::new(order)
            .files
            .iter()
            .map(|(path, _)| path.clone())
            .collect();
        assert_eq!(
            paths,
            [
                "Cargo.toml",
                "crates/ui/Cargo.toml",
                "crates/ui/build.rs",
                "crates/ui/assets/a.svg"
            ],
            "root files lead and each directory's files stay together"
        );
        let (rows, ranges) = stream(&parsed, false, &Default::default());
        assert_eq!(ranges, vec![0..4, 4..8]);
        assert_eq!(rows[0], StreamRow::File(0));
        assert_eq!(rows[4], StreamRow::File(1));
        assert_eq!(file_at(&ranges, 6), Some(1));
        let (rows, ranges) = stream(&parsed, true, &[0].into_iter().collect());
        assert_eq!(ranges, vec![0..1, 1..4]);
        assert_eq!(
            rows[1..],
            [
                StreamRow::File(1),
                StreamRow::Pair(1, 0),
                StreamRow::Pair(1, 1)
            ]
        );
    }

    #[test]
    fn pull_request_stream_shows_an_image_file_under_its_header() {
        let patch = concat!(
            "diff --git a/logo.png b/logo.png\nnew file mode 100644\nindex 0000000..1111111\n",
            "Binary files /dev/null and b/logo.png differ\n",
            "diff --git a/z.rs b/z.rs\n--- a/z.rs\n+++ b/z.rs\n@@ -1 +1 @@\n-old\n+new\n",
        );
        let parsed = ParsedDiff::new(patch.into());
        let (rows, _) = stream(&parsed, false, &Default::default());
        // Under the header and its New file notice.
        assert_eq!(rows[..3], [StreamRow::File(0), StreamRow::Row(1), StreamRow::Image(0)]);
        assert_eq!(rows.iter().filter(|r| matches!(r, StreamRow::Image(_))).count(), 1);
        // Folded, the picture goes with the rest of the file.
        let (rows, _) = stream(&parsed, true, &[0].into_iter().collect());
        assert_eq!(rows[..2], [StreamRow::File(0), StreamRow::File(1)]);
    }

    #[test]
    fn pull_request_tree_groups_files_under_their_directory() {
        let files: Vec<(String, usize)> = [
            "Cargo.toml",
            "crates/ui/src/a.rs",
            "crates/ui/src/b.rs",
            "docs/c.md",
        ]
        .iter()
        .map(|path| (path.to_string(), 0))
        .collect();
        assert_eq!(
            tree(&files, ""),
            vec![
                TreeEntry::File {
                    index: 0,
                    name: "Cargo.toml",
                    depth: 0
                },
                TreeEntry::Directory {
                    path: "crates/ui/src",
                    depth: 0
                },
                TreeEntry::File {
                    index: 1,
                    name: "a.rs",
                    depth: 1
                },
                TreeEntry::File {
                    index: 2,
                    name: "b.rs",
                    depth: 1
                },
                TreeEntry::Directory {
                    path: "docs",
                    depth: 0
                },
                TreeEntry::File {
                    index: 3,
                    name: "c.md",
                    depth: 1
                },
            ]
        );
        assert_eq!(
            tree(&files, "b.rs"),
            vec![
                TreeEntry::Directory {
                    path: "crates/ui/src",
                    depth: 0
                },
                TreeEntry::File {
                    index: 2,
                    name: "b.rs",
                    depth: 1
                },
            ]
        );
    }
}

#[cfg(all(test, target_os = "macos", feature = "pull-request-fixture"))]
mod corner_render_tests {
    use super::*;
    use crate::theme::Appearance;

    struct ViewportFixture {
        theme: Theme,
    }

    impl Render for ViewportFixture {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let theme = &self.theme;
            div()
                .size_full()
                .relative()
                // Two different backdrop colors expose any painted corner
                // cover, including one that happens to match the theme.
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .flex_col()
                        .child(div().flex_1().bg(gpui::rgb(0x305070)))
                        .child(div().flex_1().bg(gpui::rgb(0x705030))),
                )
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .p(px(16.0))
                        .bg(theme.glass())
                        .flex()
                        .flex_col()
                        .child(stream_frame(
                            theme,
                            stream_viewport()
                                .child(div().size_full().bg(gpui::rgb(0xff0000)))
                                // Model the full-width pinned header over the
                                // stream. Both layers must stay inside the frame.
                                .child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .left_0()
                                        .w_full()
                                        .h(px(30.0))
                                        .bg(gpui::rgb(0x0000ff)),
                                ),
                        )),
                )
        }
    }

    #[test]
    fn pull_request_stream_corners_preserve_the_actual_backdrop() {
        let mut cx = gpui::HeadlessAppContext::with_platform(
            Arc::new(gpui::NoopTextSystem),
            Arc::new(()),
            gpui_platform::current_headless_renderer,
        );
        for (name, appearance, surface, treatment) in [
            (
                "dark-frost",
                Appearance::Dark,
                0x181818,
                commutator_theme::SurfaceTreatment::Frosted,
            ),
            (
                "light-frost",
                Appearance::Light,
                0xeeeeee,
                commutator_theme::SurfaceTreatment::Frosted,
            ),
            (
                "dark-opaque",
                Appearance::Dark,
                0x181818,
                commutator_theme::SurfaceTreatment::Opaque,
            ),
            (
                "light-opaque",
                Appearance::Light,
                0xeeeeee,
                commutator_theme::SurfaceTreatment::Opaque,
            ),
        ] {
            let theme = Theme {
                appearance,
                surface: gpui::rgb(surface).into(),
                surface_treatment: treatment,
                ..match appearance {
                    Appearance::Dark => Theme::dark(),
                    Appearance::Light => Theme::light(),
                }
            };
            let window = cx
                .open_window(gpui::size(px(160.0), px(120.0)), |_, cx| {
                    cx.new(|_| ViewportFixture { theme })
                })
                .unwrap();
            cx.update_window(window.into(), |_, window, cx| window.draw(cx).clear())
                .unwrap();
            let image = cx.capture_screenshot(window.into()).unwrap();
            if let Ok(directory) = std::env::var("COMMUTATOR_PR_CORNER_CAPTURE_DIR") {
                image
                    .save(std::path::Path::new(&directory).join(format!("{name}.png")))
                    .unwrap();
            }
            let scale = image.width() as f32 / 160.0;
            let radius = CARD_RADIUS * scale;
            let inset = 16.0 * scale;
            for (corner_x, corner_y, dx, dy) in [
                (inset, inset, 1.0, 1.0),
                (image.width() as f32 - inset, inset, -1.0, 1.0),
                (inset, image.height() as f32 - inset, 1.0, -1.0),
                (
                    image.width() as f32 - inset,
                    image.height() as f32 - inset,
                    -1.0,
                    -1.0,
                ),
            ] {
                for y in 0..radius as u32 {
                    for x in 0..radius as u32 {
                        let distance = ((radius - x as f32 - 0.5).powi(2)
                            + (radius - y as f32 - 0.5).powi(2))
                        .sqrt();
                        if distance < radius + 2.0 * scale {
                            continue;
                        }
                        let x = (corner_x + dx * (x as f32 + 0.5)).floor() as u32;
                        let y = (corner_y + dy * (y as f32 + 0.5)).floor() as u32;
                        let pixel = image.get_pixel(x, y).0;
                        let backdrop = image.get_pixel((8.0 * scale) as u32, y).0;
                        assert!(
                            pixel.iter().zip(backdrop).all(|(a, b)| a.abs_diff(b) <= 1),
                            "{name}: corner ({x}, {y}) is {pixel:?}, backdrop is {backdrop:?}"
                        );
                    }
                }
            }
            // Ensure this is testing visible content, not an empty frame.
            assert_eq!(
                image
                    .get_pixel((80.0 * scale) as u32, (30.0 * scale) as u32)
                    .0[..3],
                [0, 0, 255]
            );
            assert_eq!(
                image
                    .get_pixel((80.0 * scale) as u32, (80.0 * scale) as u32)
                    .0[..3],
                [255, 0, 0]
            );
        }
    }
}
