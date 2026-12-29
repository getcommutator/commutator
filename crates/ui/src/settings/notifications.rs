//! Settings → Notifications: independently configurable session chimes plus
//! desktop banners on the same status transitions (`shell::on_state_changed`).
//!
//! The ShortcutsPage arrangement: the page holds a working copy, every flip
//! emits [`NotificationsEvent::Changed`], and the shell persists it. Nothing
//! here talks RPC — all preferences are device-local UI settings.

use gpui::{Context, EventEmitter, SharedString, Window, div, prelude::*, px};

use crate::icons;
use crate::popover;
use crate::settings::{UiSettings, widgets};
use crate::theme::Theme;

/// Every switch on the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotificationPrefs {
    sound: bool,
    completion_sound: bool,
    input_sound: bool,
    attention_sound: bool,
    desktop: bool,
    completion_banner: bool,
    input_banner: bool,
    failure_banner: bool,
    connection_banner: bool,
    background_only: bool,
    agent_updates: bool,
}

impl NotificationPrefs {
    pub fn of(settings: &UiSettings) -> Self {
        Self {
            sound: settings.sound_enabled,
            completion_sound: settings.sound_completion_enabled,
            input_sound: settings.sound_input_enabled,
            attention_sound: settings.sound_attention_enabled,
            desktop: settings.notifications_enabled,
            completion_banner: settings.notifications_completion_enabled,
            input_banner: settings.notifications_input_enabled,
            failure_banner: settings.notifications_failure_enabled,
            connection_banner: settings.notifications_connection_enabled,
            background_only: settings.notifications_background_only,
            agent_updates: settings.agent_update_notifications,
        }
    }

    pub fn store(self, settings: &mut UiSettings) {
        settings.sound_enabled = self.sound;
        settings.sound_completion_enabled = self.completion_sound;
        settings.sound_input_enabled = self.input_sound;
        settings.sound_attention_enabled = self.attention_sound;
        settings.notifications_enabled = self.desktop;
        settings.notifications_completion_enabled = self.completion_banner;
        settings.notifications_input_enabled = self.input_banner;
        settings.notifications_failure_enabled = self.failure_banner;
        settings.notifications_connection_enabled = self.connection_banner;
        settings.notifications_background_only = self.background_only;
        settings.agent_update_notifications = self.agent_updates;
    }
}

#[derive(Debug, Clone)]
pub enum NotificationsEvent {
    /// A toggle flipped — persist the complete notification preference set.
    Changed(NotificationPrefs),
}

pub struct NotificationsPage {
    scroll: widgets::PageScroll,
    prefs: NotificationPrefs,
}

impl EventEmitter<NotificationsEvent> for NotificationsPage {}

#[derive(Clone, Copy)]
enum NotificationPreference {
    Sound,
    CompletionSound,
    InputSound,
    AttentionSound,
    Desktop,
    CompletionBanner,
    InputBanner,
    FailureBanner,
    ConnectionBanner,
    BackgroundOnly,
    AgentUpdates,
}

fn is_switch_activation(key: &str, is_held: bool) -> bool {
    !is_held && matches!(key, "enter" | "space")
}

fn interactive_switch(
    element: gpui::Stateful<gpui::Div>,
    accent: gpui::Hsla,
    preference: NotificationPreference,
    cx: &mut Context<NotificationsPage>,
) -> gpui::Stateful<gpui::Div> {
    element
        .tab_index(0)
        .focus_visible(move |style| style.border_2().border_color(accent))
        .cursor_pointer()
        .on_click(cx.listener(move |this, _, _, cx| {
            this.toggle(preference, cx);
        }))
        .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, _, cx| {
            if is_switch_activation(&event.keystroke.key, event.is_held) {
                cx.stop_propagation();
                this.toggle(preference, cx);
            }
        }))
}

impl NotificationsPage {
    pub fn new(prefs: NotificationPrefs) -> Self {
        Self {
            scroll: widgets::PageScroll::default(),
            prefs,
        }
    }

    fn toggle(&mut self, preference: NotificationPreference, cx: &mut Context<Self>) {
        let prefs = &mut self.prefs;
        let value = match preference {
            NotificationPreference::Sound => &mut prefs.sound,
            NotificationPreference::CompletionSound => &mut prefs.completion_sound,
            NotificationPreference::InputSound => &mut prefs.input_sound,
            NotificationPreference::AttentionSound => &mut prefs.attention_sound,
            NotificationPreference::Desktop => &mut prefs.desktop,
            NotificationPreference::CompletionBanner => &mut prefs.completion_banner,
            NotificationPreference::InputBanner => &mut prefs.input_banner,
            NotificationPreference::FailureBanner => &mut prefs.failure_banner,
            NotificationPreference::ConnectionBanner => &mut prefs.connection_banner,
            NotificationPreference::BackgroundOnly => &mut prefs.background_only,
            NotificationPreference::AgentUpdates => &mut prefs.agent_updates,
        };
        *value = !*value;
        cx.emit(NotificationsEvent::Changed(self.prefs));
        cx.notify();
    }

    fn on_scroll_hovered(&mut self, hovered: &bool, _: &mut Window, cx: &mut Context<Self>) {
        if self.scroll.set_list_hovered(*hovered) {
            cx.notify();
        }
    }
}

impl popover::ScrollRailHost for NotificationsPage {
    fn rail_bar(&mut self) -> &mut popover::MenuScrollbarState {
        self.scroll.rail_bar()
    }

    fn rail_scroll(&self) -> Option<gpui::ScrollHandle> {
        self.scroll.rail_scroll()
    }
}

impl Render for NotificationsPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).for_settings_surface();
        let accent = theme.accent;
        let NotificationPrefs {
            sound,
            completion_sound,
            input_sound,
            attention_sound,
            desktop,
            completion_banner,
            input_banner,
            failure_banner,
            connection_banner,
            background_only,
            agent_updates,
        } = self.prefs;
        let toggle = |id: &'static str, label: &'static str, enabled: bool, interactive: bool| {
            // Keep the visual inside its 56×40 activation target.
            // Disabled subordinate controls remain named switches in the
            // accessibility tree, but have no focus or input handlers.
            div()
                .id(id)
                .flex_none()
                .w(px(widgets::SWITCH_WIDTH))
                .h(px(40.0))
                .flex()
                .items_center()
                .justify_center()
                .role(gpui::Role::Switch)
                .aria_label(label)
                .aria_toggled(if enabled {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
                .when(!interactive, |el| {
                    el.aria_description("Unavailable while its parent setting is off")
                })
                .child(widgets::toggle_switch(&theme, enabled, id))
        };
        let card = widgets::section_card(&theme)
            .mt_0()
            .child(
                widgets::card_row(&theme, true)
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(160.0))
                            .flex()
                            .flex_col()
                            .child(widgets::row_title(&theme, "Session sounds")),
                    )
                    .child(interactive_switch(
                        toggle("notifications-sound-toggle", "Session sounds", sound, true),
                        accent,
                        NotificationPreference::Sound,
                        cx,
                    )),
            )
            .child(
                widgets::card_row(&theme, false)
                    .when(!sound, |el| el.opacity(0.55))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(160.0))
                            .flex()
                            .flex_col()
                            .child(widgets::row_title(&theme, "Task completed")),
                    )
                    .child(
                        toggle(
                            "notifications-completion-sound-toggle",
                            "Task completed sound",
                            completion_sound,
                            sound,
                        )
                        .when(sound, |el| {
                            interactive_switch(
                                el,
                                accent,
                                NotificationPreference::CompletionSound,
                                cx,
                            )
                        }),
                    ),
            )
            .child(
                widgets::card_row(&theme, false)
                    .when(!sound, |el| el.opacity(0.55))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(160.0))
                            .flex()
                            .flex_col()
                            .child(widgets::row_title(&theme, "Input required")),
                    )
                    .child(
                        toggle(
                            "notifications-input-sound-toggle",
                            "Input required sound",
                            input_sound,
                            sound,
                        )
                        .when(sound, |el| {
                            interactive_switch(el, accent, NotificationPreference::InputSound, cx)
                        }),
                    ),
            )
            .child(
                widgets::card_row(&theme, false)
                    .when(!sound, |el| el.opacity(0.55))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(160.0))
                            .flex()
                            .flex_col()
                            .child(widgets::row_title(&theme, "Errors and disconnections")),
                    )
                    .child(
                        toggle(
                            "notifications-attention-sound-toggle",
                            "Errors and disconnections sound",
                            attention_sound,
                            sound,
                        )
                        .when(sound, |el| {
                            interactive_switch(
                                el,
                                accent,
                                NotificationPreference::AttentionSound,
                                cx,
                            )
                        }),
                    ),
            );
        // One per kind, named as the phones' Settings name them.
        let kinds = [
            (
                "notifications-completion-toggle",
                "Run finished",
                icons::LUCIDE_CIRCLE_CHECK,
                completion_banner,
                NotificationPreference::CompletionBanner,
            ),
            (
                "notifications-input-toggle",
                "Waiting on your input",
                icons::STATUS_QUESTION,
                input_banner,
                NotificationPreference::InputBanner,
            ),
            (
                "notifications-failure-toggle",
                "Run failed",
                icons::DANGER_TRIANGLE,
                failure_banner,
                NotificationPreference::FailureBanner,
            ),
            (
                "notifications-connection-toggle",
                "Connection lost",
                icons::WIFI_OFF,
                connection_banner,
                NotificationPreference::ConnectionBanner,
            ),
        ]
        .map(|(id, title, icon, enabled, preference)| {
            widgets::card_row(&theme, false)
                .when(!desktop, |el| el.opacity(0.55))
                .child(widgets::row_tile(&theme, icon))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(widgets::row_title(&theme, title)),
                )
                .child(toggle(id, title, enabled, desktop).when(desktop, |el| {
                    interactive_switch(el, accent, preference, cx)
                }))
        });
        let desktop_card = widgets::section_card(&theme)
            .mt_0()
            .child(
                widgets::card_row(&theme, true)
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(160.0))
                            .flex()
                            .flex_col()
                            .child(widgets::row_title(&theme, "Desktop notifications")),
                    )
                    .child(interactive_switch(
                        toggle(
                            "notifications-desktop-toggle",
                            "Desktop notifications",
                            desktop,
                            true,
                        ),
                        accent,
                        NotificationPreference::Desktop,
                        cx,
                    )),
            )
            .children(kinds)
            .child(
                widgets::card_row(&theme, false)
                    .when(!desktop, |el| el.opacity(0.55))
                    .child(widgets::row_tile(&theme, icons::REFRESH))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(widgets::row_title(&theme, "Agent updates"))
                            .child(widgets::meta_line(
                                &theme,
                                vec![
                                    div()
                                        .child(SharedString::from(
                                            "Show a banner when monitored agent CLIs have updates.",
                                        ))
                                        .into_any_element(),
                                ],
                            )),
                    )
                    .child(
                        toggle(
                            "notifications-agent-updates-toggle",
                            "Agent update notifications",
                            agent_updates,
                            desktop,
                        )
                        .when(desktop, |el| {
                            interactive_switch(el, accent, NotificationPreference::AgentUpdates, cx)
                        }),
                    ),
            )
            .child(
                // Sub-option of the banner row: dimmed + inert while banners
                // are off (the harnesses not-installed treatment).
                widgets::card_row(&theme, false)
                    .when(!desktop, |el| el.opacity(0.55))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(160.0))
                            .flex()
                            .flex_col()
                            .child(widgets::row_title(&theme, "Only when in the background")),
                    )
                    .child(
                        toggle(
                            "notifications-background-toggle",
                            "Only notify when Commutator is in the background",
                            background_only,
                            desktop,
                        )
                        .when(desktop, |el| {
                            interactive_switch(
                                el,
                                accent,
                                NotificationPreference::BackgroundOnly,
                                cx,
                            )
                        }),
                    ),
            );

        let scrollbar = popover::rail(self, "notifications-page-scrollbar", &theme, cx);
        div()
            .id("notifications-page-host")
            .relative()
            .size_full()
            .on_hover(cx.listener(Self::on_scroll_hovered))
            .child(
                crate::edge_fade::edge_faded(
                    16.0,
                    true,
                    true,
                    div()
                        .id("notifications-page")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll.scroll)
                        .child(
                            widgets::page_column()
                                .child(widgets::page_header(&theme, "Notifications", None))
                                .child(
                                    widgets::section(&theme, "Desktop", desktop_card).mt(px(24.0)),
                                )
                                .child(widgets::section(&theme, "Sounds", card)),
                        ),
                )
                .fade_overflow_y(&self.scroll.scroll),
            )
            .children(scrollbar)
    }
}

#[cfg(test)]
mod tests {
    use super::{NotificationPrefs, is_switch_activation};
    use crate::settings::UiSettings;

    #[test]
    fn every_switch_is_stored_where_it_was_read_from() {
        let on = NotificationPrefs::of(&UiSettings::default());
        let mut one_off = [on; 11];
        for (ix, prefs) in one_off.iter_mut().enumerate() {
            let flag = match ix {
                0 => &mut prefs.sound,
                1 => &mut prefs.completion_sound,
                2 => &mut prefs.input_sound,
                3 => &mut prefs.attention_sound,
                4 => &mut prefs.desktop,
                5 => &mut prefs.completion_banner,
                6 => &mut prefs.input_banner,
                7 => &mut prefs.failure_banner,
                8 => &mut prefs.connection_banner,
                9 => &mut prefs.background_only,
                _ => &mut prefs.agent_updates,
            };
            assert!(*flag, "every switch starts on");
            *flag = false;
            let mut settings = UiSettings::default();
            prefs.store(&mut settings);
            assert_eq!(NotificationPrefs::of(&settings), *prefs);
        }
    }

    #[test]
    fn switches_accept_enter_or_space_once_per_press() {
        assert!(is_switch_activation("enter", false));
        assert!(is_switch_activation("space", false));
        assert!(!is_switch_activation("escape", false));
        assert!(!is_switch_activation("space", true));
    }
}
