//! The app's one tooltip surface: the popover glass every menu and palette
//! sits on, a hairline edge, 6px corners and 11px muted text. Plain labels
//! use [`text_tooltip`]; richer tooltips fill [`card`] with their own rows
//! and wrap it in [`frosted`].

use gpui::{AnyElement, Div, IntoElement, ParentElement, Render, SharedString, Styled, div, prelude::*, px};

use crate::theme::Theme;

const RADIUS: f32 = 6.0;
const TEXT_SIZE: f32 = 11.0;
const MAX_WIDTH: f32 = 360.0;

/// How far a [`text_tooltip_above`] chip sits over the pointer; clears a
/// small control the pointer is anywhere inside.
const ABOVE_GAP: f32 = 20.0;
/// The same for [`text_tooltip_left`].
const LEFT_GAP: f32 = 26.0;

/// The tooltip chip, unfilled. Pass the popup theme (`Theme::for_popup`),
/// whose text colors hold their contrast on glass.
pub fn card(theme: &Theme) -> Div {
    div()
        .max_w(px(MAX_WIDTH))
        .px(px(9.0))
        .py(px(6.0))
        .rounded(px(RADIUS))
        .border_1()
        .border_color(theme.border)
        .bg(crate::popover::surface_bg(theme))
        .when(!theme.is_frost(), |el| el.shadow_md())
        .font_family(theme.font_sans.clone())
        .text_size(px(TEXT_SIZE))
        .text_color(theme.text_muted)
}

/// Blur what the chip covers, matching its corners.
pub fn frosted(card: impl IntoElement) -> AnyElement {
    crate::frost::frosted(RADIUS, crate::frost::MENU_BLUR, card).into_any_element()
}

/// A one-line hover note.
pub struct TextTooltip {
    text: SharedString,
    side: Side,
}

#[derive(Clone, Copy, PartialEq)]
enum Side {
    Below,
    Above,
    Left,
}

impl Render for TextTooltip {
    fn render(&mut self, _window: &mut gpui::Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let card = frosted(card(&Theme::of(cx).for_popup()).child(self.text.clone()));
        match self.side {
            Side::Below => return card,
            Side::Left => {
                return div()
                    .w(px(0.0))
                    .flex()
                    .justify_end()
                    .child(div().flex_none().whitespace_nowrap().relative().right(px(LEFT_GAP)).bottom(px(14.0)).child(card))
                    .into_any_element();
            }
            Side::Above => {}
        }
        // gpui hangs a tooltip below-right of the pointer. A zero-height box
        // with end-aligned content makes the chip overflow upward instead.
        div()
            .h(px(0.0))
            .flex()
            .flex_col()
            .justify_end()
            .child(div().relative().bottom(px(ABOVE_GAP)).child(card))
            .into_any_element()
    }
}

/// `.tooltip(...)` builder for a [`TextTooltip`].
pub fn text_tooltip(
    text: impl Into<SharedString>,
) -> impl Fn(&mut gpui::Window, &mut gpui::App) -> gpui::AnyView + 'static {
    let text: SharedString = text.into();
    move |_, cx| cx.new(|_| TextTooltip { text: text.clone(), side: Side::Below }).into()
}

/// Like [`text_tooltip`], shown above the pointer instead of below it, for
/// controls with content underneath that the chip would otherwise cover.
pub fn text_tooltip_above(
    text: impl Into<SharedString>,
) -> impl Fn(&mut gpui::Window, &mut gpui::App) -> gpui::AnyView + 'static {
    let text: SharedString = text.into();
    move |_, cx| cx.new(|_| TextTooltip { text: text.clone(), side: Side::Above }).into()
}

/// Like [`text_tooltip`], shown to the left of the pointer, for a column of
/// controls at the window's right edge.
pub fn text_tooltip_left(
    text: impl Into<SharedString>,
) -> impl Fn(&mut gpui::Window, &mut gpui::App) -> gpui::AnyView + 'static {
    let text: SharedString = text.into();
    move |_, cx| cx.new(|_| TextTooltip { text: text.clone(), side: Side::Left }).into()
}
