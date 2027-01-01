//! Sidebar workspaces, as Shepherd's places (Arc's spaces): the projects split
//! into named sets, one shown at a time, a bar of their marks under the
//! sidebar, and a two-finger swipe to the next or last.
//!
//! Every project is in exactly one: the first workspace holds whatever the
//! others don't list. The sidebar's lists all read
//! [`AppState::project_filter`](crate::state::AppState::project_filter), which
//! is narrowed to the workspace's [`ProjectScope`]. Only the sidebar changes
//! with the workspace: the open chat stays, and opening a chat of another
//! workspace (search, a notification) brings its workspace along.

use super::*;
use crate::settings::SidebarWorkspace;
use crate::state::ProjectScope;
use commutator_proto::{ChatIndicator, view::project_key};
use gpui::{DispatchPhase, HitboxBehavior, ScrollDelta, ScrollWheelEvent, TouchPhase};
use std::collections::HashSet;
use std::time::Instant;
use unicode_segmentation::UnicodeSegmentation as _;

/// Past this a swipe goes to the next workspace when the fingers lift; short
/// of it, the list springs back.
const SWIPE_COMMIT: f32 = 60.0;
/// Phase-less moves closer than this after a swipe are its momentum.
const MOMENTUM_GAP: Duration = Duration::from_millis(120);
const SPRING_DURATION: Duration = Duration::from_millis(240);
const MARK_SIZE: f32 = 30.0;
/// One mark and the gap after it in the bar.
const MARK_STEP: f32 = 34.0;

#[derive(Default)]
pub(super) struct Workspaces {
    swipe: Option<Swipe>,
    /// When the last event of a finished swipe's momentum came.
    momentum: Option<Instant>,
    slide: Option<Slide>,
    /// A neighbour's rows are being drawn, not the workspace shown.
    pub(super) preview: bool,
    /// A mark's context menu: (workspace id, window position).
    pub(super) menu: Option<(String, Point<Pixels>)>,
    pub(super) dialog: Option<WorkspaceDialog>,
}

/// A two-finger swipe over the sidebar, from its first event to its last.
#[derive(Default)]
struct Swipe {
    /// Decided by the first clear movement: across, or down the list.
    across: Option<bool>,
    travel: f32,
}

/// The list springing home from `from` px, beside the workspace it left.
struct Slide {
    from: f32,
    at: Instant,
    left: Option<Beside>,
}

/// The workspace a slide leaves, by its id and scroll offset.
struct Beside {
    id: String,
    scroll: f32,
}

/// New workspace… (`id` is `None`) or Edit….
pub(super) struct WorkspaceDialog {
    id: Option<String>,
    name: Entity<ComposerInput>,
    /// The project keys checked.
    projects: HashSet<String>,
    focus_pending: bool,
    _events: Subscription,
}

/// Shepherd's: a spring damped just short of no overshoot, 0 to 1 over `t`.
fn spring(t: f32) -> f32 {
    if t >= 1.0 {
        return 1.0;
    }
    let (zeta, omega) = (0.85f32, 14.0f32);
    let damped = omega * (1.0 - zeta * zeta).sqrt();
    1.0 - (-zeta * omega * t).exp()
        * ((damped * t).cos() + zeta * omega / damped * (damped * t).sin())
}

/// The list's offset under the fingers: most of the way to the next workspace
/// with them, then (or at once, with none next) against a growing pull.
fn swipe_offset(travel: f32, width: f32, has_next: bool) -> f32 {
    let reach = if has_next { width * 0.85 } else { 0.0 };
    let over = (travel.abs() - reach).max(0.0);
    travel.signum()
        * (travel.abs().min(reach) + (1.0 - 1.0 / (over * 0.4 / width + 1.0)) * width)
}

/// A workspace's mark: its name's first letter, or the emoji it starts with.
fn mark(name: &str) -> String {
    name.trim()
        .graphemes(true)
        .next()
        .unwrap_or("?")
        .to_uppercase()
}

fn scope_of(workspaces: &[SidebarWorkspace], ix: usize) -> ProjectScope {
    match workspaces.get(ix) {
        Some(workspace) if ix > 0 => ProjectScope::Only(workspace.spaces.clone()),
        _ => ProjectScope::Except(
            workspaces
                .iter()
                .skip(1)
                .flat_map(|workspace| workspace.spaces.iter().cloned())
                .collect(),
        ),
    }
}

fn active_ix(settings: &crate::settings::UiSettings) -> usize {
    settings
        .active_workspace
        .as_ref()
        .and_then(|id| {
            settings
                .sidebar_workspaces
                .iter()
                .position(|workspace| workspace.id == *id)
        })
        .unwrap_or(0)
}

/// What the lists of the workspace shown are narrowed to.
pub(super) fn shown_scope(settings: &crate::settings::UiSettings) -> ProjectScope {
    scope_of(&settings.sidebar_workspaces, active_ix(settings))
}

impl Shell {
    fn has_workspaces(&self) -> bool {
        self.settings.sidebar_workspaces.len() > 1
    }

    pub(super) fn active_workspace_ix(&self) -> usize {
        active_ix(&self.settings)
    }

    fn workspace_ix(&self, id: &str) -> Option<usize> {
        self.settings
            .sidebar_workspaces
            .iter()
            .position(|workspace| workspace.id == id)
    }

    /// The workspace a project is in, by one of its space ids.
    pub(super) fn workspace_ix_of(&self, space_id: Option<&str>, cx: &App) -> usize {
        let workspaces = &self.settings.sidebar_workspaces;
        let state = self.state.read(cx);
        (1..workspaces.len())
            .find(|ix| state.in_scope(&scope_of(workspaces, *ix))(space_id))
            .unwrap_or(0)
    }

    /// Every space id of `space_id`'s project: a workspace lists them all, so
    /// it keeps the project when one checkout goes.
    pub(super) fn project_space_ids(&self, space_id: &str, cx: &App) -> Vec<String> {
        let state = self.state.read(cx);
        state.space_row(space_id).map_or_else(
            || vec![space_id.to_owned()],
            |space| {
                state
                    .project_members(space)
                    .into_iter()
                    .map(|member| member.id.clone())
                    .collect()
            },
        )
    }

    /// Narrow the sidebar's lists to the workspace shown.
    pub(super) fn sync_project_scope(&mut self, cx: &mut Context<Self>) {
        let scope = shown_scope(&self.settings);
        self.state.update(cx, |state, _| state.project_scope = scope);
        // A filter on a project that isn't here would empty the list.
        if let Some(filter) = self.settings.space_filter.clone() {
            let state = self.state.read(cx);
            let space = (filter != crate::state::NO_PROJECT_FILTER).then_some(filter.as_str());
            if !state.in_scope(&state.project_scope)(space) {
                self.settings.space_filter = None;
            }
        }
        // The rows of another list: nothing to glide from.
        self.sidebar_prev_order.clear();
        self.sidebar_resort.clear();
        self.sidebar_new_keys.clear();
    }

    /// Show workspace `ix`, sliding in from its side of the bar.
    fn show_workspace(&mut self, ix: usize, cx: &mut Context<Self>) {
        let width = self.sidebar_content_width();
        let from = if ix > self.active_workspace_ix() { width } else { -width };
        self.land_workspace(ix, from, cx);
    }

    fn land_workspace(&mut self, ix: usize, from: f32, cx: &mut Context<Self>) {
        let active = self.active_workspace_ix();
        let workspaces = &self.settings.sidebar_workspaces;
        let (Some(to), Some(left)) = (workspaces.get(ix), workspaces.get(active)) else {
            return;
        };
        if ix == active {
            return;
        }
        let (to, left) = (to.id.clone(), left.id.clone());
        self.cancel_pinned_session_drag(cx);
        self.cancel_sidebar_session_transfer(cx);
        self.dismiss_session_card(cx);
        self.workspaces.swipe = None;
        self.workspaces.slide = (!self.reduced_motion).then(|| Slide {
            from,
            at: Instant::now(),
            left: Some(Beside {
                id: left,
                scroll: f32::from(self.sidebar_scroll.offset().y),
            }),
        });
        self.sidebar_scroll.set_offset(gpui::point(px(0.0), px(0.0)));
        self.settings.active_workspace = Some(to);
        self.sync_project_scope(cx);
        if self.state.read(cx).selected_chat.is_none() {
            self.state
                .update(cx, |state, cx| state.keep_canvas_in_scope(cx));
        }
        self.schedule_save(cx);
        cx.notify();
    }

    /// Show the workspace a project is in.
    pub(super) fn follow_workspace(&mut self, space_id: Option<&str>, cx: &mut Context<Self>) {
        if self.has_workspaces() {
            let ix = self.workspace_ix_of(space_id, cx);
            self.show_workspace(ix, cx);
        }
    }

    pub(super) fn follow_workspace_of_chat(&mut self, chat_id: &str, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        // Until the spaces land, a project can't be told from none.
        if !state.spaces_synced {
            return;
        }
        if chat_id.is_empty() {
            return; // the new-chat canvas
        }
        let space = match state.chats.iter().find(|chat| chat.id == chat_id) {
            Some(chat) => chat.space_id.clone(),
            // Just sent off the canvas, its row not here yet: in its project.
            None => state.selected_space_row().map(|space| space.id.clone()),
        };
        self.follow_workspace(space.as_deref(), cx);
    }

    /// The open chat changed: its workspace comes along.
    pub(super) fn follow_chat_workspace(&mut self, cx: &mut Context<Self>) {
        let chat_id = self.active_chat.clone();
        self.follow_workspace_of_chat(&chat_id, cx);
    }

    /// Put a project's spaces in workspace `ix`, out of any other.
    pub(super) fn move_to_workspace(
        &mut self,
        ids: Vec<String>,
        ix: usize,
        cx: &mut Context<Self>,
    ) {
        if !self.has_workspaces() {
            return;
        }
        for workspace in &mut self.settings.sidebar_workspaces {
            workspace.spaces.retain(|id| !ids.contains(id));
        }
        if ix > 0
            && let Some(workspace) = self.settings.sidebar_workspaces.get_mut(ix)
        {
            workspace.spaces.extend(ids);
        }
        self.sync_project_scope(cx);
        self.schedule_save(cx);
        cx.notify();
    }

    /// Its projects go back to the first workspace, which can't be removed.
    fn remove_workspace(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(ix) = self.workspace_ix(id).filter(|ix| *ix > 0) else {
            return;
        };
        if ix == self.active_workspace_ix() {
            self.show_workspace(0, cx);
        }
        self.settings.sidebar_workspaces.remove(ix);
        // The slide can't draw the one gone.
        self.workspaces.slide = None;
        self.sync_project_scope(cx);
        self.schedule_save(cx);
        cx.notify();
    }

    // ---- swipe ----

    /// The workspace a swipe of `travel` goes to: fingers to the left bring
    /// the next one, as in Arc.
    fn swipe_neighbour(&self, travel: f32) -> Option<usize> {
        let at = self.active_workspace_ix();
        let to = if travel < 0.0 { at + 1 } else { at.checked_sub(1)? };
        (to < self.settings.sidebar_workspaces.len()).then_some(to)
    }

    /// Takes sideways trackpad travel over what it's the first child of. In
    /// the capture phase, so the list under it doesn't scroll along; `Started`
    /// and `Ended` pass, which the list's rubber band counts on.
    pub(super) fn workspace_swipe_region(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let shell = cx.entity().downgrade();
        gpui::canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |_, hitbox, window, _| {
                window.on_mouse_event(move |event: &ScrollWheelEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture && hitbox.should_handle_scroll(window) {
                        shell
                            .update(cx, |shell, cx| shell.workspace_scroll(event, cx))
                            .ok();
                    }
                });
            },
        )
        .absolute()
        .inset_0()
    }

    fn workspace_scroll(&mut self, event: &ScrollWheelEvent, cx: &mut Context<Self>) {
        let ScrollDelta::Pixels(delta) = event.delta else {
            return;
        };
        if !self.has_workspaces() {
            return;
        }
        let (dx, dy) = (f32::from(delta.x), f32::from(delta.y));
        match event.touch_phase {
            TouchPhase::Started => {
                self.workspaces.momentum = None;
                self.workspaces.swipe = (!cx.has_active_drag()).then(Swipe::default);
            }
            TouchPhase::Moved => {
                let Some(swipe) = self.workspaces.swipe.as_mut() else {
                    if self
                        .workspaces
                        .momentum
                        .is_some_and(|last| last.elapsed() < MOMENTUM_GAP)
                    {
                        self.workspaces.momentum = Some(Instant::now());
                        cx.stop_propagation();
                    }
                    return;
                };
                if swipe.across.is_none() && dx.hypot(dy) > 2.0 {
                    swipe.across = Some(dx.abs() > dy.abs() * 1.5);
                }
                if swipe.across == Some(true) {
                    swipe.travel += dx;
                    self.workspaces.slide = None;
                    self.dismiss_session_card(cx);
                    cx.stop_propagation();
                    App::notify(cx, self.sidebar_pane.entity_id());
                }
            }
            TouchPhase::Ended | TouchPhase::Cancelled => self.end_workspace_swipe(cx),
        }
    }

    /// The fingers lifted: far enough across, on to the next workspace, its
    /// list carrying on from where it was beside this one; else back home.
    fn end_workspace_swipe(&mut self, cx: &mut Context<Self>) {
        let Some(swipe) = self
            .workspaces
            .swipe
            .take()
            .filter(|swipe| swipe.across == Some(true))
        else {
            return;
        };
        self.workspaces.momentum = Some(Instant::now());
        let width = self.sidebar_content_width();
        let next = self.swipe_neighbour(swipe.travel);
        let offset = swipe_offset(swipe.travel, width, next.is_some());
        match next.filter(|_| swipe.travel.abs() > SWIPE_COMMIT) {
            Some(ix) => {
                let from = if swipe.travel < 0.0 { width + offset } else { offset - width };
                self.land_workspace(ix, from, cx);
            }
            None => {
                self.workspaces.slide = (!self.reduced_motion).then(|| Slide {
                    from: offset,
                    at: Instant::now(),
                    left: None,
                });
                cx.notify();
            }
        }
    }

    /// The list's offset now, and the workspace beside it with its own.
    pub(super) fn workspace_offset(&mut self) -> (f32, Option<WorkspaceBeside>) {
        let width = self.sidebar_content_width();
        if let Some(swipe) = self
            .workspaces
            .swipe
            .as_ref()
            .filter(|swipe| swipe.across == Some(true))
        {
            let next = self.swipe_neighbour(swipe.travel);
            let offset = swipe_offset(swipe.travel, width, next.is_some());
            let at = if swipe.travel < 0.0 { offset + width } else { offset - width };
            return (offset, next.map(|ix| WorkspaceBeside { ix, at, scroll: 0.0 }));
        }
        let Some(slide) = &self.workspaces.slide else {
            return (0.0, None);
        };
        let now = self.render_time.unwrap_or_else(Instant::now);
        let t = now.saturating_duration_since(slide.at).as_secs_f32()
            / SPRING_DURATION.as_secs_f32();
        if t >= 1.0 {
            self.workspaces.slide = None;
            return (0.0, None);
        }
        self.motion_active.set(true);
        self.sidebar_moving.set(true);
        let offset = slide.from * (1.0 - spring(t));
        let at = if slide.from > 0.0 { offset - width } else { offset + width };
        let beside = slide.left.as_ref().and_then(|left| {
            Some(WorkspaceBeside {
                ix: self.workspace_ix(&left.id)?,
                at,
                scroll: left.scroll,
            })
        });
        (offset, beside)
    }

    /// Another workspace's list as a swipe shows it, drawn by the sidebar's
    /// own code with the lists narrowed to it meanwhile.
    pub(super) fn render_workspace_beside(
        &mut self,
        beside: WorkspaceBeside,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let scope = scope_of(&self.settings.sidebar_workspaces, beside.ix);
        let shown = self.state.update(cx, |state, _| {
            std::mem::replace(&mut state.project_scope, scope)
        });
        let filter = self.settings.space_filter.take();
        self.workspaces.preview = true;
        let list = self.render_sidebar_list(theme, cx);
        self.workspaces.preview = false;
        self.settings.space_filter = filter;
        self.state.update(cx, |state, _| state.project_scope = shown);
        div()
            // Its rows' ids are the live list's: kept apart by this one.
            .id("workspace-beside")
            .absolute()
            .top_0()
            .bottom_0()
            .left(px(beside.at))
            .w(px(self.sidebar_content_width()))
            .overflow_hidden()
            .flex()
            .flex_col()
            .children(self.render_workspace_heading(beside.ix, theme))
            .child(
                div().flex_1().min_h_0().overflow_hidden().child(
                    div()
                        .relative()
                        .top(px(beside.scroll))
                        .min_h_full()
                        .px(px(Theme::SPACE_SM))
                        .pt(px(SIDEBAR_LIST_PAD_TOP))
                        .flex()
                        .flex_col()
                        .children(list),
                ),
            )
            .into_any_element()
    }

    /// The workspace's name over its list, as Arc names the space.
    pub(super) fn render_workspace_heading(&self, ix: usize, theme: &Theme) -> Option<AnyElement> {
        let workspace = self
            .settings
            .sidebar_workspaces
            .get(ix)
            .filter(|_| self.has_workspaces())?;
        Some(
            div()
                .flex_none()
                .px(px(Theme::SPACE_SM * 2.0))
                .pt(px(8.0))
                .pb(px(2.0))
                .text_size(crate::typography::ui_rems(11.0))
                .text_color(theme.text_faint)
                .truncate()
                .child(workspace.name.clone())
                .into_any_element(),
        )
    }

    // ---- bar ----

    /// Arc's space bar: a mark for each workspace, the lit square moving
    /// toward the next as far as the list has, and + for a new one.
    pub(super) fn render_workspace_bar(
        &mut self,
        offset: f32,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.has_workspaces() {
            return None;
        }
        let active = self.active_workspace_ix();
        let workspaces = self.settings.sidebar_workspaces.clone();
        // What needs the person in the workspaces out of sight.
        let waiting: Vec<Option<ChatIndicator>> = {
            let state = self.state.read(cx);
            let chats = state.awake_chats(Utc::now());
            (0..workspaces.len())
                .map(|ix| {
                    let in_scope = state.in_scope(&scope_of(&workspaces, ix));
                    [
                        ChatIndicator::AwaitingInput,
                        ChatIndicator::Errored,
                        ChatIndicator::Completed,
                    ]
                    .into_iter()
                    .filter(|_| ix != active)
                    .find(|wanted| {
                        chats.iter().any(|(status, chat)| {
                            status == wanted && in_scope(chat.space_id.as_deref())
                        })
                    })
                })
                .collect()
        };
        let last = (workspaces.len() - 1) as f32;
        let lit = (active as f32 - offset / self.sidebar_content_width().max(1.0)).clamp(0.0, last);
        let hover = theme.glass_hover();
        let marks: Vec<AnyElement> = workspaces
            .iter()
            .enumerate()
            .map(|(ix, workspace)| {
                let (to, menu) = (workspace.id.clone(), workspace.id.clone());
                div()
                    .id(SharedString::from(format!("workspace-{}", workspace.id)))
                    .role(gpui::Role::Button)
                    .aria_label(format!("Workspace {}", workspace.name))
                    .relative()
                    .flex_none()
                    .size(px(MARK_SIZE))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(8.0))
                    .cursor_pointer()
                    .text_size(crate::typography::ui_rems(12.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(if ix == active { theme.accent } else { theme.text_muted })
                    .when(ix != active, |el| el.hover(move |el| el.bg(hover)))
                    .tooltip(crate::settings::widgets::text_tooltip_above(
                        workspace.name.clone(),
                    ))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(ix) = this.workspace_ix(&to) {
                            this.show_workspace(ix, cx);
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                            this.workspaces.menu = Some((menu.clone(), event.position));
                            cx.notify();
                        }),
                    )
                    .child(mark(&workspace.name))
                    .when_some(waiting[ix], |el, status| {
                        el.child(
                            div()
                                .absolute()
                                .top(px(4.0))
                                .right(px(4.0))
                                .size(px(6.0))
                                .rounded_full()
                                .bg(spaces::status_dot_color(status, theme)),
                        )
                    })
                    .into_any_element()
            })
            .collect();
        Some(
            div()
                .flex_none()
                .px(px(Theme::SPACE_SM))
                .pt(px(Theme::SPACE_SM))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(MARK_STEP - MARK_SIZE))
                .child(
                    div()
                        .id("workspace-bar")
                        .min_w_0()
                        .overflow_x_scroll()
                        .child(
                            div()
                                .relative()
                                .w(px(last * MARK_STEP + MARK_SIZE))
                                .flex()
                                .flex_row()
                                .gap(px(MARK_STEP - MARK_SIZE))
                                .child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .left(px(lit * MARK_STEP))
                                        .size(px(MARK_SIZE))
                                        .rounded(px(8.0))
                                        .bg(theme.glass_hover()),
                                )
                                .children(marks),
                        ),
                )
                .child(
                    div()
                        .id("workspace-new")
                        .role(gpui::Role::Button)
                        .aria_label("New workspace")
                        .flex_none()
                        .size(px(MARK_SIZE))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(8.0))
                        .cursor_pointer()
                        .hover(move |el| el.bg(hover))
                        .tooltip(crate::settings::widgets::text_tooltip_above("New workspace"))
                        .on_click(cx.listener(|this, _, _, cx| this.open_workspace_dialog(None, cx)))
                        .child(icon(icons::PLUS).size(px(14.0)).text_color(theme.text_muted)),
                )
                .into_any_element(),
        )
    }

    // ---- dialog ----

    /// New workspace…, or `id`'s Edit….
    pub(super) fn open_workspace_dialog(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        self.workspaces.menu = None;
        let ix = id.as_deref().and_then(|id| self.workspace_ix(id));
        let name = cx.new(|cx| ComposerInput::new("Workspace name", cx));
        if let Some(ix) = ix {
            let current = self.settings.sidebar_workspaces[ix].name.clone();
            name.update(cx, |input, cx| {
                input.set_text(current, cx);
                input.select_all_text(cx);
            });
        }
        let projects = ix
            .filter(|ix| *ix > 0)
            .map(|ix| {
                let state = self.state.read(cx);
                let held = state.in_scope(&scope_of(&self.settings.sidebar_workspaces, ix));
                state
                    .spaces
                    .iter()
                    .filter(|space| held(Some(&space.id)))
                    .map(project_key)
                    .collect()
            })
            .unwrap_or_default();
        let events = cx.subscribe(&name, |this: &mut Shell, _, event, cx| {
            if matches!(event, ComposerInputEvent::Submitted) {
                this.submit_workspace_dialog(cx);
            }
        });
        self.workspaces.dialog = Some(WorkspaceDialog {
            id,
            name,
            projects,
            focus_pending: true,
            _events: events,
        });
        cx.notify();
    }

    fn submit_workspace_dialog(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = &self.workspaces.dialog else {
            return;
        };
        let name = dialog.name.read(cx).text().trim().to_string();
        if name.is_empty() {
            return; // the field is still there to fill in
        }
        let ids: Vec<String> = self
            .state
            .read(cx)
            .spaces
            .iter()
            .filter(|space| dialog.projects.contains(&project_key(space)))
            .map(|space| space.id.clone())
            .collect();
        let id = dialog.id.clone();
        self.workspaces.dialog = None;
        let workspaces = &mut self.settings.sidebar_workspaces;
        let ix = match &id {
            Some(id) => workspaces.iter().position(|workspace| workspace.id == *id),
            None => {
                let new = |name: &str| SidebarWorkspace {
                    id: uuid::Uuid::new_v4().to_string(),
                    name: name.to_owned(),
                    spaces: Vec::new(),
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
            let workspace = &mut self.settings.sidebar_workspaces[ix];
            workspace.name = name;
            workspace.spaces.clear();
            self.move_to_workspace(ids, ix, cx);
            if id.is_none() {
                self.show_workspace(ix, cx);
            }
        }
        self.schedule_save(cx);
        cx.notify();
    }

    /// A mark's menu and the New/Edit dialog.
    pub(super) fn render_workspace_overlays(
        &mut self,
        viewport: gpui::Size<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = Theme::of(cx).for_popup();
        let mut overlays = Vec::new();
        if let Some((id, position)) = self.workspaces.menu.clone() {
            let removable = self.workspace_ix(&id).is_some_and(|ix| ix > 0);
            let (edit, remove) = (id.clone(), id);
            let card = popover::popover_card(&theme)
                .w(px(190.0))
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.workspaces.menu = None;
                    cx.notify();
                }))
                .flex()
                .flex_col()
                .child(
                    popover::menu_row(&theme, false, "workspace-menu-edit")
                        .id("workspace-menu-edit")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_workspace_dialog(Some(edit.clone()), cx)
                        }))
                        .child(icon(icons::PEN).size(px(16.0)).text_color(theme.text_muted))
                        .child("Edit…"),
                )
                .when(removable, |card| {
                    card.child(popover::menu_separator()).child(
                        popover::menu_row(&theme, false, "workspace-menu-remove")
                            .id("workspace-menu-remove")
                            .text_color(theme.danger)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.workspaces.menu = None;
                                this.remove_workspace(&remove, cx);
                            }))
                            .child(
                                icon(icons::TRASH_BIN_MINIMALISTIC)
                                    .size(px(16.0))
                                    .text_color(theme.danger),
                            )
                            .child("Remove workspace"),
                    )
                })
                .into_any_element();
            overlays.push(popover::menu_at("workspace-context-menu", position, card, None));
        }
        overlays.extend(self.render_workspace_dialog(&theme, viewport, window, cx));
        overlays
    }

    fn render_workspace_dialog(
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
        let input = dialog.name.clone();
        let checked = dialog.projects.clone();
        let editing = dialog.id.clone();
        let first = editing.is_some() && editing.as_deref().and_then(|id| self.workspace_ix(id)) == Some(0);
        // (key, name, a checkout for its icon, the other workspace it's in)
        let projects: Vec<(String, String, commutator_proto::Space, Option<String>)> = if first {
            Vec::new()
        } else {
            let state = self.state.read(cx);
            let projects = state.projects();
            let named: Vec<_> = projects
                .iter()
                .map(|members| (state.representative_space(members[0]).display_name(), members[0]))
                .collect();
            projects
                .iter()
                .map(|members| {
                    let name = state.representative_space(members[0]).display_name();
                    let ix = self.workspace_ix_of(Some(&members[0].id), cx);
                    let other = self
                        .settings
                        .sidebar_workspaces
                        .get(ix)
                        .filter(|other| ix > 0 && Some(&other.id) != editing.as_ref());
                    (
                        project_key(members[0]),
                        match spaces::project_suffix(&named, name, members[0], state) {
                            Some(suffix) => format!("{name} · {suffix}"),
                            None => name.to_string(),
                        },
                        members[0].clone(),
                        other.map(|other| other.name.clone()),
                    )
                })
                .collect()
        };
        let rows: Vec<AnyElement> = projects
            .into_iter()
            .map(|(key, name, space, other)| {
                let on = checked.contains(&key);
                let id = SharedString::from(format!("workspace-project-{key}"));
                popover::menu_row(theme, false, id.clone())
                    .id(id)
                    .flex_none()
                    .role(gpui::Role::CheckBox)
                    .aria_toggled(if on { gpui::Toggled::True } else { gpui::Toggled::False })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(dialog) = this.workspaces.dialog.as_mut()
                            && !dialog.projects.remove(&key)
                        {
                            dialog.projects.insert(key.clone());
                        }
                        cx.notify();
                    }))
                    .child(self.render_space_icon(&space, 16.0, cx))
                    .child(div().flex_1().min_w_0().truncate().child(name))
                    .children(other.filter(|_| !on).map(|other| {
                        div()
                            .flex_none()
                            .max_w(px(110.0))
                            .truncate()
                            .text_color(theme.text_faint)
                            .child(other)
                    }))
                    .child(crate::settings::widgets::select_check(theme, on))
                    .into_any_element()
            })
            .collect();
        let card = popover::dialog_card(theme)
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.workspaces.dialog = None;
                    cx.notify();
                    cx.stop_propagation();
                }
            }))
            .child(popover::dialog_title(
                theme,
                if editing.is_some() { "Edit workspace" } else { "New workspace" },
            ))
            .child(div().mt(px(6.0)).child(popover::dialog_body(
                theme,
                if first {
                    "It holds every project that isn’t in another workspace. Start the name with an emoji to use it as the mark."
                } else {
                    "Pick its projects. Start the name with an emoji to use it as the mark."
                },
            )))
            .child(
                div()
                    .mt(px(12.0))
                    .child(popover::dialog_field(input.into_any_element())),
            )
            .when(!rows.is_empty(), |card| {
                card.child(
                    div()
                        .id("workspace-projects")
                        .mt(px(12.0))
                        .max_h(px(260.0))
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .children(rows),
                )
            })
            .child(
                div()
                    .mt(px(16.0))
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap(px(8.0))
                    .child(
                        popover::btn_ghost(theme, "Cancel", "workspace-cancel")
                            .id("workspace-cancel")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.workspaces.dialog = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        popover::btn_primary(theme, if editing.is_some() { "Save" } else { "Create" })
                            .id("workspace-save")
                            .on_click(cx.listener(|this, _, _, cx| this.submit_workspace_dialog(cx))),
                    ),
            )
            .into_any_element();
        Some(popover::modal("workspace-dialog", viewport, card))
    }
}

/// A workspace to draw beside the one shown: which, where, scrolled how far.
pub(super) struct WorkspaceBeside {
    ix: usize,
    at: f32,
    scroll: f32,
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, WindowHandle, point};

    fn workspace(id: &str, spaces: &[&str]) -> SidebarWorkspace {
        SidebarWorkspace {
            id: id.into(),
            name: id.into(),
            spaces: spaces.iter().map(|id| id.to_string()).collect(),
        }
    }

    /// Projects `app` (two checkouts of one repository), `site` and `notes`,
    /// a chat in each and one in none; `app` and `site` are in workspaces.
    fn shell(cx: &mut TestAppContext, dir: &std::path::Path) -> WindowHandle<Shell> {
        cx.update(|cx| {
            gpui_base::init(cx);
            cx.set_global(Theme::default());
            crate::app_menus::init(cx);
            crate::history::init(
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
                cx,
            );
        });
        let window = cx.add_window(|_, cx| {
            let state = cx.new(|_| crate::state::AppState::new());
            Shell::new(
                state,
                EngineBootConfig {
                    data_dir: dir.into(),
                    ipc_port: 0,
                    default_harness: commutator_proto::HarnessId::Mock,
                },
                cx,
            )
        });
        window
            .update(cx, |shell, _, cx| {
                shell.settings.space_filter = None;
                shell.settings.sidebar_workspaces = vec![
                    workspace("main", &[]),
                    workspace("work", &["app"]),
                    workspace("web", &["site"]),
                ];
                shell.settings.active_workspace = None;
                shell.state.update(cx, |state, _| {
                    state.auto_selected = true;
                    state.spaces_synced = true;
                    state.local_device_id = Some("mac".into());
                    state.spaces = [
                        ("app", Some("o/app")),
                        ("app-clone", Some("o/app")),
                        ("site", None),
                        ("notes", None),
                    ]
                    .into_iter()
                    .map(|(id, repo)| {
                        serde_json::from_value(serde_json::json!({
                            "id": id, "deviceId": "mac", "path": format!("/{id}"),
                            "repositoryId": repo, "createdAt": "2027-01-01T00:00:00Z"
                        }))
                        .unwrap()
                    })
                    .collect();
                    state.chats = [
                        ("c-app", Some("app-clone")),
                        ("c-site", Some("site")),
                        ("c-notes", Some("notes")),
                        ("c-none", None),
                    ]
                    .into_iter()
                    .map(|(id, space)| {
                        serde_json::from_value(serde_json::json!({
                            "id": id, "title": id, "deviceId": "mac", "archived": false,
                            "spaceId": space, "createdAt": "2027-01-01T00:00:00Z"
                        }))
                        .unwrap()
                    })
                    .collect();
                });
                shell.sync_project_scope(cx);
            })
            .unwrap();
        window
    }

    fn shown(shell: &Shell, cx: &App) -> Vec<String> {
        let mut ids: Vec<String> = shell
            .state
            .read(cx)
            .sidebar_chats(Utc::now(), None)
            .into_iter()
            .map(|(_, chat)| chat.id.clone())
            .collect();
        ids.sort();
        ids
    }

    fn swipe(shell: &mut Shell, travel: f32, cx: &mut Context<Shell>) {
        for (touch_phase, dx) in [
            (TouchPhase::Started, 0.0),
            (TouchPhase::Moved, travel),
            (TouchPhase::Ended, 0.0),
        ] {
            let event = ScrollWheelEvent {
                delta: ScrollDelta::Pixels(point(px(dx), px(0.0))),
                touch_phase,
                ..Default::default()
            };
            shell.workspace_scroll(&event, cx);
        }
    }

    #[gpui::test]
    fn every_project_is_in_one_workspace(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        shell(cx, dir.path())
            .update(cx, |shell, _, cx| {
                assert_eq!(shown(shell, cx), ["c-none", "c-notes"]);
                shell.show_workspace(1, cx);
                // The repository's other checkout comes along.
                assert_eq!(shown(shell, cx), ["c-app"]);
                let ids = shell.project_space_ids("app", cx);
                shell.move_to_workspace(ids, 2, cx);
                assert!(shown(shell, cx).is_empty());
                shell.show_workspace(2, cx);
                assert_eq!(shown(shell, cx), ["c-app", "c-site"]);
                // A removed one's projects go back to the first.
                shell.remove_workspace("web", cx);
                assert_eq!(shell.active_workspace_ix(), 0);
                assert_eq!(shown(shell, cx), ["c-app", "c-none", "c-notes", "c-site"]);
                shell.remove_workspace("main", cx);
                assert_eq!(shell.settings.sidebar_workspaces.len(), 2);
            })
            .unwrap();
    }

    #[gpui::test]
    fn a_swipe_pages_and_a_short_one_springs_back(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        shell(cx, dir.path())
            .update(cx, |shell, _, cx| {
                swipe(shell, -40.0, cx);
                assert_eq!(shell.active_workspace_ix(), 0);
                swipe(shell, 200.0, cx);
                assert_eq!(shell.active_workspace_ix(), 0, "nothing before the first");
                swipe(shell, -100.0, cx);
                swipe(shell, -100.0, cx);
                assert_eq!(shell.active_workspace_ix(), 2);
                swipe(shell, -100.0, cx);
                assert_eq!(shell.active_workspace_ix(), 2, "nor after the last");
                swipe(shell, 100.0, cx);
                assert_eq!(shell.active_workspace_ix(), 1);
            })
            .unwrap();
    }

    #[gpui::test]
    fn opening_a_chat_brings_its_workspace_and_swiping_keeps_the_chat(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let window = shell(cx, dir.path());
        window
            .update(cx, |shell, _, cx| shell.open_chat("c-site".into(), cx))
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |shell, _, cx| {
                assert_eq!(shell.active_workspace_ix(), 2);
                swipe(shell, 100.0, cx);
                assert_eq!(shell.active_workspace_ix(), 1);
                assert_eq!(shell.state.read(cx).selected_chat.as_deref(), Some("c-site"));
                // A new chat starts in the workspace shown.
                shell.open_new_session(None, cx);
                let space = shell.state.read(cx).selected_space.clone().unwrap();
                assert!(space.starts_with("app"), "{space}");
            })
            .unwrap();
    }

    #[gpui::test]
    fn the_first_new_workspace_leaves_the_rest_in_main(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        shell(cx, dir.path())
            .update(cx, |shell, _, cx| {
                shell.settings.sidebar_workspaces.clear();
                shell.sync_project_scope(cx);
                assert_eq!(shown(shell, cx).len(), 4);
                shell.open_workspace_dialog(None, cx);
                let dialog = shell.workspaces.dialog.as_mut().unwrap();
                dialog.projects.insert("repo:o/app".into());
                let name = dialog.name.clone();
                name.update(cx, |name, cx| name.set_text("🚀 Work", cx));
                shell.submit_workspace_dialog(cx);
                let names: Vec<_> = shell
                    .settings
                    .sidebar_workspaces
                    .iter()
                    .map(|workspace| workspace.name.as_str())
                    .collect();
                assert_eq!(names, ["Main", "🚀 Work"]);
                assert_eq!(shell.active_workspace_ix(), 1);
                assert_eq!(shown(shell, cx), ["c-app"]);
                assert_eq!(mark("🚀 Work"), "🚀");
                assert_eq!(mark("work"), "W");
            })
            .unwrap();
    }

    struct SidebarHost(Entity<Shell>);

    impl Render for SidebarHost {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.0.update(cx, |shell, cx| {
                div()
                    .w(px(280.0))
                    .h(px(800.0))
                    .child(shell.render_chat_sidebar(&Theme::default(), cx))
            })
        }
    }

    /// Mid-swipe the next workspace's rows stand beside this one's, in either
    /// sidebar, and the lists are this one's again after.
    #[gpui::test]
    fn a_swipe_draws_the_neighbour_beside(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let shell = shell(cx, dir.path()).root(cx).unwrap();
        let (_, cx) = cx.add_window_view(|_, _| SidebarHost(shell.clone()));
        let mut draw = |view, travel: Option<f32>, cx: &mut gpui::VisualTestContext| {
            shell.update(cx, |shell, _| {
                shell.settings.sidebar_view = view;
                shell.workspaces.swipe = travel.map(|travel| Swipe {
                    across: Some(true),
                    travel,
                });
            });
            cx.update(|window, cx| {
                window.refresh();
                window.draw(cx).clear();
            });
        };
        use crate::settings::SidebarView;
        draw(SidebarView::Chats, None, cx);
        let home = cx.debug_bounds("session-slot-c-notes").unwrap();
        assert!(cx.debug_bounds("session-slot-c-app").is_none());
        draw(SidebarView::Chats, Some(-100.0), cx);
        let moved = cx.debug_bounds("session-slot-c-notes").unwrap();
        let beside = cx.debug_bounds("session-slot-c-app").unwrap();
        assert!(moved.left() < home.left());
        assert!(beside.left() >= moved.right(), "{beside:?} {moved:?}");
        let first = cx.debug_bounds("session-slot-c-none").unwrap();
        assert_eq!(beside.top(), first.top(), "both lists start level");
        draw(SidebarView::Projects, Some(-100.0), cx);
        draw(SidebarView::Projects, None, cx);
        shell.read_with(cx, |shell, cx| {
            assert_eq!(shown(shell, cx), ["c-none", "c-notes"]);
        });
    }
}
