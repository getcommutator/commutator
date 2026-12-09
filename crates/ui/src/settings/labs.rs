//! Settings → Labs: experimental features, off by default, that may change
//! or go away. Each one is a toggle row in the card; none ship yet.

use gpui::{AnyElement, IntoElement, ParentElement, Styled, div, px};

use super::widgets;
use crate::theme::Theme;

// ponytail: stateless until the first experiment lands; give it an entity
// (like FilesSettingsPage) when a toggle needs state and a scroll rail.
pub fn page(theme: &Theme) -> AnyElement {
    let theme = theme.for_settings_surface();
    widgets::page_column()
        .child(widgets::page_header(&theme, "Labs", None))
        .child(widgets::page_subtitle(
            &theme,
            "Experimental features. They may change, break or go away.",
        ))
        .child(
            widgets::section_card(&theme).child(
                widgets::card_row(&theme, true).child(
                    div()
                        .flex_1()
                        .min_w(px(160.0))
                        .text_color(theme.text_muted)
                        .child("No experiments right now."),
                ),
            ),
        )
        .into_any_element()
}
