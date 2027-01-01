//! Session navigation — the activity sidebar is the session list, and the
//! titlebar names the selected session (harness brand icon + title); in the
//! Projects sidebar it shows the session's project/worktree chats as tabs. A `+` new-session button
//! lives in the titlebar's left control cluster while an existing session is
//! selected. `UiSettings.open_tabs` is legacy — no longer read or written.

use super::*;

const RIGHT_PANE_HEADER_CONTROLS_MIN_WIDTH: f32 = 8.0 + 4.0 + 4.0 + 28.0;

/// The chat one step from `selected` in the sidebar `order`, wrapping at both
/// ends. Pure.
///
/// With nothing selected — the new-session canvas — cycling enters the list at
/// the end it would have wrapped to: the first row going forward, the last
/// going back. A selection that has since left the list (archived from another
/// device mid-cycle) is treated the same way rather than dead-ending.
pub(super) fn cycle_target(
    order: &[String],
    selected: Option<&str>,
    forward: bool,
) -> Option<String> {
    if order.is_empty() {
        return None;
    }
    let at = selected.and_then(|id| order.iter().position(|c| c == id));
    let next = match (at, forward) {
        (Some(at), true) => (at + 1) % order.len(),
        (Some(at), false) => (at + order.len() - 1) % order.len(),
        (None, true) => 0,
        (None, false) => order.len() - 1,
    };
    Some(order[next].clone())
}

/// The sidebar's chats, most recently opened first; chats not opened yet
/// follow in sidebar order. Pure.
pub(super) fn recent_order(mru: &[String], visible: &[String]) -> Vec<String> {
    let mut order: Vec<String> = mru.iter().filter(|c| visible.contains(c)).cloned().collect();
    order.extend(visible.iter().filter(|c| !mru.contains(c)).cloned());
    order
}

/// One Ctrl+Tab gesture: the recent order frozen at the first press, so
/// pressing Tab again with Ctrl still down walks further back instead of
/// bouncing between the last two chats. Releasing the modifiers ends it.
pub(crate) struct RecentCycle {
    order: Vec<String>,
    /// `AppState::chat_mru` before the gesture: the chats passed through on
    /// the way are not "used", only the one the gesture ends on.
    mru: Vec<String>,
}

pub(super) fn right_pane_expand_icon(expanded: bool) -> &'static str {
    if expanded {
        icons::COLLAPSE_ARROWS
    } else {
        icons::EXPAND_ARROWS
    }
}

struct PanelTitlebarWidths {
    surface_reveal: f32,
    files_controls: f32,
}

pub(super) struct TitlebarTrailing {
    fit: HorizontalPanelFit,
    right_pane_visible: bool,
    takeover: bool,
    row_left: f32,
    row_gap: f32,
    right_pad: f32,
    widths: PanelTitlebarWidths,
    content_width: f32,
}

/// The two fixed right-edge anchors: the explorer toggle and the pane toggle
/// (28px each) with the same 4px gap the surface strip keeps between its
/// controls, so the two never render as one fused block.
const PANEL_TOGGLE_GAP: f32 = 4.0;
const PANEL_TOGGLE_SLOTS: f32 = 28.0 * 2.0 + PANEL_TOGGLE_GAP;

fn panel_titlebar_widths(
    surfaces_visible: f32,
    files_visible: f32,
    available: f32,
    right_pad: f32,
) -> PanelTitlebarWidths {
    // Caption controls occupy the far-right panel first. Subtract their
    // clearance once across the combined header, then split it at Files.
    // The explorer and pane toggles keep their slots even when closed.
    let files_controls = (files_visible - right_pad).max(PANEL_TOGGLE_SLOTS);
    let surfaces = surfaces_visible + files_visible - right_pad - files_controls;
    PanelTitlebarWidths {
        surface_reveal: surfaces.min(available - files_controls).max(0.0),
        files_controls,
    }
}

impl Shell {
    /// The same binding navigates the focused pane. Keep the persisted action
    /// IDs so existing user keymaps and the native browser bridge still work.
    pub(super) fn cycle_navigation(
        &mut self,
        forward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.navigation_overlay_open(cx) {
            return;
        }
        if self.pull_request_pane_open() && self.navigation_focus.in_right(window, cx) {
            self.cycle_pull_request_tabs(forward, window, cx);
        } else if matches!(self.route, Route::Chat)
            && self.right_pane_open(cx)
            && self.navigation_focus.in_right(window, cx)
        {
            let rows = self.right_surface_rows(cx);
            if rows.len() <= 1 {
                return;
            }
            let active = self.resolved_right_active(cx);
            let at = rows.iter().position(|(surface, ..)| *surface == active);
            let next = match (at, forward) {
                (Some(at), true) => (at + 1) % rows.len(),
                (Some(at), false) => (at + rows.len() - 1) % rows.len(),
                (None, true) => 0,
                (None, false) => rows.len() - 1,
            };
            self.activate_right_surface(rows[next].0, window, cx);
        } else {
            self.cycle_session(forward, window, cx);
        }
    }

    fn navigation_overlay_open(&self, cx: &App) -> bool {
        self.overlay_owns_keyboard(cx)
            || self.sync_flow.has_visible_overlay()
            || self.delete_confirm.is_some()
            || self.delete_space_confirm.is_some()
            || self.chat_rename.is_some()
            || self.rename_space_dialog.is_some()
            || self.workspaces.menu.is_some()
            || self.workspaces.dialog.is_some()
            || self.discard_working_tree.is_some()
            || self.chat_menu.get().is_some()
            || self.pull_request_pane.menu.get().is_some()
            || self.space_menu.get().is_some()
            || self.user_menu.get().is_some()
            || self.spaces_menu.get().is_some()
            || self.right_plus.get().is_some()
            || !self.pending_file_closes.is_empty()
            || self.pending_exit.is_some()
    }

    pub(super) fn activate_right_surface(
        &mut self,
        surface: RightSurface,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.navigation_focus.right_was_focused = true;
        self.composer
            .update(cx, |composer, _| composer.focus_pending = false);
        // Establish a stable target before detaching the old editor. Read-only
        // surfaces keep it; editable surfaces claim their own focus below/on mount.
        window.focus(&self.navigation_focus.right, cx);
        self.set_right_active(surface, cx);
        self.focus_right_file_editor(surface, window, cx);
    }

    pub(super) fn restore_right_focus_after_close(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.right_pane_open(cx) {
            self.activate_right_surface(self.resolved_right_active(cx), window, cx);
        } else {
            self.navigation_focus.right_was_focused = false;
            window.focus(&self.composer.focus_handle(cx), cx);
        }
    }

    /// Navigation requests focus once the destination composer renders.
    pub(super) fn focus_composer(&mut self, cx: &mut Context<Self>) {
        self.composer.update(cx, |composer, cx| {
            composer.focus_pending = true;
            cx.notify();
        });
    }

    /// Ctrl+Tab / Ctrl+Shift+Tab: step through the sidebar's chats in the
    /// order they were last opened, like an app switcher: one press goes back
    /// to the previous chat, more presses with Ctrl held go further back.
    /// Selection is immediate (no list overlay) — one press, one session.
    /// ⌘1…⌘9 still go by sidebar position.
    ///
    /// Works from Settings too, landing back in chat like a jump; the
    /// shortcut recorder intercepts these keys while it records. Quiet under
    /// a keyboard-owning overlay: gpui dispatches a matched binding before any
    /// `on_key_down`, so a cycle under the add-space palette would strand the
    /// overlay over a session the user never picked.
    pub(super) fn cycle_session(&mut self, forward: bool, window: &Window, cx: &mut Context<Self>) {
        if self.overlay_owns_keyboard(cx) {
            return;
        }
        if self.recent_cycle.is_none() {
            // The same list `render_active_rows` draws and the jump shortcuts
            // count, so the cycle never reaches a chat the sidebar hides.
            let visible = self.sidebar_visible_order(cx);
            let mru = self.state.read(cx).chat_mru.clone();
            self.recent_cycle = Some(RecentCycle {
                order: recent_order(&mru, &visible),
                mru,
            });
        }
        let selected = self.state.read(cx).selected_chat.clone();
        let target = self
            .recent_cycle
            .as_ref()
            .and_then(|cycle| cycle_target(&cycle.order, selected.as_deref(), forward));
        if let Some(target) = target {
            self.open_chat(target, cx);
        }
        // A shortcut rebound without modifiers never sees a release.
        if !window.modifiers().modified() {
            self.end_recent_cycle(cx);
        }
    }

    /// ⌘⌥↑ / ⌘⌥↓ in an open chat: the previous or next prompt.
    pub(super) fn step_turn(&mut self, forward: bool, cx: &mut Context<Self>) {
        if !matches!(self.route, Route::Chat)
            || self.overlay_owns_keyboard(cx)
            || self.state.read(cx).selected_chat.is_none()
        {
            return;
        }
        self.transcript
            .update(cx, |transcript, cx| transcript.step_turn(forward, cx));
    }

    /// The Ctrl+Tab gesture is over: only the chat it ended on counts as used.
    pub(super) fn end_recent_cycle(&mut self, cx: &mut Context<Self>) {
        let Some(cycle) = self.recent_cycle.take() else {
            return;
        };
        self.state.update(cx, |s, _| {
            let mut mru = cycle.mru;
            if let Some(id) = &s.selected_chat {
                mru.retain(|c| c != id);
                mru.insert(0, id.clone());
            }
            s.chat_mru = mru;
        });
    }

    /// Boot landing: the most recently active visible chat once the first
    /// chats frame has synced (manual selection wins; no chats → the
    /// new-session canvas shows).
    pub(super) fn boot_select_chat(&mut self, cx: &mut Context<Self>) {
        let first = {
            let state = self.state.read(cx);
            if !state.chats_synced || state.selected_chat.is_some() || state.auto_selected {
                return;
            }
            // `COMMUTATOR_OPEN_CHAT=<id>` lands on that chat instead (a
            // capture knob, like `COMMUTATOR_OPEN_ROUTE`).
            let wanted = std::env::var("COMMUTATOR_OPEN_CHAT")
                .ok()
                .filter(|id| state.chats.iter().any(|chat| &chat.id == id));
            wanted.or_else(|| {
                // The workspace shown goes first.
                let in_scope = state.in_scope(&state.project_scope);
                let chats = state.overview_chats(Utc::now());
                chats
                    .iter()
                    .find(|(_, c)| in_scope(c.space_id.as_deref()))
                    .or(chats.first())
                    .map(|(_, c)| c.id.clone())
            })
        };
        if let Some(first) = first {
            self.focus_composer(cx);
            self.state
                .update(cx, |s, cx| s.select_chat(Some(first), cx));
        }
    }

    /// Open a session from the sidebar: select it, the main area follows.
    pub(crate) fn open_chat(&mut self, chat_id: String, cx: &mut Context<Self>) {
        self.command_palette = None;
        self.set_route(Route::Chat, cx);
        self.focus_composer(cx);
        self.nav.push(NavEntry::Chat(chat_id.clone()));
        self.state
            .update(cx, |s, cx| s.select_chat(Some(chat_id), cx));
        cx.notify();
    }

    /// `+` in the titlebar: open the new-session canvas. A set sidebar filter
    /// re-homes the canvas onto that project; under "All" the canvas reopens
    /// on the project/device it was left at (see `AppState::canvas_target`).
    ///
    /// A new chat always starts with the terminal hidden: when the drawer is
    /// open it just hides (detach, not close — the source chat's tabs and
    /// PTYs survive for the return trip).
    ///
    /// `project` (the per-project `+` on a sidebar group header) homes the
    /// canvas on that project and wins over the sidebar filter.
    pub(super) fn open_new_session(&mut self, project: Option<String>, cx: &mut Context<Self>) {
        self.command_palette = None;
        self.new_chat_tabs_from = None;
        self.set_route(Route::Chat, cx);
        self.focus_composer(cx);
        // Pre-hide before the selection flips so the state change can't
        // auto-create a canvas tab (the panel's observer runs on the same
        // update). The source chat's flag stays set — returning restores it.
        let was_open = self.terminal_open(cx)
            || self
                .terminal
                .as_ref()
                .is_some_and(|panel| panel.read(cx).is_open());
        if was_open {
            self.terminal_tween = None;
            if let Some(panel) = self.terminal.clone() {
                panel.update(cx, |panel, cx| panel.set_open(false, cx));
            }
        }
        self.nav.push(NavEntry::Chat(String::new()));
        let target = {
            let state = self.state.read(cx);
            project
                .or_else(|| self.settings.space_filter.clone())
                .filter(|id| state.space_row(id).is_some())
        };
        let chosen = target.is_some();
        // The No project filter starts its chats outside any project too.
        let no_project_filter = target.is_none()
            && self.settings.space_filter.as_deref() == Some(crate::state::NO_PROJECT_FILTER);
        let defaults = crate::settings::composer::ComposerDefaults::load(&self.data_dir);
        self.state.update(cx, |s, cx| {
            // Leaving a chat puts the canvas's own target back; the filter
            // (an explicit standing choice) then applies on top of it.
            let restores = s.canvas_target.is_some();
            s.select_chat(None, cx);
            if target.is_some() {
                s.select_space(target, cx);
            } else if no_project_filter {
                s.select_space(None, cx);
            } else if !restores && defaults.no_project {
                // No canvas target was set aside (e.g. after a runtime swap):
                // fall back to the saved new-session opt-out.
                s.select_space(None, cx);
                if let Some(device) = defaults.device {
                    s.select_device(device, cx);
                }
            }
            if !chosen {
                s.keep_canvas_in_scope(cx);
            }
        });
        // The canvas never restores a drawer: a previously opened canvas
        // terminal must not pop open on a fresh new chat.
        let key = self.panel_key(cx);
        if self.panels.get(&key).terminal_open {
            self.panels.update(&key, |panels| {
                panels.terminal_open = false;
            });
        }
        self.terminal_tween = None;
        if let Some(panel) = self.terminal.clone()
            && panel.read(cx).is_open()
        {
            panel.update(cx, |panel, cx| panel.set_open(false, cx));
        }
        self.place_new_session_by_load(cx);
        cx.notify();
    }

    /// Settings → Labs → auto_device: move the canvas onto its project's
    /// checkout on the least loaded device ([`commutator_proto::placement`]),
    /// unless the person picks a chat or another target first. This device
    /// is listed first, so a tie or no usable report keeps it.
    fn place_new_session_by_load(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let (Some(engine), Some(space)) = (state.engine().cloned(), state.selected_space_row())
        else {
            return;
        };
        let asked = space.id.clone();
        let local = state.local_device_id.clone();
        // One checkout per device: the canvas's own on its device.
        let mut members = vec![(space.device_id.clone(), space.id.clone())];
        for member in state.project_members(space) {
            if !members.iter().any(|(device, _)| *device == member.device_id) {
                members.push((member.device_id.clone(), member.id.clone()));
            }
        }
        if members.len() < 2 {
            return;
        }
        members.sort_by_key(|(device, _)| local.as_deref() != Some(device.as_str()));
        cx.spawn(async move |this, cx| {
            let client = engine.client();
            let labs: commutator_proto::LabsSettings = client
                .call(methods::GET_LABS_SETTINGS, serde_json::json!({}))
                .await
                .ok()
                .and_then(|value| serde_json::from_value(value).ok())
                .unwrap_or_default();
            if !labs.auto_device {
                return;
            }
            let reports = futures::future::join_all(members.iter().map(|(device, _)| {
                let params = if local.as_deref() == Some(device.as_str()) {
                    serde_json::json!({})
                } else {
                    serde_json::json!({ "targetDeviceId": device })
                };
                client.call(methods::DEVICE_STATS, params)
            }))
            .await;
            let best = commutator_proto::placement::least_loaded(
                members
                    .iter()
                    .zip(&reports)
                    .filter_map(|((device, _), report)| {
                        Some((device.as_str(), report.as_ref().ok()?, labs.device_weight(device)))
                    }),
            );
            let Some(target) = members
                .iter()
                .find(|(device, _)| Some(device.as_str()) == best)
                .map(|(_, space)| space.clone())
                .filter(|target| *target != asked)
            else {
                return;
            };
            this.update(cx, |shell, cx| {
                let state = shell.state.read(cx);
                if state.selected_chat.is_none() && state.selected_space.as_deref() == Some(&asked) {
                    shell.state.update(cx, |s, cx| s.select_space(Some(target), cx));
                }
            })
            .ok();
        })
        .detach();
    }

    /// The trailing titlebar strip follows the columns beneath it.
    pub(super) fn titlebar_trailing_layout(&self, on_canvas: bool, cx: &App) -> TitlebarTrailing {
        let sidebar_now = self.sidebar_now();
        let plus_inset = TITLEBAR_ACTION_SLOT_WIDTH * self.titlebar_plus_alpha(cx);

        // Same glide as the old strip: content starts at the inset card's
        // left edge while the sidebar is open, and slides toward the control
        // cluster as it collapses.
        let content_left =
            (sidebar_now + Theme::SPACE_LG).max(self.title_bar_content_start() + plus_inset);

        // Trailing titlebar section. With the changes pane open this is the
        // PANE'S HEADER — a strip exactly as wide as the pane carrying its
        // controls (scope dropdown, ref selector, fold-all from the Changes
        // entity; expand + close shell-side). It lives up here because the
        // titlebar overlay owns this band's hit-testing: controls mounted in
        // the pane itself would sit under the drag region and never see a
        // click. Closed, it is just the stable open/close toggle. Hidden on
        // the new-session canvas (user request) — nothing to diff yet.
        let fit = self.horizontal_fit();
        let right_pane_visible = !on_canvas
            && ((fit.right && (self.right_pane_open(cx) || self.tween_active(self.right_tween)))
                || self.fit_exit_width(1).is_some());
        let takeover = right_pane_visible
            && (self.right_pane_expanded || self.tween_active(self.main_takeover_tween));
        // In takeover the title hides and the strip owns the whole band, so
        // the row's left inset pulls back to the sidebar seam — the title
        // inset would push the scope dropdown off the pane's own left gutter
        // (user report: misaligned dead space). With the sidebar COLLAPSED
        // the seam is the window edge, where the traffic lights + nav
        // cluster overlay lives — the strip must still clear it, but only
        // just: `title_bar_content_start` carries the identity-group margin the
        // strip doesn't want (it brings its own 8px pad), and doubling up
        // read as a hole after the `+` (user report).
        let row_left = if takeover {
            // The surface tabs must LEFT-ALIGN with the pane's own rows (the
            // diff options and stats strip carry an 8px box gutter off the
            // seam — user report: rows started at different insets). The
            // strip's width is capped to `avail`, which subtracts the row's
            // 8px child gap — pulling row_left 8 LEFT of the seam cancels
            // that, so the uncapped strip starts exactly at the seam and its
            // own 8px pad lands the first chip on the pane gutter. The
            // window-control cluster still wins while the sidebar is
            // collapsed (the chips clear it instead of underlapping).
            let cluster_end =
                self.title_bar_content_start() - TITLEBAR_IDENTITY_GAP + plus_inset - 14.0;
            (sidebar_now - 8.0).max(cluster_end)
        } else {
            content_left
        };
        let row_gap = 8.0;
        let files_width = self.files_visible_width(cx);
        let right_pad = self.titlebar_right_pad(TITLEBAR_ACTION_EDGE_INSET);
        // The title row's gaps are outside the fixed-width panel controls.
        let gap_budget = if takeover { row_gap } else { row_gap * 3.0 };
        // Match the surface's visible width, including its resize bounce,
        // so the header follows the pane seam as the sidebar moves.
        let right_visible = self.right_visible_width(cx);
        let widths = panel_titlebar_widths(
            right_visible,
            files_width,
            self.viewport_width - row_left - right_pad - gap_budget,
            right_pad,
        );
        // Match the pane's stable inner width during open/close. Reflowing
        // the scroller on every masked frame clamps its scroll offset and
        // makes the tabs jump when the close is reversed.
        let content_width = panel_titlebar_widths(
            self.right_content_width(self.right_target(cx)),
            files_width,
            self.viewport_width - row_left - right_pad - gap_budget,
            right_pad,
        )
        .surface_reveal
        .max(widths.surface_reveal);
        TitlebarTrailing {
            fit,
            right_pane_visible,
            takeover,
            row_left,
            row_gap,
            right_pad,
            widths,
            content_width,
        }
    }

    /// The unified titlebar in chat mode:
    /// `[new-session +] [harness icon + session title] … [toggle-changes]`.
    /// Replaces the tab strip; inherits its titlebar duties (drag region,
    /// animated left inset, the toggle-changes button on git projects).
    pub(super) fn render_session_title_bar(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::of(cx).clone();
        // The canvas titles as NOTHING (user request — a "New session"
        // header over the empty canvas was noise); the bar keeps its height,
        // drag region, and buttons. Where a session runs, and its side-chat
        // and project actions, live in the session card.
        let (title, harness, on_canvas): (SharedString, Option<commutator_proto::HarnessId>, bool) = {
            let state = self.state.read(cx);
            match state.selected_chat_row() {
                Some(chat) => (
                    SharedString::from(transcript::single_line(
                        &chat.title.clone().unwrap_or_else(|| "New session".into()),
                    )),
                    chat.config.as_ref().map(|c| c.harness),
                    false,
                ),
                None => (SharedString::from(""), None, true),
            }
        };

        // The new-session `+` renders in the WINDOW-CONTROL CLUSTER whenever a
        // session is selected (`render_titlebar_cluster`) — this row budgets
        // one button slot so the title never sits under it.
        let TitlebarTrailing {
            fit,
            right_pane_visible,
            takeover,
            row_left,
            row_gap,
            right_pad,
            widths,
            content_width,
        } = self.titlebar_trailing_layout(on_canvas, cx);

        // What runs alongside the open chat: its working subagents and side
        // chats, counted on the session card's toggle.
        let running_lanes = {
            let state = self.state.read(cx);
            let now = Utc::now();
            state.selected_chat.as_deref().map_or(0, |chat| {
                let side_chats = state
                    .chats
                    .iter()
                    .filter(|side| {
                        !side.archived
                            && side.parent_chat_id.as_deref() == Some(chat)
                            && state.display_status_for(side, now)
                                == commutator_proto::ChatIndicator::Working
                    })
                    .count() as u32;
                state.running_subagents_for(chat, now) + side_chats
            })
        };
        let trailing: Option<gpui::AnyElement> = if on_canvas {
            None
        } else {
            let mut controls = div()
                .id("right-titlebar-controls")
                .debug_selector(|| "right-titlebar-controls".into())
                .flex_none()
                .h_full()
                .flex()
                .flex_row()
                .items_center()
                // The transcript extends under this band (it fades beneath
                // the tab strip); a wheel over the tabs must scroll the
                // strip, never the surface behind it.
                .on_scroll_wheel(|_, _, cx| cx.stop_propagation());
            if right_pane_visible {
                // The right pane's SURFACE TABS (t3 RightPanelTabs) — the diff
                // options that used to live here moved into the pane's own
                // second row; expand stays in this band (user request).
                let show_pane_controls =
                    widths.surface_reveal >= RIGHT_PANE_HEADER_CONTROLS_MIN_WIDTH;
                // The toggle is the fixed right-edge anchor, like the left
                // sidebar control. Only the tabs + expand section reveals to
                // its left; including the toggle in this animated width
                // compressed both icons into the same clipped box at open.
                controls = controls.child(
                    div()
                        .w(px(widths.surface_reveal))
                        .h_full()
                        .flex_none()
                        .relative()
                        .overflow_hidden()
                        .child(
                            div()
                                .debug_selector(|| "right-titlebar-content".into())
                                .absolute()
                                .right_0()
                                // The pane's tabs sit away from the traffic
                                // lights: undo the band's top pad so the
                                // chips center in the full titlebar height.
                                .top(px(-Theme::TITLEBAR_TOP_PAD))
                                .w(px(content_width))
                                .h(px(Theme::TITLEBAR_HEIGHT))
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(4.0))
                                .overflow_hidden()
                                // 8 + the trigger's own 8px pad = the pane's 16px
                                // text gutter. The 4px right padding is the stable
                                // gap before the fixed toggle.
                                .when(show_pane_controls, |el| {
                                    el.pl(px(8.0))
                                        .pr(px(4.0))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .h_full()
                                                .overflow_hidden()
                                                .child(self.render_right_tab_strip(cx)),
                                        )
                                        .child(header_icon_button(
                                            "expand-changes",
                                            right_pane_expand_icon(self.right_pane_expanded),
                                            if self.right_pane_expanded {
                                                "Collapse panel"
                                            } else {
                                                "Expand panel"
                                            },
                                            &theme,
                                            cx.listener(|this, _, _, cx| {
                                                this.toggle_right_pane_expand(cx)
                                            }),
                                        ))
                                }),
                        ),
                );
            }
            let files_panel_label = if self.files_panel_open(cx) && fit.files {
                "Hide files panel"
            } else {
                "Show files panel"
            };
            // The explorer slot sits over the explorer column and carries the
            // two fixed right-edge anchors — the explorer toggle and,
            // outermost, the pane toggle — which stay mounted at one position
            // while the surface tabs reveal to their left. The explorer's own
            // search and visibility controls live in its secondary header.
            Some(
                controls
                    .child(
                        div()
                            .w(px(widths.files_controls))
                            .h_full()
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap(px(PANEL_TOGGLE_GAP))
                            // No hairline here: the explorer column below is
                            // padded down by the titlebar height and its left
                            // border already runs through this band, so a
                            // second one on the slot stacked on the same
                            // pixels and read lighter than the seam beneath
                            // it (user report).
                            .child(
                                header_icon_button(
                                    "toggle-files-panel",
                                    icons::FOLDER_TREE,
                                    files_panel_label,
                                    &theme,
                                    cx.listener(|this, _, window, cx| {
                                        this.toggle_files_panel(window, cx)
                                    }),
                                )
                                .role(gpui::Role::Button)
                                .aria_label(files_panel_label)
                                .when(self.files_panel_open(cx) && fit.files, |button| {
                                    button.bg(crate::theme::wash(0.09))
                                }),
                            )
                            .child(header_icon_button_with(
                                "toggle-changes",
                                icons::sidebar_glyph(
                                    motion::state_t(
                                        "toggle-changes",
                                        self.right_pane_open(cx) && fit.right,
                                        motion::GLYPH_STATE,
                                        self.reduced_motion,
                                    ),
                                    true,
                                    16.0,
                                    theme.text_muted,
                                ),
                                ShortcutId::ToggleChanges.label(),
                                cx.listener(|this, _, _, cx| this.toggle_right_pane(cx)),
                            )),
                    )
                    .into_any_element(),
            )
        };

        // The session card's toggle belongs to the transcript: it ends the
        // transcript's stretch of the titlebar, left of the side pane's tabs
        // when one is open, else just left of the explorer toggle.
        let session_info_toggle = (!takeover && !on_canvas).then(|| {
            let open = self.session_info_visible(cx);
            let label = if open {
                "Hide session details"
            } else {
                "Show session details"
            };
            header_icon_button_with(
                "toggle-session-info",
                icons::corner_card_glyph(16.0, theme.text_muted),
                label,
                cx.listener(|this, _, _, cx| this.toggle_session_info(cx)),
            )
            .role(gpui::Role::Button)
            .aria_label(label)
            .flex_none()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.note_session_info_press()),
            )
            .when(open, |button| button.bg(crate::theme::wash(0.09)))
            // Running subagents and side chats ride the card's lanes: the
            // button counts them, open or closed, for as long as they run.
            .when(running_lanes > 0, |button| {
                crate::running_pill::mark_titlebar_button(button, running_lanes, &theme)
            })
        });
        // Projects sidebar: the open chat's project/worktree chats as tabs
        // in place of its title.
        let tabs = self.project_chat_tabs(cx);
        let selected_chat = self.state.read(cx).selected_chat.clone();
        let tab_strip = (!tabs.is_empty()).then(|| {
            // The canvas the strip's `+` opened: the active tab until its
            // first message makes it a chat; ✕ goes back where it came from.
            let new_chat_chip = selected_chat.is_none().then(|| {
                let back = self.new_chat_tabs_from.clone();
                crate::surface_chrome::tab_chip(
                    crate::surface_chrome::TabChip {
                        id: "project-chat-tab-new-canvas",
                        close_id: "project-chat-tab-new-canvas-close",
                        ix: 0,
                        active: true,
                        title: "New chat".into(),
                        dirty: false,
                        status: None,
                        leading: crate::surface_chrome::tab_chip_icon(icons::PLUS, true, &theme),
                    },
                    &theme,
                    cx.listener(move |this, _, _, cx| {
                        if let Some(chat_id) = back.clone() {
                            this.open_chat(chat_id, cx);
                        }
                    }),
                )
            });
            let chips = tabs.into_iter().enumerate().map(|(ix, (id, title, harness, status))| {
                let active = selected_chat.as_deref() == Some(id.as_str());
                let (open_id, menu_id, middle_id) = (id.clone(), id.clone(), id.clone());
                let full_title = title.clone();
                // The ghost is this very chip, drawn again under the pointer.
                let look = {
                    let (id, title) = (id.clone(), title.clone());
                    std::rc::Rc::new(move |shell: &Shell, cx: &mut Context<Shell>| {
                        shell
                            .project_chat_tab_chip(ix, &id, title.clone(), harness, status, active, cx)
                            .into_any_element()
                    })
                };
                let mention = ChatMentionDrag {
                    chat_id: id.clone(),
                    title: title.clone(),
                    shell: cx.entity(),
                    look,
                    width: None,
                    radius: crate::surface_chrome::CONTROL_RADIUS,
                };
                self.project_chat_tab_chip(ix, &id, title, harness, status, active, cx)
                .block_mouse_except_scroll()
                .aria_label("Chat tab")
                // Titles truncate in the strip; hover shows the whole one.
                .tooltip(crate::settings::widgets::text_tooltip(full_title))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_chat(open_id.clone(), cx);
                }))
                // Dragged onto a chat, the tab mentions its chat there.
                .on_drag(mention, |payload, _, _, cx| {
                    cx.stop_propagation();
                    payload.ghost(cx)
                })
                // The agents list's menu.
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                        this.dismiss_session_card(cx);
                        this.chat_menu.open(ChatMenuState {
                            tab: None,
                            chat_id: menu_id.clone(),
                            position: event.position,
                            page: ChatMenuPage::Root,
                        });
                        cx.notify();
                    }),
                )
                // Middle-click closes, like every tab strip.
                .on_mouse_down(
                    MouseButton::Middle,
                    cx.listener(move |this, _, _, cx| this.archive_chat(middle_id.clone(), cx)),
                )
            });
            let strip = div()
                .id("project-chat-tabs")
                .min_w_0()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(crate::surface_chrome::CONTROL_GAP))
                .overflow_x_scroll()
                .track_scroll(&self.project_tab_scroll)
                .children(chips)
                .children(new_chat_chip)
                // Chrome's add-tab after the last tab: a new chat where the
                // open one runs.
                .child(
                    div()
                        .id("project-chat-tab-new")
                        .size(px(24.0))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(6.0))
                        .cursor_pointer()
                        .block_mouse_except_scroll()
                        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                        .hover(|el| el.bg(crate::theme::wash(0.11)))
                        .tooltip(crate::settings::widgets::text_tooltip(
                            ShortcutId::NewSession.label(),
                        ))
                        .on_click(cx.listener(|this, _, _, cx| this.open_new_chat_here(cx)))
                        .child(
                            icon(icons::PLUS)
                                .size(px(13.0))
                                .text_color(theme.text_muted),
                        ),
                );
            // The transcript runs under this band: a wheel over the tabs
            // scrolls them, never the chat behind.
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                .child(crate::surface_chrome::tab_strip_region(
                    strip,
                    &self.project_tab_scroll,
                    &theme,
                ))
        });
        let tab_strip_absent = tab_strip.is_none();
        let inner = div()
            .size_full()
            .flex()
            .items_center()
            .pt(px(Theme::TITLEBAR_TOP_PAD))
            .gap(px(row_gap))
            .pl(px(row_left))
            .pr(px(right_pad))
            // In panel takeover the header strip spans the whole band — the
            // title would sit UNDER it (both flex_none, the row overflows and
            // paint order stacks them), so it hides for the duration.
            .when(!takeover && tab_strip.is_some(), |el| el.children(tab_strip))
            .when(!takeover && tab_strip_absent, |el| {
                el.child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .when_some(
                            harness.map(crate::pickers::harness_brand_icon),
                            |el, (path, tint)| {
                                el.child(
                                    icon(path)
                                        .size(px(14.0))
                                        .flex_none()
                                        .text_color(tint.unwrap_or(theme.text_muted)),
                                )
                            },
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(crate::typography::ui_rems(12.0))
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(if on_canvas {
                                    theme.text_muted.opacity(0.7)
                                } else {
                                    theme.text.opacity(0.85)
                                })
                                .child(title),
                        ),
                )
            })
            // The tab strip takes the free width itself.
            .when(tab_strip_absent || takeover, |el| el.child(div().flex_1()))
            .when(crate::settings::holiday_tree(cx), |el| {
                let hung = crate::settings::garland(cx);
                let label = if hung {
                    "Take down the garland"
                } else {
                    "Hang a garland"
                };
                el.child(
                    header_icon_button_with(
                        "toggle-garland",
                        div().text_size(px(15.0)).child("🎄"),
                        label,
                        move |_, _, cx| crate::settings::set_garland(!hung, cx),
                    )
                    .role(gpui::Role::Button)
                    .aria_label(label)
                    .aria_toggled(if hung {
                        gpui::Toggled::True
                    } else {
                        gpui::Toggled::False
                    })
                    .when(hung, |button| button.bg(crate::theme::wash(0.09))),
                )
            })
            .children(session_info_toggle)
            .children(trailing);

        // The unified window titlebar: full-width on the glass shell, ABOVE
        // the inset card. No bottom border — the card's own hairline is the
        // separation; the glass gutter shows between.
        // The new-chat canvas's artwork runs under the band: the tabs get a
        // surface-toned backdrop that fades into the picture below them.
        let artwork_fade = !tab_strip_absent
            && self.state.read(cx).selected_chat.is_none()
            && crate::settings::current(cx)
                .new_thread_composer_background
                .as_ref()
                .is_some_and(|background| std::path::Path::new(&background.path).is_file());
        let backdrop = artwork_fade.then(|| {
            let (solid, soft, clear) = (
                theme.surface,
                theme.surface.opacity(0.85),
                theme.surface.opacity(0.0),
            );
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .flex()
                .flex_col()
                .child(div().h(px(Theme::TITLEBAR_HEIGHT)).bg(gpui::linear_gradient(
                    180.0,
                    gpui::linear_color_stop(solid, 0.0),
                    gpui::linear_color_stop(soft, 1.0),
                )))
                .child(div().h(px(28.0)).bg(gpui::linear_gradient(
                    180.0,
                    gpui::linear_color_stop(soft, 0.0),
                    gpui::linear_color_stop(clear, 1.0),
                )))
        });
        let bar = div()
            .relative()
            .h(px(Theme::TITLEBAR_HEIGHT))
            .flex_none()
            .children(backdrop)
            .child(inner);
        self.titlebar_drag_region("chat-titlebar", bar, cx)
            .into_any_element()
    }

    /// One project chat tab: harness mark, title and status, ✕ archives.
    /// The strip adds the mouse-blocking hitbox; the drag ghost must not.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn project_chat_tab_chip(
        &self,
        ix: usize,
        id: &str,
        title: SharedString,
        harness: Option<commutator_proto::HarnessId>,
        status: commutator_proto::ChatIndicator,
        active: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let theme = Theme::of(cx).clone();
        let leading = match harness.map(crate::pickers::harness_brand_icon) {
            Some((path, tint)) => icon(path)
                .size(px(crate::surface_chrome::TAB_CHIP_ICON))
                .text_color(tint.unwrap_or(theme.text_muted))
                .into_any_element(),
            None => div().into_any_element(),
        };
        // Shepherd's agent tab: the loader while it works, its
        // status otherwise, and ✕ (archive) under the pointer.
        let status = match status {
            commutator_proto::ChatIndicator::Working => Some(
                crate::loaders::mini_glyph_spinner(
                    format!("project-chat-tab-working-{id}"),
                    2.0,
                    theme.glyph,
                    cx.entity_id(),
                    cx,
                )
                .into_any_element(),
            ),
            commutator_proto::ChatIndicator::Completed => Some(
                icon(icons::CHECK)
                    .size(px(11.0))
                    .text_color(spaces::status_dot_color(status, &theme))
                    .into_any_element(),
            ),
            commutator_proto::ChatIndicator::AwaitingInput => {
                Some(spaces::awaiting_input_glyph(&theme).into_any_element())
            }
            commutator_proto::ChatIndicator::Idle => None,
            _ => Some(
                div()
                    .size(px(6.0))
                    .rounded_full()
                    .bg(spaces::status_dot_color(status, &theme))
                    .into_any_element(),
            ),
        };
        let close_id = id.to_owned();
        crate::surface_chrome::tab_chip_look(
            crate::surface_chrome::TabChip {
                id: "project-chat-tab",
                close_id: "project-chat-tab-close",
                ix,
                active,
                title,
                dirty: false,
                status,
                leading,
            },
            &theme,
            cx.listener(move |this, _, _, cx| this.archive_chat(close_id.clone(), cx)),
        )
    }
}

#[cfg(test)]
mod panel_titlebar_tests {
    use super::*;

    #[test]
    fn tabs_align_with_the_panel_for_each_caption_layout_and_files_width() {
        let viewport = 1400.0;
        for right_pad in [6.0, 40.0, 92.0, 114.0] {
            for files in [0.0, 10.0, 28.0, 100.0, 220.0, 286.0, 440.0] {
                let widths = panel_titlebar_widths(520.0, files, 1100.0, right_pad);
                let controls_left =
                    viewport - right_pad - widths.files_controls - widths.surface_reveal;
                assert_eq!(
                    controls_left,
                    viewport - files - 520.0,
                    "caption clearance {right_pad}, Files width {files}"
                );
                assert!(widths.files_controls >= PANEL_TOGGLE_SLOTS);
                if files >= right_pad + PANEL_TOGGLE_SLOTS {
                    assert_eq!(
                        viewport - right_pad - widths.files_controls,
                        viewport - files
                    );
                }
            }
        }
    }

    #[test]
    fn expanded_tabs_clear_the_left_controls_without_reserving_captions_twice() {
        for right_pad in [6.0, 92.0, 114.0] {
            let viewport = 1400.0;
            let files = 286.0;
            // With the sidebar open, the header starts exactly at its seam.
            // With it collapsed, leave room for the window/nav controls.
            for (sidebar, row_left) in [(256.0, 248.0), (0.0, 180.0)] {
                let widths = panel_titlebar_widths(
                    viewport - sidebar - files,
                    files,
                    viewport - row_left - right_pad - 8.0,
                    right_pad,
                );
                let controls_left =
                    viewport - right_pad - widths.files_controls - widths.surface_reveal;
                assert_eq!(controls_left, sidebar.max(row_left + 8.0));
            }
        }
    }

    #[test]
    fn narrow_panels_and_tight_headers_keep_nonnegative_reveal_widths() {
        // A narrow surface and Files share a 520px header.
        let widths = panel_titlebar_widths(234.0, 286.0, 600.0, 92.0);
        assert_eq!(
            1000.0 - 92.0 - widths.files_controls - widths.surface_reveal,
            480.0
        );
        for available in [-20.0, 0.0, 28.0, 56.0, 100.0] {
            let widths = panel_titlebar_widths(0.0, 0.0, available, 114.0);
            assert_eq!(widths.surface_reveal, 0.0);
            assert_eq!(widths.files_controls, PANEL_TOGGLE_SLOTS);
        }
    }
}

#[cfg(test)]
mod cycle_tests {
    use super::*;

    fn order(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|id| id.to_string()).collect()
    }

    #[test]
    fn steps_forward_and_back_through_the_list() {
        let list = order(&["a", "b", "c"]);
        assert_eq!(cycle_target(&list, Some("a"), true).as_deref(), Some("b"));
        assert_eq!(cycle_target(&list, Some("b"), true).as_deref(), Some("c"));
        assert_eq!(cycle_target(&list, Some("c"), false).as_deref(), Some("b"));
        assert_eq!(cycle_target(&list, Some("b"), false).as_deref(), Some("a"));
    }

    #[test]
    fn wraps_at_both_ends() {
        let list = order(&["a", "b", "c"]);
        assert_eq!(cycle_target(&list, Some("c"), true).as_deref(), Some("a"));
        assert_eq!(cycle_target(&list, Some("a"), false).as_deref(), Some("c"));
    }

    #[test]
    fn a_single_session_cycles_to_itself() {
        // Not a no-op by accident: with one row both directions must resolve,
        // so the shortcut never looks broken by dead-ending on `None`.
        let list = order(&["only"]);
        assert_eq!(
            cycle_target(&list, Some("only"), true).as_deref(),
            Some("only")
        );
        assert_eq!(
            cycle_target(&list, Some("only"), false).as_deref(),
            Some("only")
        );
    }

    #[test]
    fn no_selection_enters_the_list_from_the_matching_end() {
        let list = order(&["a", "b", "c"]);
        assert_eq!(cycle_target(&list, None, true).as_deref(), Some("a"));
        assert_eq!(cycle_target(&list, None, false).as_deref(), Some("c"));
        assert_eq!(
            cycle_target(&list, Some("gone"), true).as_deref(),
            Some("a")
        );
        assert_eq!(
            cycle_target(&list, Some("gone"), false).as_deref(),
            Some("c")
        );
    }

    #[test]
    fn recent_order_puts_last_opened_first_and_drops_hidden_chats() {
        let s = |v: &[&str]| v.iter().map(|c| c.to_string()).collect::<Vec<_>>();
        assert_eq!(
            recent_order(&s(&["c", "gone", "a"]), &s(&["a", "b", "c", "d"])),
            s(&["c", "a", "b", "d"])
        );
        // One press from the current chat lands on the one before it.
        let order = recent_order(&s(&["c", "a"]), &s(&["a", "b", "c"]));
        assert_eq!(cycle_target(&order, Some("c"), true).as_deref(), Some("a"));
    }

    #[test]
    fn an_empty_list_has_nothing_to_select() {
        assert_eq!(cycle_target(&[], None, true), None);
        assert_eq!(cycle_target(&[], Some("a"), true), None);
    }

    // Cycling walks the rows the sidebar is drawing, not every chat: that
    // guarantee is structural now — `cycle_session` reads the same
    // `AppState::sidebar_chats` the sidebar and the jump shortcuts read, and
    // `jump_slots_count_the_rows_the_sidebar_draws` (state.rs) covers the
    // space-filter behaviour for all of them.
}

impl Shell {
    /// Close the active tab in the Projects view's chat strip. Chat tab close
    /// uses the same archive behavior as its ✕ button; the temporary new-chat
    /// canvas returns to the chat it was opened beside.
    pub(crate) fn close_active_project_chat_tab(&mut self, cx: &mut Context<Self>) -> bool {
        if !matches!(self.route, Route::Chat) || self.project_chat_tabs(cx).is_empty() {
            return false;
        }
        if let Some(chat_id) = self.state.read(cx).selected_chat.clone() {
            self.archive_chat(chat_id, cx);
        } else if let Some(chat_id) = self.new_chat_tabs_from.clone() {
            self.open_chat(chat_id, cx);
        } else {
            return false;
        }
        true
    }

    /// ⌘T and the `+` buttons: a new chat in the open chat's project and,
    /// in the Projects view, in its worktree when it runs in one the
    /// sidebar knows. With no chat open, the plain new-chat canvas.
    pub(crate) fn open_new_chat_here(&mut self, cx: &mut Context<Self>) {
        let projects_view = self.settings.sidebar_view == SidebarView::Projects;
        let (space_id, worktree, from) = {
            let state = self.state.read(cx);
            // From the new-chat tab itself: keep the strip's chat.
            let from = state
                .selected_chat
                .clone()
                .or_else(|| self.new_chat_tabs_from.clone());
            let Some(chat) = from
                .as_ref()
                .and_then(|id| state.chats.iter().find(|chat| &chat.id == id))
            else {
                self.open_new_session(None, cx);
                return;
            };
            let space_id = state.space_for_chat(chat).map(|space| space.id.clone());
            let trim = |path: &str| path.trim().trim_end_matches(['/', '\\']).to_string();
            let worktree = space_id.as_ref().filter(|_| projects_view).and_then(|id| {
                let cwd = trim(chat.cwd.as_deref()?);
                let branch = self.sidebar_worktrees.get(id)?.iter().find_map(|r| {
                    (r.worktree_path.as_deref().map(trim) == Some(cwd.clone()))
                        .then(|| r.name.clone())
                })?;
                Some((branch, cwd))
            });
            (space_id, worktree, from)
        };
        self.open_new_session(space_id.clone(), cx);
        // The Projects view's tab strip keeps the chat it was opened beside.
        if projects_view {
            self.new_chat_tabs_from = from;
        }
        if let (Some(space_id), Some((branch, path))) = (space_id, worktree) {
            let pickers = self.composer.read(cx).pickers().clone();
            pickers.update(cx, |pickers, cx| {
                pickers.use_worktree(space_id, branch, path, cx)
            });
        }
    }
}
