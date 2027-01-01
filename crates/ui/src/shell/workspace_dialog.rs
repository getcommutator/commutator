//! New workspace / Edit workspace: its tile and name on top, as they will
//! look, then its colour and mark, then the projects to tick.
//!
//! The keyboard does it all: Enter in the name saves, Tab goes to the project
//! search and back, and there the arrows move, Enter ticks and ⌘Enter saves.

use super::*;
use crate::composer::{Down, MentionTab, Up};
use crate::settings::SidebarWorkspace;
use commutator_proto::view::project_key;
use std::collections::HashSet;
use unicode_segmentation::UnicodeSegmentation as _;

/// The marks to pick from; a workspace without one wears its name's first letter.
const MARKS: [&str; 19] = [
    icons::HOME,
    icons::CODE,
    icons::TERMINAL,
    icons::GLOBE,
    icons::CLOUD,
    icons::HARD_DRIVE,
    icons::SMARTPHONE,
    icons::LAPTOP,
    icons::BOT,
    icons::CHAT_ROUND_LINE,
    icons::LUCIDE_USERS,
    icons::LUCIDE_LAYERS,
    icons::LUCIDE_LIGHTBULB,
    icons::MAGIC_STICK_3,
    icons::STAR,
    icons::WALLET,
    icons::GALLERY,
    icons::CALENDAR,
    icons::ACTION_TEST,
];
const MARKS_PER_ROW: usize = 10;
const ROW_HEIGHT: f32 = 34.0;
/// With fewer projects than this, all of them show and need no search.
const SEARCH_FROM: usize = 5;

pub(super) struct WorkspaceDialog {
    /// The workspace edited; `None` for a new one.
    id: Option<String>,
    pub(super) name: Entity<ComposerInput>,
    pub(super) search: Entity<ComposerInput>,
    icon: Option<String>,
    color: Option<u8>,
    /// The project keys ticked.
    pub(super) projects: HashSet<String>,
    /// Those ticked when it opened. They list first, and stay there unticked,
    /// so no row moves under the pointer.
    first: HashSet<String>,
    /// The arrows' row, while the search has the focus.
    highlighted: usize,
    scroll: gpui::ScrollHandle,
    focus_pending: bool,
    _events: [Subscription; 2],
}

/// One project to tick.
pub(super) struct ProjectRow {
    key: String,
    pub(super) name: String,
    /// Which one it is, among those of its name.
    suffix: Option<String>,
    /// A checkout, for its icon.
    space: commutator_proto::Space,
    /// The other workspace it is in, unless that's the first.
    other: Option<usize>,
}

/// A workspace's own colour, or the accent.
pub(super) fn workspace_tone(color: Option<u8>, theme: &Theme) -> gpui::Hsla {
    color.map_or(theme.accent, |ix| project_icon::tone(ix.into(), theme))
}

/// The name's first letter, or the emoji it starts with.
pub(super) fn letter(name: &str) -> String {
    name.trim().graphemes(true).next().unwrap_or("?").to_uppercase()
}

/// A workspace's mark: the icon picked, or its name's first letter in the
/// parent's text size.
pub(super) fn workspace_mark(icon_path: Option<&str>, name: &str, size: f32, color: gpui::Hsla) -> AnyElement {
    match MARKS.iter().find(|path| Some(**path) == icon_path) {
        Some(path) => icon(*path).size(px(size)).text_color(color).into_any_element(),
        None => div().text_color(color).child(letter(name)).into_any_element(),
    }
}

impl Shell {
    /// Edit `id`, or make a new workspace, with `project` (a space id) ticked.
    pub(super) fn open_workspace_dialog(
        &mut self,
        id: Option<String>,
        project: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        self.workspaces.menu = None;
        let edited = id
            .as_deref()
            .and_then(|id| self.workspace_ix(id))
            .map(|ix| (ix, self.settings.sidebar_workspaces[ix].clone()));
        let projects: HashSet<String> = {
            let state = self.state.read(cx);
            let held = |space: &&commutator_proto::Space| match &edited {
                Some((ix, workspace)) => *ix > 0 && workspace.spaces.contains(&space.id),
                None => project == Some(space.id.as_str()),
            };
            state.spaces.iter().filter(held).map(project_key).collect()
        };
        let color = match &edited {
            Some((_, workspace)) => workspace.color,
            // A new one takes a colour no other has; the palette's first is grey.
            None => (1..project_icon::TONES as u8)
                .find(|color| {
                    let used = &self.settings.sidebar_workspaces;
                    !used.iter().any(|workspace| workspace.color == Some(*color))
                })
                .or(Some(1)),
        };
        let name = cx.new(|cx| {
            ComposerInput::new("Workspace name", cx)
                .with_single_line()
                .with_text_metrics(18.0, 26.0)
        });
        if let Some((_, workspace)) = &edited {
            name.update(cx, |input, cx| {
                input.set_text(workspace.name.clone(), cx);
                input.select_all_text(cx);
            });
        }
        let search = cx.new(|cx| {
            ComposerInput::new("Find a project", cx)
                .with_single_line()
                .with_text_metrics(13.0, 18.0)
        });
        let events = [
            cx.subscribe(&name, |this: &mut Shell, _, event, cx| match event {
                ComposerInputEvent::Submitted | ComposerInputEvent::ModifiedSubmitted => {
                    this.submit_workspace_dialog(cx)
                }
                // The tile's letter and the button follow the name.
                ComposerInputEvent::Edited => cx.notify(),
                _ => {}
            }),
            cx.subscribe(&search, |this: &mut Shell, search, event, cx| match event {
                ComposerInputEvent::Submitted => {
                    let rows = this.workspace_project_rows(cx);
                    let Some(dialog) = this.workspaces.dialog.as_mut() else {
                        return;
                    };
                    if let Some(row) = rows.into_iter().nth(dialog.highlighted) {
                        dialog.toggle(row.key);
                        // The next word typed looks for the next project.
                        search.update(cx, |search, cx| search.select_all_text(cx));
                        cx.notify();
                    }
                }
                ComposerInputEvent::ModifiedSubmitted => this.submit_workspace_dialog(cx),
                ComposerInputEvent::Edited => {
                    if let Some(dialog) = this.workspaces.dialog.as_mut() {
                        dialog.highlighted = 0;
                        dialog.scroll.scroll_to_item(0);
                    }
                    cx.notify();
                }
                _ => {}
            }),
        ];
        self.workspaces.dialog = Some(WorkspaceDialog {
            id,
            name,
            search,
            icon: edited.and_then(|(_, workspace)| workspace.icon),
            color,
            first: projects.clone(),
            projects,
            highlighted: 0,
            scroll: gpui::ScrollHandle::new(),
            focus_pending: true,
            _events: events,
        });
        cx.notify();
    }

    pub(super) fn submit_workspace_dialog(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = &self.workspaces.dialog else {
            return;
        };
        let name = dialog.name.read(cx).text().trim().to_string();
        if name.is_empty() {
            return; // the field is still there to fill in
        }
        let state = self.state.read(cx);
        let ids: Vec<String> = state
            .spaces
            .iter()
            .filter(|space| dialog.projects.contains(&project_key(space)))
            .map(|space| space.id.clone())
            .collect();
        let Some(dialog) = self.workspaces.dialog.take() else {
            return;
        };
        let workspaces = &mut self.settings.sidebar_workspaces;
        let ix = match &dialog.id {
            Some(id) => workspaces.iter().position(|workspace| workspace.id == *id),
            None => {
                let new = |name: &str| SidebarWorkspace {
                    id: uuid::Uuid::new_v4().to_string(),
                    name: name.to_owned(),
                    ..Default::default()
                };
                // The first one made leaves the rest a workspace too.
                if workspaces.is_empty() {
                    workspaces.push(new("Main"));
                }
                workspaces.push(new(&name));
                Some(workspaces.len() - 1)
            }
        };
        if let Some(ix) = ix {
            let workspace = &mut workspaces[ix];
            workspace.name = name;
            workspace.icon = dialog.icon;
            workspace.color = dialog.color;
            workspace.spaces.clear();
            self.move_to_workspace(ids, ix, cx);
            if dialog.id.is_none() {
                self.show_workspace(ix, cx);
            }
        }
        self.schedule_save(cx);
        cx.notify();
    }

    /// The projects the search leaves: the workspace's own, then those in
    /// none, then those it would take from another.
    pub(super) fn workspace_project_rows(&self, cx: &App) -> Vec<ProjectRow> {
        let Some(dialog) = &self.workspaces.dialog else {
            return Vec::new();
        };
        let query = dialog.search.read(cx).text().trim().to_lowercase();
        let state = self.state.read(cx);
        let projects = state.projects();
        let named: Vec<_> = projects
            .iter()
            .map(|members| (state.representative_space(members[0]).display_name(), members[0]))
            .collect();
        let mut rows: Vec<ProjectRow> = named
            .iter()
            .filter(|(name, _)| name.to_lowercase().contains(&query))
            .map(|(name, space)| {
                let ix = self.workspace_ix_of(Some(&space.id), cx);
                let workspace = self.settings.sidebar_workspaces.get(ix);
                ProjectRow {
                    key: project_key(space),
                    name: name.to_string(),
                    suffix: spaces::project_suffix(&named, name, space, state),
                    space: (*space).clone(),
                    other: workspace
                        .filter(|other| ix > 0 && Some(&other.id) != dialog.id.as_ref())
                        .map(|_| ix),
                }
            })
            .collect();
        rows.sort_by_key(|row| (!dialog.first.contains(&row.key), row.other.is_some()));
        rows
    }

    fn move_workspace_highlight(&mut self, delta: isize, cx: &mut Context<Self>) {
        let count = self.workspace_project_rows(cx).len() as isize;
        if let Some(dialog) = self.workspaces.dialog.as_mut()
            && count > 0
        {
            dialog.highlighted = (dialog.highlighted as isize + delta).rem_euclid(count) as usize;
            dialog.scroll.scroll_to_item(dialog.highlighted);
            cx.notify();
        }
    }

    pub(super) fn render_workspace_dialog(
        &mut self,
        theme: &Theme,
        viewport: gpui::Size<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let dialog = self.workspaces.dialog.as_mut()?;
        if std::mem::take(&mut dialog.focus_pending) {
            window.focus(&dialog.name.focus_handle(cx), cx);
        }
        let dialog = self.workspaces.dialog.as_ref()?;
        let editing = dialog.id.clone();
        // The first workspace has no list of its own to edit.
        let first = editing.as_deref().is_some_and(|id| self.workspace_ix(id) == Some(0));
        let total = self.state.read(cx).projects().len();
        let tone = workspace_tone(dialog.color, theme);
        let name = dialog.name.read(cx).text().trim().to_string();
        let ready = !name.is_empty();
        let summary = match dialog.projects.len() {
            _ if first => "Every project that isn’t in another workspace".to_string(),
            _ if total == 0 => "Its projects can be added later".to_string(),
            0 => "Pick its projects below".to_string(),
            count => {
                let rest = if self.settings.sidebar_workspaces.is_empty() && count < total {
                    ", the rest stay in Main"
                } else {
                    ""
                };
                format!("{count} {}{rest}", if count == 1 { "project" } else { "projects" })
            }
        };

        let hero = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(14.0))
            .child(
                div()
                    .flex_none()
                    .size(px(56.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(14.0))
                    .bg(tone.opacity(0.16))
                    .border_1()
                    .border_color(tone.opacity(0.28))
                    .text_size(crate::typography::ui_rems(24.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(workspace_mark(
                        dialog.icon.as_deref(),
                        if ready { &name } else { "W" },
                        26.0,
                        if ready || dialog.icon.is_some() { tone } else { tone.opacity(0.45) },
                    )),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(dialog.name.clone())
                    .child(
                        div()
                            .text_size(crate::typography::ui_rems(12.0))
                            .text_color(theme.text_muted)
                            .truncate()
                            .child(summary),
                    ),
            );

        let card = popover::dialog_card(theme)
            .id("workspace-dialog-card")
            .role(gpui::Role::Dialog)
            .aria_label(if editing.is_some() { "Edit workspace" } else { "New workspace" })
            .w(px(440.0))
            .gap(px(16.0))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.workspaces.dialog = None;
                    cx.notify();
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(move |this, _: &MentionTab, window, cx| {
                if let Some(dialog) = &this.workspaces.dialog
                    && !first
                    && total >= SEARCH_FROM
                {
                    let (name, search) = (dialog.name.focus_handle(cx), dialog.search.focus_handle(cx));
                    let to = if search.is_focused(window) { name } else { search };
                    window.focus(&to, cx);
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(hero)
            .children(self.render_workspace_look(&name, tone, theme, cx))
            .when(!first && total > 0, |card| {
                card.children(self.render_workspace_projects(total, tone, theme, window, cx))
            })
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .when_some(editing.clone().filter(|_| !first), |footer, id| {
                        footer.child(
                            popover::btn_ghost(theme, "Remove workspace", "workspace-remove")
                                .id("workspace-remove")
                                .ml(px(-12.0))
                                .text_color(theme.danger)
                                .tooltip(crate::settings::widgets::text_tooltip_above(
                                    "Its projects go back to the first workspace",
                                ))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.workspaces.dialog = None;
                                    this.remove_workspace(&id, cx);
                                })),
                        )
                    })
                    .child(div().flex_1())
                    .child(
                        popover::btn_ghost(theme, "Cancel", "workspace-cancel")
                            .id("workspace-cancel")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.workspaces.dialog = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        div().when(!ready, |el| el.opacity(0.35)).child(
                            popover::btn_primary(
                                theme,
                                if editing.is_some() { "Save" } else { "Create workspace" },
                            )
                            .id("workspace-save")
                            .on_click(cx.listener(|this, _, _, cx| this.submit_workspace_dialog(cx))),
                        ),
                    ),
            )
            .into_any_element();
        Some(popover::modal("workspace-dialog", viewport, card))
    }

    /// The colours, and the marks in the colour picked.
    fn render_workspace_look(
        &self,
        name: &str,
        tone: gpui::Hsla,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let dialog = self.workspaces.dialog.as_ref()?;
        let hover = theme.glass_hover();
        let swatches = (0..project_icon::TONES as u8).map(|color| {
            let on = dialog.color == Some(color);
            let fill = workspace_tone(Some(color), theme);
            div()
                .id(SharedString::from(format!("workspace-color-{color}")))
                .role(gpui::Role::RadioButton)
                .aria_label(format!("Color {}", color + 1))
                .aria_toggled(if on { gpui::Toggled::True } else { gpui::Toggled::False })
                .size(px(26.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .border_2()
                .border_color(if on { fill } else { gpui::transparent_black() })
                .when(!on, |el| el.hover(move |el| el.border_color(fill.opacity(0.35))))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(dialog) = this.workspaces.dialog.as_mut() {
                        dialog.color = Some(color);
                        cx.notify();
                    }
                }))
                .child(div().size(px(16.0)).rounded_full().bg(fill))
                .into_any_element()
        });
        let marks: Vec<AnyElement> = std::iter::once(None)
            .chain(MARKS.into_iter().map(Some))
            .map(|path| {
                let on = dialog.icon.as_deref().filter(|icon| MARKS.contains(icon)) == path;
                let label = path.map_or("letter", |path| {
                    path.trim_start_matches("icons/").trim_end_matches(".svg")
                });
                div()
                    .id(SharedString::from(format!("workspace-mark-{label}")))
                    .role(gpui::Role::RadioButton)
                    .aria_label(label.to_string())
                    .aria_toggled(if on { gpui::Toggled::True } else { gpui::Toggled::False })
                    .size(px(32.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(8.0))
                    .text_size(crate::typography::ui_rems(14.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .when(on, |el| el.bg(tone.opacity(0.18)))
                    .when(!on, |el| el.hover(move |el| el.bg(hover)))
                    .when(path.is_none(), |el| {
                        el.tooltip(crate::settings::widgets::text_tooltip_above(
                            "The name’s first letter, or the emoji it starts with",
                        ))
                    })
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(dialog) = this.workspaces.dialog.as_mut() {
                            dialog.icon = path.map(str::to_owned);
                            cx.notify();
                        }
                    }))
                    .child(workspace_mark(
                        path,
                        if name.is_empty() { "W" } else { name },
                        17.0,
                        if on { tone } else { theme.text_muted },
                    ))
                    .into_any_element()
            })
            .collect();
        let mut marks = marks.into_iter();
        let rows = (0..MARKS.len().div_ceil(MARKS_PER_ROW)).map(|_| {
            div()
                .flex()
                .flex_row()
                .justify_between()
                .children(marks.by_ref().take(MARKS_PER_ROW).collect::<Vec<_>>())
                .into_any_element()
        });
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(div().flex().flex_row().justify_between().px(px(3.0)).children(swatches))
                .child(div().flex().flex_col().gap(px(4.0)).children(rows))
                .into_any_element(),
        )
    }

    fn render_workspace_projects(
        &self,
        total: usize,
        tone: gpui::Hsla,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let dialog = self.workspaces.dialog.as_ref()?;
        let searching = dialog.search.focus_handle(cx).is_focused(window);
        let found = self.workspace_project_rows(cx);
        let none = found.is_empty();
        let rows: Vec<AnyElement> = found
            .into_iter()
            .enumerate()
            .map(|(ix, row)| {
                let on = dialog.projects.contains(&row.key);
                let id = SharedString::from(format!("workspace-project-{}", row.key));
                let other = row.other.map(|ix| &self.settings.sidebar_workspaces[ix]);
                popover::picker_row(theme, false, searching && ix == dialog.highlighted, id.clone())
                    .id(id)
                    .flex_none()
                    .h(px(ROW_HEIGHT))
                    .gap(px(10.0))
                    .role(gpui::Role::CheckBox)
                    .aria_label(row.name.clone())
                    .aria_toggled(if on { gpui::Toggled::True } else { gpui::Toggled::False })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(dialog) = this.workspaces.dialog.as_mut() {
                            dialog.highlighted = ix;
                            dialog.toggle(row.key.clone());
                            cx.notify();
                        }
                    }))
                    .child(
                        div()
                            .flex_none()
                            .size(px(16.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(5.0))
                            .border_1()
                            .border_color(if on { tone } else { crate::theme::hairline(0.22) })
                            .when(on, |el| {
                                el.bg(tone)
                                    .child(icon(icons::CHECK).size(px(12.0)).text_color(theme.on_solid))
                            }),
                    )
                    .child(self.render_space_icon(&row.space, 16.0, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_row()
                            .gap(px(6.0))
                            .child(div().min_w_0().truncate().child(row.name))
                            .children(row.suffix.map(|suffix| {
                                div().flex_none().text_color(theme.text_faint).child(suffix)
                            })),
                    )
                    .children(other.map(|other| {
                        let color = workspace_tone(other.color, theme).opacity(0.8);
                        div()
                            .flex_none()
                            .max_w(px(150.0))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(5.0))
                            .text_size(crate::typography::ui_rems(12.0))
                            .text_color(if on { theme.text_muted } else { theme.text_faint })
                            // Ticked, it leaves the workspace it is in.
                            .when(on, |el| el.child("moves from"))
                            .children(
                                other.icon.is_some().then(|| {
                                    workspace_mark(other.icon.as_deref(), &other.name, 12.0, color)
                                }),
                            )
                            .child(div().min_w_0().truncate().child(other.name.clone()))
                    }))
                    .into_any_element()
            })
            .collect();
        Some(
            div()
                .p(px(popover::CARD_INSET))
                .rounded(px(12.0))
                .border_1()
                .border_color(crate::theme::hairline(0.08))
                .bg(crate::theme::ink(0.03))
                .flex()
                .flex_col()
                .when(total >= SEARCH_FROM, |list| {
                    list.capture_action(cx.listener(|this, _: &Up, _, cx| {
                        this.move_workspace_highlight(-1, cx);
                        cx.stop_propagation();
                    }))
                    .capture_action(cx.listener(|this, _: &Down, _, cx| {
                        this.move_workspace_highlight(1, cx);
                        cx.stop_propagation();
                    }))
                    .child(popover::search_input_frame(
                        theme,
                        dialog.search.clone().into_any_element(),
                    ))
                })
                .child(
                    div()
                        .id("workspace-projects")
                        // Half a row shows there are more.
                        .max_h(px(ROW_HEIGHT * 6.5))
                        .when(total > 6, |el| el.h(px(ROW_HEIGHT * 6.5)))
                        .overflow_y_scroll()
                        .track_scroll(&dialog.scroll)
                        .flex()
                        .flex_col()
                        .children(rows)
                        .when(none, |el| {
                            el.child(
                                div()
                                    .py(px(10.0))
                                    .text_center()
                                    .text_size(crate::typography::ui_rems(13.0))
                                    .text_color(theme.text_faint)
                                    .child("No project by that name"),
                            )
                        }),
                )
                .into_any_element(),
        )
    }
}

impl WorkspaceDialog {
    fn toggle(&mut self, key: String) {
        if !self.projects.remove(&key) {
            self.projects.insert(key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mark_is_the_first_letter_or_emoji() {
        assert_eq!(letter("🚀 Work"), "🚀");
        assert_eq!(letter(" work"), "W");
        assert_eq!(letter(""), "?");
    }
}
