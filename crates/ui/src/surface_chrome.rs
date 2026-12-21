//! Shared metrics for sidebar surface toolbars and their controls.

use gpui::{Div, div, prelude::*, px};

use crate::theme::Theme;

pub(crate) const HEADER_HEIGHT: f32 = Theme::TITLEBAR_HEIGHT;
pub(crate) const CONTROL_SIZE: f32 = 24.0;
pub(crate) const CONTROL_RADIUS: f32 = 6.0;
pub(crate) const ICON_SIZE: f32 = 14.0;
pub(crate) const CONTROL_GAP: f32 = 4.0;
pub(crate) const EDGE_INSET: f32 = 8.0;

/// Shared field treatment for the file search and browser address controls.
pub(crate) fn input() -> Div {
    div()
        .h(px(CONTROL_SIZE))
        .min_w_0()
        .flex_1()
        .px(px(8.0))
        .rounded(px(CONTROL_RADIUS))
        .bg(crate::theme::ink(0.035))
        .flex()
        .items_center()
        .gap(px(6.0))
        .text_size(px(11.5))
}

pub(crate) fn toolbar(theme: &Theme) -> Div {
    div()
        .h(px(HEADER_HEIGHT))
        .w_full()
        .flex_none()
        .px(px(EDGE_INSET))
        .flex()
        .items_center()
        .gap(px(CONTROL_GAP))
        .border_t_1()
        .border_b_1()
        .border_color(theme.border)
        .bg(if theme.is_glass() {
            theme.surface.opacity(0.26)
        } else {
            theme.surface
        })
}

/// Neutral navigation chip shared by the right-panel strip and PR navigation.
pub(crate) fn tab_frame(
    id: impl Into<gpui::ElementId>,
    selected: bool,
    theme: &Theme,
) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .h(px(CONTROL_SIZE))
        .flex_none()
        .rounded(px(CONTROL_RADIUS))
        .flex()
        .items_center()
        .gap(px(CONTROL_GAP))
        .cursor_pointer()
        .role(gpui::Role::Button)
        .aria_selected(selected)
        .tab_index(0)
        .text_size(px(12.0))
        .text_color(if selected {
            theme.text
        } else {
            theme.text_muted
        })
        .focus_visible(|style| style.border_2().border_color(theme.accent))
        .when(selected, |el| el.bg(crate::theme::wash(0.10)))
}

pub(crate) fn tab(
    id: impl Into<gpui::ElementId>,
    selected: bool,
    theme: &Theme,
) -> gpui::Stateful<Div> {
    tab_frame(id, selected, theme).when(!selected, |el| {
        el.hover(|style| style.bg(crate::theme::wash(0.06)))
    })
}

/// Fixed pane tab width. Drag reordering (drop-index quantisation and slide
/// offsets) assumes uniform chips.
pub(crate) const TAB_CHIP_WIDTH: f32 = 160.0;
/// Shepherd's tab metrics: 28px tall, 6/4 side padding, 6 between the
/// parts, a 20px slot each side of the 12.5px title.
pub(crate) const TAB_CHIP_HEIGHT: f32 = 28.0;
pub(crate) const TAB_CHIP_PAD_L: f32 = 6.0;
pub(crate) const TAB_CHIP_PAD_R: f32 = 4.0;
pub(crate) const TAB_CHIP_GAP: f32 = 6.0;
pub(crate) const TAB_CHIP_SLOT_SIZE: f32 = 20.0;
pub(crate) const TAB_CHIP_FONT: f32 = 12.5;
pub(crate) const TAB_CHIP_ICON: f32 = 14.0;
/// A chip plus the strip's own gap.
pub(crate) const TAB_CHIP_SLOT: f32 = TAB_CHIP_WIDTH + CONTROL_GAP;
/// Width of the fade over tabs scrolled out of a strip.
pub(crate) const TAB_STRIP_FADE: f32 = 36.0;

/// One pane tab chip, as drawn in the titlebar band above a side pane.
pub(crate) struct TabChip {
    /// Element id prefix; `{id}-{ix}` is also the chip's debug selector.
    pub id: &'static str,
    /// Element id prefix of the close slot, debug selector `{close_id}-{ix}`.
    pub close_id: &'static str,
    pub ix: usize,
    pub active: bool,
    pub title: gpui::SharedString,
    /// Shows the unsaved dot in the close slot while the tab is not hovered.
    pub dirty: bool,
    /// What the close slot shows while the tab is not hovered, in place of
    /// the unsaved dot (a chat's activity: its loader or status).
    pub status: Option<gpui::AnyElement>,
    /// The leading 18px slot's content, usually [`tab_chip_icon`].
    pub leading: gpui::AnyElement,
}

/// A pane tab: the leading icon, the truncated title, and a trailing slot
/// whose ✕ fades in on hover over the unsaved dot or the tab's status (same
/// slot, no width jump).
/// Callers add activation, menus, tooltips and drag behaviour.
pub(crate) fn tab_chip(
    chip: TabChip,
    theme: &Theme,
    on_close: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> gpui::Stateful<Div> {
    // The old session-tab strip's solved carve-out: NOT `.occlude()` — a
    // BlockMouse hitbox ends the hit test, so the scroll container behind
    // the tabs never saw wheel events and an overflowing strip could not
    // be scrolled (tabs tile the whole region). ExceptScroll keeps the
    // titlebar drag-region carve-out and lets the strip scroll.
    tab_chip_look(chip, theme, on_close).block_mouse_except_scroll()
}

/// [`tab_chip`] without its mouse-blocking hitbox: a drag ghost sits under
/// the pointer, and a blocking one would hide every drop target from it.
pub(crate) fn tab_chip_look(
    chip: TabChip,
    theme: &Theme,
    on_close: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> gpui::Stateful<Div> {
    let TabChip {
        id,
        close_id,
        ix,
        active,
        title,
        dirty,
        status,
        leading,
    } = chip;
    let status = status.or_else(|| {
        dirty.then(|| {
            div()
                .size(px(6.0))
                .rounded_full()
                .bg(theme.text_muted)
                .into_any_element()
        })
    });
    let group: gpui::SharedString = format!("{id}-{ix}").into();
    let selector = group.clone();
    tab((id, ix), active, theme)
        .debug_selector(move || selector.to_string())
        .group(group.clone())
        .h(px(TAB_CHIP_HEIGHT))
        .w(px(TAB_CHIP_WIDTH))
        .flex_none()
        .pl(px(TAB_CHIP_PAD_L))
        .pr(px(TAB_CHIP_PAD_R))
        .rounded(px(CONTROL_RADIUS))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(TAB_CHIP_GAP))
        .cursor_pointer()
        .role(gpui::Role::Button)
        .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
            window.prevent_default()
        })
        .child(
            div()
                .flex_none()
                .size(px(TAB_CHIP_SLOT_SIZE))
                .flex()
                .items_center()
                .justify_center()
                .child(leading),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(crate::typography::ui_rems(TAB_CHIP_FONT))
                .text_color(if active { theme.text } else { theme.text_muted })
                .child(title),
        )
        .child(
            // Trailing slot: the status (or unsaved dot) normally, ✕ on tab
            // hover — two stacked layers opacity-swapped by the group hover.
            div()
                .id((close_id, ix))
                .debug_selector(move || format!("{close_id}-{ix}"))
                .flex_none()
                .size(px(TAB_CHIP_SLOT_SIZE))
                .rounded(px(4.0))
                .relative()
                .role(gpui::Role::Button)
                .aria_label("Close tab")
                .tooltip(crate::settings::widgets::text_tooltip("Close tab"))
                .hover(|s| s.bg(crate::theme::wash(0.12)))
                // The tab owns a drag payload. Claim the close press before
                // it reaches that parent or GPUI starts a tab drag instead of
                // delivering the close click.
                .on_mouse_down(gpui::MouseButton::Left, |_, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                })
                .on_click(move |event, window, cx| {
                    cx.stop_propagation();
                    on_close(event, window, cx);
                })
                .when_some(status, |slot, status| {
                    slot.child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .group_hover(group.clone(), |s| s.opacity(0.0))
                            .child(status),
                    )
                })
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .opacity(0.0)
                        .group_hover(group, |s| s.opacity(1.0))
                        .child(
                            crate::icons::icon(crate::icons::CLOSE)
                                .size(px(12.0))
                                .text_color(theme.text_muted),
                        ),
                ),
        )
}

/// A chip's leading glyph, quieter on inactive tabs.
pub(crate) fn tab_chip_icon(path: &'static str, active: bool, theme: &Theme) -> gpui::AnyElement {
    crate::icons::icon(path)
        .size(px(TAB_CHIP_ICON))
        .text_color(if active {
            theme.text_muted
        } else {
            theme.text_muted.opacity(0.7)
        })
        .into_any_element()
}

/// Wrap a horizontally scrolling tab strip in its region, fading whichever
/// side hides tabs. An EdgeFade opacity ramp in every theme: a painted
/// gradient has to match the bar's colour exactly, and the bar sits on
/// different tones per host (it showed as a pale box over the chips).
pub(crate) fn tab_strip_region(
    strip: impl IntoElement,
    scroll: &gpui::ScrollHandle,
    _theme: &Theme,
) -> gpui::AnyElement {
    // The strips sit in titlebar drag regions. Windows asks the window's
    // control hitboxes on every click, and a tab's `block_mouse_except_scroll`
    // doesn't end that hit test: the drag region still counts, Windows answers
    // HTCAPTION and starts a window move that swallows the click (tabs and `+`
    // did nothing there). A BlockMouse box around the strip ends it, below the
    // strip's own scroll hitbox, so a wheel still scrolls the tabs; the empty
    // titlebar past the strip still drags.
    let region = div()
        .relative()
        .min_w_0()
        .size_full()
        .flex()
        .items_center()
        .child(div().min_w_0().flex().occlude().child(strip));
    crate::edge_fade::edge_faded(TAB_STRIP_FADE, false, false, region)
        .fade_left(true)
        .fade_right(true)
        .fade_overflow_x(scroll)
        .into_any_element()
}
