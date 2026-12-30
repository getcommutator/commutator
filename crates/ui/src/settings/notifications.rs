//! Settings → Notifications: how the app reaches you (desktop banners,
//! chimes), then one table of what it tells you about, a column for each, on
//! the same status transitions (`shell::on_state_changed`).
//!
//! The ShortcutsPage arrangement: the page holds a working copy, every flip
//! emits [`NotificationsEvent::Changed`], and the shell persists it. Nothing
//! here talks RPC — all preferences are device-local UI settings.

use gpui::{AnyElement, Context, EventEmitter, SharedString, Window, div, prelude::*, px};

use crate::icons;
use crate::popover;
use crate::settings::{UiSettings, widgets};
use crate::sound::Sound;
use crate::theme::Theme;

/// Where macOS allows or silences an app's banners.
#[cfg(target_os = "macos")]
const SYSTEM_SETTINGS: &str = "x-apple.systempreferences:com.apple.preference.notifications";

/// Air between the table's Banner and Sound columns, each a switch wide, so
/// the last lines up with the switches above.
const COLUMN_GAP: f32 = 24.0;

/// Every choice on the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotificationPrefs {
    sound: bool,
    completion_sound: bool,
    input_sound: bool,
    failure_sound: bool,
    connection_sound: bool,
    desktop: bool,
    completion_banner: bool,
    input_banner: bool,
    failure_banner: bool,
    connection_banner: bool,
    background_only: bool,
    agent_updates: bool,
}

/// One switch's place in [`NotificationPrefs`].
type Flag = fn(&mut NotificationPrefs) -> &mut bool;

impl NotificationPrefs {
    pub fn of(settings: &UiSettings) -> Self {
        Self {
            sound: settings.sound_enabled,
            completion_sound: settings.sound_completion_enabled,
            input_sound: settings.sound_input_enabled,
            failure_sound: settings.sound_attention_enabled,
            connection_sound: settings.connection_sound_chosen(),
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
        settings.sound_attention_enabled = self.failure_sound;
        settings.sound_connection_enabled = Some(self.connection_sound);
        settings.notifications_enabled = self.desktop;
        settings.notifications_completion_enabled = self.completion_banner;
        settings.notifications_input_enabled = self.input_banner;
        settings.notifications_failure_enabled = self.failure_banner;
        settings.notifications_connection_enabled = self.connection_banner;
        settings.notifications_background_only = self.background_only;
        settings.agent_update_notifications = self.agent_updates;
    }
}

/// One line of the table: something that happens, and how it's told.
struct Event {
    id: &'static str,
    title: &'static str,
    detail: &'static str,
    icon: &'static str,
    banner: Flag,
    /// `None`: nothing plays for it.
    sound: Option<(Flag, Sound)>,
}

/// Named as the phones' Settings name them.
const EVENTS: [Event; 5] = [
    Event {
        id: "completion",
        title: "Run finished",
        detail: "An agent is done with what you asked.",
        icon: icons::LUCIDE_CIRCLE_CHECK,
        banner: |p| &mut p.completion_banner,
        sound: Some((|p| &mut p.completion_sound, Sound::Done)),
    },
    Event {
        id: "input",
        title: "Waiting on your input",
        detail: "An agent can't go on without your answer.",
        icon: icons::STATUS_QUESTION,
        banner: |p| &mut p.input_banner,
        sound: Some((|p| &mut p.input_sound, Sound::Request)),
    },
    Event {
        id: "failure",
        title: "Run failed",
        detail: "An agent stopped on an error.",
        icon: icons::DANGER_TRIANGLE,
        banner: |p| &mut p.failure_banner,
        sound: Some((|p| &mut p.failure_sound, Sound::Attention)),
    },
    Event {
        id: "connection",
        title: "Connection lost",
        detail: "This computer is offline or reconnecting.",
        icon: icons::WIFI_OFF,
        banner: |p| &mut p.connection_banner,
        sound: Some((|p| &mut p.connection_sound, Sound::Attention)),
    },
    Event {
        id: "agent-updates",
        title: "Agent updates",
        detail: "A new version of an agent is ready to install.",
        icon: icons::REFRESH,
        banner: |p| &mut p.agent_updates,
        sound: None,
    },
];

#[derive(Debug, Clone)]
pub enum NotificationsEvent {
    /// A toggle flipped — persist the complete notification preference set.
    Changed(NotificationPrefs),
}

pub struct NotificationsPage {
    scroll: widgets::PageScroll,
    prefs: NotificationPrefs,
    when_select: widgets::SelectState,
    /// A test went out: its row says what to do if nothing came.
    tested: bool,
}

impl EventEmitter<NotificationsEvent> for NotificationsPage {}

fn is_switch_activation(key: &str, is_held: bool) -> bool {
    !is_held && matches!(key, "enter" | "space")
}

impl NotificationsPage {
    pub fn new(prefs: NotificationPrefs) -> Self {
        Self {
            scroll: widgets::PageScroll::default(),
            prefs,
            when_select: widgets::SelectState::default(),
            tested: false,
        }
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        cx.emit(NotificationsEvent::Changed(self.prefs));
        cx.notify();
    }

    /// Flip a switch. Turning a sound on plays it: that's what it will be.
    fn toggle(&mut self, flag: Flag, sound: Option<Sound>, cx: &mut Context<Self>) {
        let value = flag(&mut self.prefs);
        *value = !*value;
        if let Some(sound) = sound
            && *value
        {
            crate::sound::play(sound);
        }
        self.changed(cx);
    }

    /// What a finished run looks and sounds like here, whatever has the focus.
    fn send_test(&mut self, cx: &mut Context<Self>) {
        if self.prefs.desktop {
            crate::notify::post("Test notification", "Banners from Commutator look like this", None);
        }
        if self.prefs.sound {
            crate::sound::play(Sound::Done);
        }
        self.tested = true;
        cx.notify();
    }

    /// A switch in its 40px-high target. Off with what it depends on
    /// (`available`), it stays a named switch for assistive tech, without
    /// focus or input.
    fn switch(
        &mut self,
        theme: &Theme,
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        available: bool,
        flag: Flag,
        sound: Option<Sound>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let id: SharedString = id.into();
        let on = *flag(&mut self.prefs);
        let accent = theme.accent;
        let selector = id.to_string();
        div()
            .id(id.clone())
            .debug_selector(move || selector)
            .flex_none()
            .w(px(widgets::SWITCH_WIDTH))
            .h(px(40.0))
            .flex()
            .items_center()
            .justify_center()
            .role(gpui::Role::Switch)
            .aria_label(label.into())
            .aria_toggled(if on { gpui::Toggled::True } else { gpui::Toggled::False })
            .child(widgets::toggle_switch(theme, on, id))
            .when(!available, |el| {
                el.opacity(0.4)
                    .aria_description("Unavailable while its parent setting is off")
            })
            .when(available, |el| {
                el.tab_index(0)
                    .focus_visible(move |style| style.border_2().border_color(accent))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle(flag, sound, cx)))
                    .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, _, cx| {
                        if is_switch_activation(&event.keystroke.key, event.is_held) {
                            cx.stop_propagation();
                            this.toggle(flag, sound, cx);
                        }
                    }))
            })
    }

    /// How it reaches you: banners (and when), sounds, and a way to see both.
    fn delivery(&mut self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let prefs = self.prefs;
        let when = prefs.desktop.then(|| {
            widgets::select("notifications-when", "Show banners", theme, |page: &mut Self| {
                &mut page.when_select
            })
            .options(
                ["When I'm in another app", "Always"].map(widgets::SelectOption::new),
                usize::from(!prefs.background_only),
            )
            .width(200.0)
            .on_select(|page, ix, _, cx| {
                page.prefs.background_only = ix == 0;
                page.changed(cx);
            })
            .render(&self.when_select, cx)
        });
        let banners = self.switch(
            theme,
            "notifications-desktop-toggle",
            "Banners",
            true,
            |p| &mut p.desktop,
            None,
            cx,
        );
        let sounds = self.switch(
            theme,
            "notifications-sound-toggle",
            "Sounds",
            true,
            |p| &mut p.sound,
            Some(Sound::Done),
            cx,
        );
        let any = prefs.desktop || prefs.sound;
        let test_detail = match (prefs.desktop, prefs.sound) {
            (true, _) if self.tested && cfg!(target_os = "macos") => {
                "No banner? Check that macOS allows them and no Focus is on."
            }
            (true, _) if self.tested => "No banner? Check your system's notification settings.",
            (true, true) => "See and hear what a finished run is like.",
            (true, false) => "See what a finished run is like.",
            (false, true) => "Hear what a finished run is like.",
            (false, false) => "Turn on banners or sounds to try them.",
        };
        #[cfg(target_os = "macos")]
        let system = (self.tested && prefs.desktop).then(|| {
            widgets::text_action(theme, widgets::ActionTone::Quiet, "Open System Settings")
                .id("notifications-system-settings")
                .tab_index(0)
                .role(gpui::Role::Button)
                .focus_visible(|s| s.border_2().border_color(theme.accent))
                .on_click(|_, _, cx| cx.open_url(SYSTEM_SETTINGS))
        });
        #[cfg(not(target_os = "macos"))]
        let system = None::<gpui::Div>;
        let test = widgets::text_action(theme, widgets::ActionTone::Filled, "Send a test")
            .id("notifications-test")
            .debug_selector(|| "notifications-test".into())
            .role(gpui::Role::Button)
            .when(!any, |el| el.opacity(0.4).cursor_default())
            .when(any, |el| {
                el.tab_index(0)
                    .focus_visible(|s| s.border_2().border_color(theme.accent))
                    .on_click(cx.listener(|this, _, _, cx| this.send_test(cx)))
            });
        widgets::section_card(theme)
            .mt_0()
            .child(
                widgets::card_row(theme, true)
                    .flex_nowrap()
                    .child(widgets::row_tile(theme, icons::BELL))
                    .child(row_text(theme, "Banners", "Shown even with the window closed."))
                    .children(when)
                    .child(banners),
            )
            .child(
                widgets::card_row(theme, false)
                    .child(widgets::row_tile(theme, icons::VOLUME_LOUD))
                    .child(row_text(theme, "Sounds", "Played while Commutator is open."))
                    .child(sounds),
            )
            .child(
                widgets::card_row(theme, false)
                    .flex_nowrap()
                    // As tall as the rows with a switch.
                    .min_h(px(65.0))
                    .child(widgets::row_tile(theme, icons::ACTION_PLAY))
                    .child(row_text(theme, "Try it", test_detail))
                    .children(system)
                    .child(test),
            )
    }

    /// What it tells you about: a row per event, a column per way.
    fn events(&mut self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let prefs = self.prefs;
        let heading = |label: &'static str, on: bool| {
            cell()
                .text_size(crate::typography::ui_rems(widgets::ROW_DESCRIPTION_SIZE))
                .text_color(theme.text_muted)
                .when(!on, |el| el.opacity(0.55))
                .child(label)
        };
        let head = widgets::card_row(theme, true)
            .min_h(px(36.0))
            .py(px(8.0))
            .flex_nowrap()
            .gap(px(COLUMN_GAP))
            .child(div().flex_1())
            .child(heading("Banner", prefs.desktop))
            .child(heading("Sound", prefs.sound));
        let rows: Vec<AnyElement> = EVENTS
            .iter()
            .map(|event| {
                let banner = self.switch(
                    theme,
                    format!("notifications-{}-banner", event.id),
                    format!("{}: banner", event.title),
                    prefs.desktop,
                    event.banner,
                    None,
                    cx,
                );
                let sound = event.sound.map(|(flag, sound)| {
                    self.switch(
                        theme,
                        format!("notifications-{}-sound", event.id),
                        format!("{}: sound", event.title),
                        prefs.sound,
                        flag,
                        Some(sound),
                        cx,
                    )
                });
                // Nothing can come of a row whose every way is off.
                let reachable = prefs.desktop || (prefs.sound && event.sound.is_some());
                widgets::card_row(theme, false)
                    .flex_nowrap()
                    .gap(px(COLUMN_GAP))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(16.0))
                            .when(!reachable, |el| el.opacity(0.55))
                            .child(widgets::row_tile(theme, event.icon))
                            .child(row_text(theme, event.title, event.detail)),
                    )
                    .child(cell().child(banner))
                    .child(cell().children(sound))
                    .into_any_element()
            })
            .collect();
        widgets::section_card(theme).mt_0().child(head).children(rows)
    }

    fn on_scroll_hovered(&mut self, hovered: &bool, _: &mut Window, cx: &mut Context<Self>) {
        if self.scroll.set_list_hovered(*hovered) {
            cx.notify();
        }
    }
}

/// A table cell, centered in its column.
fn cell() -> gpui::Div {
    div().flex_none().w(px(widgets::SWITCH_WIDTH)).flex().justify_center()
}

fn row_text(theme: &Theme, title: &'static str, detail: &'static str) -> gpui::Div {
    div()
        .flex_1()
        .min_w_0()
        .child(widgets::row_title(theme, title))
        .child(widgets::meta_line(theme, vec![div().child(detail).into_any_element()]))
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
        let delivery = self.delivery(&theme, cx);
        let events = self.events(&theme, cx);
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
                                .child(widgets::page_subtitle(
                                    &theme,
                                    "For this computer. Phones have their own, in the app's Settings.",
                                ))
                                .child(
                                    widgets::section(&theme, "How to reach you", delivery)
                                        .mt(px(24.0)),
                                )
                                .child(widgets::section(&theme, "What to tell you about", events)),
                        ),
                )
                .fade_overflow_y(&self.scroll.scroll),
            )
            .children(scrollbar)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_switch_is_stored_where_it_was_read_from() {
        let flags: Vec<Flag> = EVENTS
            .iter()
            .flat_map(|event| [Some(event.banner), event.sound.map(|(flag, _)| flag)])
            .flatten()
            .chain([
                (|p| &mut p.desktop) as Flag,
                |p| &mut p.sound,
                |p| &mut p.background_only,
            ])
            .collect();
        assert_eq!(flags.len(), 12);
        let mut seen = Vec::new();
        for flag in flags {
            let mut prefs = NotificationPrefs::of(&UiSettings::default());
            assert!(*flag(&mut prefs), "every switch starts on");
            *flag(&mut prefs) = false;
            assert!(!seen.contains(&prefs), "two switches share a preference");
            seen.push(prefs);
            let mut settings = UiSettings::default();
            prefs.store(&mut settings);
            assert_eq!(NotificationPrefs::of(&settings), prefs);
        }
    }

    #[test]
    fn switches_accept_enter_or_space_once_per_press() {
        assert!(is_switch_activation("enter", false));
        assert!(is_switch_activation("space", false));
        assert!(!is_switch_activation("escape", false));
        assert!(!is_switch_activation("space", true));
    }

    /// A click flips its own cell alone; a column whose way is off takes none.
    #[gpui::test]
    fn cells_flip_alone_and_rest_while_their_column_is_off(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            gpui_base::init(cx);
            cx.set_global(Theme::default());
        });
        let start = NotificationPrefs::of(&UiSettings::default());
        let (page, cx) = cx.add_window_view(|_, _| NotificationsPage::new(start));
        let mut click = |id: &'static str| {
            cx.update(|window, cx| window.draw(cx).clear());
            let at = cx.debug_bounds(id).unwrap_or_else(|| panic!("{id} is shown")).center();
            cx.simulate_click(at, gpui::Modifiers::default());
            cx.update(|_, cx| page.read(cx).prefs)
        };
        let mut want = NotificationPrefs { completion_banner: false, ..start };
        assert_eq!(click("notifications-completion-banner"), want);
        want.connection_sound = false;
        assert_eq!(click("notifications-connection-sound"), want);
        want.desktop = false;
        assert_eq!(click("notifications-desktop-toggle"), want);
        assert_eq!(click("notifications-input-banner"), want, "banners are off");
        want.input_sound = false;
        assert_eq!(click("notifications-input-sound"), want, "sounds are still on");
    }
}
