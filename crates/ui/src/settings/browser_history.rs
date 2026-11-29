//! Settings › Browser › History (Zeron's `settings/browser_history`): one card
//! for what's kept (whether, and clearing a span of it); under it the pages
//! themselves, searched from one field and laid out by day, as a browser's
//! history is read. Each row is the site's initial, the page's title and
//! address, and the time it was visited; pointed at or reached from the keys,
//! a × to forget it shows in the time's place.

use chrono::{Datelike, Local, TimeZone};
use gpui::{
    AnyElement, Context, Entity, SharedString, Subscription, Window, div, prelude::*, px,
};

use crate::browser::history::{self, History, Visit};
use crate::composer::{ComposerInput, ComposerInputEvent};
use crate::popover;
use crate::settings::widgets;
use crate::theme::Theme;

/// The spans history clears over, and how far back each reaches.
const SPANS: [(&str, Option<i64>); 5] = [
    ("Last hour", Some(3_600)),
    ("Last day", Some(86_400)),
    ("Last week", Some(7 * 86_400)),
    ("Last four weeks", Some(28 * 86_400)),
    ("All time", None),
];
/// How many visits the list shows (more as asked).
const SHOWN: usize = 50;

pub struct BrowserHistory {
    search: Entity<ComposerInput>,
    span: usize,
    span_select: widgets::SelectState,
    shown: usize,
    _search_events: Subscription,
}

impl BrowserHistory {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| ComposerInput::new("Search history", cx));
        let events = cx.subscribe(&search, |this: &mut Self, _, event, cx| {
            if matches!(event, ComposerInputEvent::Edited) {
                this.shown = SHOWN;
                cx.notify();
            }
        });
        Self {
            search,
            span: 0,
            span_select: widgets::SelectState::default(),
            shown: SHOWN,
            _search_events: events,
        }
    }

    fn settings_card(&self, theme: &Theme, total: usize, cx: &mut Context<Self>) -> AnyElement {
        let keep = History::keeping(cx);
        let text = |first: bool, title: &'static str, body: String| {
            widgets::card_row(theme, first).child(
                div()
                    .flex_1()
                    .min_w(px(160.0))
                    .child(widgets::row_title(theme, title))
                    .child(widgets::meta_line(theme, vec![div().child(body).into_any_element()])),
            )
        };
        let switch = widgets::toggle_switch(theme, keep, "browser-keep-history")
            .id("browser-keep-history")
            .cursor_pointer()
            .tab_index(0)
            .role(gpui::Role::Switch)
            .aria_label("Keep history")
            .aria_toggled(if keep { gpui::Toggled::True } else { gpui::Toggled::False })
            .focus_visible(|s| s.border_2().border_color(theme.accent).opacity(1.0))
            .on_click(cx.listener(move |_, _, _, cx| {
                History::set_keeping(!keep, cx);
                cx.notify();
            }));
        let span = widgets::select("browser-history-span", "Clear over", theme, |p: &mut Self| {
            &mut p.span_select
        })
        .options(SPANS.map(|(label, _)| widgets::SelectOption::new(label)), self.span)
        .width(144.0)
        .on_select(|this, ix, _, cx| {
            this.span = ix;
            cx.notify();
        })
        .render(&self.span_select, cx);
        let clear = widgets::text_action(theme, widgets::ActionTone::Quiet, "Clear")
            .id("browser-history-clear")
            .tab_index(0)
            .role(gpui::Role::Button)
            .aria_label("Clear history")
            .when(total == 0, |el| el.opacity(0.45))
            .when(total > 0, |el| {
                el.on_click(cx.listener(|this, _, _, cx| {
                    let since = SPANS[this.span].1.map(|back| chrono::Utc::now().timestamp() - back);
                    History::clear(since, cx);
                    cx.notify();
                }))
            });
        let pages = match total {
            1 => "1 page kept.".to_string(),
            n => format!("{n} pages kept."),
        };
        widgets::section_card(theme)
            .mt(px(8.0))
            .child(
                text(true, "Keep history", "Pages the browser tabs open are kept on this Mac.".into())
                    .child(switch),
            )
            .child(
                text(false, "Clear history", pages).child(
                    div().flex_none().flex().items_center().gap(px(8.0)).child(span).child(clear),
                ),
            )
            .into_any_element()
    }

    fn visit_row(&self, theme: &Theme, ix: usize, first: bool, visit: &Visit, cx: &mut Context<Self>) -> AnyElement {
        let group = SharedString::from(format!("browser-visit-{ix}"));
        let initial = history::site_name(history::host(&visit.url))
            .chars()
            .next()
            .map(|c| c.to_uppercase().to_string())
            .unwrap_or_default();
        let address = history::short(&visit.url).to_string();
        let title = visit.title.clone().filter(|t| !t.is_empty()).unwrap_or_else(|| address.clone());
        let clock = Local
            .timestamp_opt(visit.at, 0)
            .single()
            .map(|at| at.format("%H:%M").to_string())
            .unwrap_or_default();
        let url = visit.url.clone();
        let tile = div()
            .flex_none()
            .size(px(20.0))
            .rounded(px(5.0))
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_center();
        let tile = match History::icon(&visit.url, cx) {
            Some(icon) => tile.child(gpui::img(icon).size(px(16.0))),
            None => tile
                .bg(theme.wash(0.08))
                .text_size(crate::typography::ui_rems(11.0))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text_muted)
                .child(SharedString::from(initial)),
        };
        // Washed edge to edge under the pointer (the card's corners clip it),
        // the divider still inset to the text.
        let row = widgets::card_row(theme, first)
            .child(tile)
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .child(widgets::row_title(theme, title).whitespace_nowrap().overflow_hidden().text_ellipsis())
                    .child(widgets::meta_line(
                        theme,
                        vec![div()
                            .min_w_0()
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(SharedString::from(address))
                            .into_any_element()],
                    )),
            )
            .child(
                div()
                    .flex_none()
                    .relative()
                    .flex()
                    .items_center()
                    .justify_end()
                    .min_w(px(44.0))
                    .h(px(24.0))
                    .child(
                        div()
                            .text_size(crate::typography::ui_rems(12.0))
                            .text_color(theme.text_faint)
                            .group_hover(group.clone(), |s| s.opacity(0.0))
                            .child(SharedString::from(clock)),
                    )
                    .child(
                        div()
                            .id(("browser-history-forget", ix))
                            .absolute()
                            .right_0()
                            .top(px(1.0))
                            .size(px(22.0))
                            .rounded(px(6.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|s| s.bg(theme.glass_hover()))
                            .opacity(0.0)
                            .group_hover(group.clone(), |s| s.opacity(1.0))
                            .focus_visible(|s| s.opacity(1.0))
                            .tab_index(0)
                            .role(gpui::Role::Button)
                            .aria_label("Remove from history")
                            .child(
                                crate::icons::icon(crate::icons::CLOSE)
                                    .size(px(12.0))
                                    .text_color(theme.text_muted),
                            )
                            .on_click(cx.listener(move |_, _, _, cx| {
                                History::forget(&url, cx);
                                cx.notify();
                            })),
                    ),
            );
        div()
            .group(group)
            .hover(|s| s.bg(theme.wash(0.04)))
            .child(row)
            .into_any_element()
    }
}

/// What a day is called over its pages: Today, Yesterday, else its date (with
/// its year only when it isn't this one's).
fn day_name(day: chrono::NaiveDate, today: chrono::NaiveDate) -> String {
    if day == today {
        "Today".into()
    } else if Some(day) == today.pred_opt() {
        "Yesterday".into()
    } else if day.year() == today.year() {
        day.format("%a, %b %-d").to_string()
    } else {
        day.format("%b %-d, %Y").to_string()
    }
}

impl Render for BrowserHistory {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).for_settings_surface();
        let query = self.search.read(cx).text().trim().to_lowercase();
        let all = History::visits(cx).to_vec();
        let total = all.len();
        let matching: Vec<Visit> = all
            .into_iter()
            .filter(|v| {
                query.is_empty()
                    || format!("{} {}", v.url, v.title.as_deref().unwrap_or("")).to_lowercase().contains(&query)
            })
            .collect();
        let more = matching.len() > self.shown;
        let today = Local::now().date_naive();

        // The visits shown, by day, the latest day first.
        let mut days: Vec<(chrono::NaiveDate, Vec<AnyElement>)> = Vec::new();
        for (ix, visit) in matching.iter().take(self.shown).enumerate() {
            let day = Local
                .timestamp_opt(visit.at, 0)
                .single()
                .map_or(today, |at| at.date_naive());
            if days.last().is_none_or(|(d, _)| *d != day) {
                days.push((day, Vec::new()));
            }
            let rows = &mut days.last_mut().expect("pushed above").1;
            let row = self.visit_row(&theme, ix, rows.is_empty(), visit, cx);
            rows.push(row);
        }

        let empty = (total == 0).then(|| {
            let body = if History::keeping(cx) {
                "Pages the browser tabs open show up here."
            } else {
                "Keep history is off."
            };
            widgets::section_card(&theme).mt(px(20.0)).child(
                widgets::card_row(&theme, true).child(
                    div()
                        .flex_1()
                        .child(widgets::row_title(&theme, "No history yet"))
                        .child(widgets::meta_line(&theme, vec![div().child(body).into_any_element()])),
                ),
            )
        });
        let search = (total > 0).then(|| {
            div().mt(px(20.0)).child(popover::dialog_field(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        crate::icons::icon(crate::icons::MAGNIFER)
                            .size(px(14.0))
                            .text_color(theme.text_muted),
                    )
                    .child(div().flex_1().child(self.search.clone()))
                    .into_any_element(),
            ))
        });
        let none_match = (total > 0 && matching.is_empty()).then(|| {
            div()
                .mt(px(16.0))
                .flex()
                .justify_center()
                .text_size(crate::typography::ui_rems(12.0))
                .text_color(theme.text_muted)
                .child("No pages match.")
        });
        let show_more = more.then(|| {
            div().mt(px(12.0)).flex().justify_center().child(
                widgets::text_action(&theme, widgets::ActionTone::Quiet, "Show more")
                    .id("browser-history-more")
                    .tab_index(0)
                    .role(gpui::Role::Button)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.shown += SHOWN;
                        cx.notify();
                    })),
            )
        });

        div()
            .flex()
            .flex_col()
            .child(widgets::section_label(&theme, "History").mt(px(28.0)))
            .child(self.settings_card(&theme, total, cx))
            .children(empty)
            .children(search)
            .children(days.into_iter().map(|(day, rows)| {
                div()
                    .flex()
                    .flex_col()
                    .mt(px(20.0))
                    .child(widgets::details_label(&theme, day_name(day, today)))
                    .child(widgets::section_card(&theme).mt(px(8.0)).children(rows))
            }))
            .children(none_match)
            .children(show_more)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_read_as_a_browsers_history_does() {
        let d = |y, m, day| chrono::NaiveDate::from_ymd_opt(y, m, day).unwrap();
        let today = d(2026, 11, 29);
        assert_eq!(day_name(today, today), "Today");
        assert_eq!(day_name(d(2026, 11, 28), today), "Yesterday");
        assert_eq!(day_name(d(2026, 11, 27), today), "Fri, Nov 27");
        assert_eq!(day_name(d(2025, 3, 4), today), "Mar 4, 2025");
    }
}
