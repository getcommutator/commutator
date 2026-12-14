//! Settings → Labs: experimental agent tools, off until turned on. The
//! switches are this device's engine's ([`commutator_proto::LabsSettings`]),
//! read when a run starts, so a change reaches new turns.

use commutator_proto::LabsSettings;
use commutator_rpc::methods;
use gpui::{Context, Entity, Render, SharedString, Task, Window, div, prelude::*, px};

use super::widgets;
use crate::popover::{self, Loadable};
use crate::state::AppState;
use crate::theme::Theme;

/// One Lab: its switch's id, title and what it lets agents do.
struct Lab {
    key: &'static str,
    title: &'static str,
    description: &'static str,
    on: fn(&LabsSettings) -> bool,
    flip: fn(&mut LabsSettings),
}

const LABS: [Lab; 4] = [
    Lab {
        key: "request-secret",
        title: "Secret requests",
        description: "Agents can ask you for a secret (an API key, a password) with a card in the chat. The value goes only to this device.",
        on: |s| s.request_secret,
        flip: |s| s.request_secret = !s.request_secret,
    },
    Lab {
        key: "pull-request-watch",
        title: "Pull request watching",
        description: "Agents can watch a pull request and come back to the chat when it gets reviews, comments or CI results.",
        on: |s| s.pull_request_watch,
        flip: |s| s.pull_request_watch = !s.pull_request_watch,
    },
    Lab {
        key: "auto-device",
        title: "Automatic device choice",
        description: "A new chat in a project checked out on several devices starts on the one with the most free CPU and memory, weighted by your preference for each device below. Agents starting chats without naming a device do the same.",
        on: |s| s.auto_device,
        flip: |s| s.auto_device = !s.auto_device,
    },
    Lab {
        key: "guest-links",
        title: "Guest links",
        description: "Share a chat on this computer with one person through a browser link, no account needed, for 24 hours. What they write waits at the end of the chat until you send or dismiss it. Turning this off pauses every link.",
        on: |s| s.guest_links,
        flip: |s| s.guest_links = !s.guest_links,
    },
];

pub struct LabsPage {
    state: Entity<AppState>,
    scroll: widgets::PageScroll,
    settings: Loadable<LabsSettings>,
    error: Option<String>,
    task: Option<Task<()>>,
}

impl LabsPage {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let mut page = Self {
            state,
            scroll: widgets::PageScroll::default(),
            settings: Loadable::Idle,
            error: None,
            task: None,
        };
        page.request(None, cx);
        page
    }

    /// Reads the settings, or saves `save` (shown at once, put back if the
    /// save fails).
    fn request(&mut self, save: Option<LabsSettings>, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            self.settings = Loadable::Error("This device's engine isn't connected.".into());
            cx.notify();
            return;
        };
        let previous = match &self.settings {
            Loadable::Ready(settings) => Some(settings.clone()),
            _ => None,
        };
        let saving = save.is_some();
        let (method, params) = match save {
            Some(next) => {
                let params = serde_json::to_value(&next).unwrap();
                self.settings = Loadable::Ready(next);
                (methods::SET_LABS_SETTINGS, params)
            }
            None => {
                self.settings = Loadable::Loading;
                (methods::GET_LABS_SETTINGS, serde_json::json!({}))
            }
        };
        self.error = None;
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(method, params)
                .await
                .map_err(|error| match error {
                    commutator_rpc::RpcError::UnknownMethod(_) => {
                        "Update Commutator on this device to use Labs.".to_string()
                    }
                    _ => error.to_string(),
                })
                .and_then(|value| {
                    serde_json::from_value::<LabsSettings>(value).map_err(|e| e.to_string())
                });
            this.update(cx, |page, cx| {
                match result {
                    Ok(settings) => page.settings = Loadable::Ready(settings),
                    Err(error) if saving => {
                        page.error = Some(error);
                        if let Some(previous) = previous {
                            page.settings = Loadable::Ready(previous);
                        }
                    }
                    Err(error) => page.settings = Loadable::Error(error),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// One device's auto_device preference: a pill per weight, as T3 Code
    /// offers them. Normal is stored as no entry.
    fn device_weight_row(
        theme: &Theme,
        device: &commutator_proto::Device,
        settings: &LabsSettings,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let current = settings.device_weight(&device.id);
        let mut pills = div().flex().flex_row().flex_wrap().gap(px(4.0));
        for (weight, label) in commutator_proto::DEVICE_WEIGHTS {
            let selected = weight == current;
            let pill = if selected {
                widgets::badge_active(theme, label)
            } else {
                widgets::badge(theme, label)
            };
            let (id, settings) = (device.id.clone(), settings.clone());
            pills = pills.child(
                pill.id(SharedString::from(format!("labs-device-weight-{}-{weight}", device.id)))
                    .tab_index(0)
                    .role(gpui::Role::Button)
                    .aria_label(SharedString::from(format!("{}: {label}", device.name)))
                    .aria_toggled(if selected { gpui::Toggled::True } else { gpui::Toggled::False })
                    .focus_visible(|s| s.border_1().border_color(theme.accent))
                    .cursor_pointer()
                    .on_click(cx.listener(move |page, _, _, cx| {
                        let mut next = settings.clone();
                        if weight == 50 {
                            next.device_weights.remove(&id);
                        } else {
                            next.device_weights.insert(id.clone(), weight);
                        }
                        page.request(Some(next), cx);
                    })),
            );
        }
        widgets::card_row(theme, false)
            .min_h(px(44.0))
            .py(px(8.0))
            .child(
                div()
                    .flex_1()
                    .min_w(px(120.0))
                    .pl(px(12.0))
                    .text_size(crate::typography::ui_rems(widgets::ROW_DESCRIPTION_SIZE))
                    .text_color(theme.text_muted)
                    .child(device.name.clone()),
            )
            .child(pills)
    }

    fn on_scroll_hovered(&mut self, hovered: &bool, _: &mut Window, cx: &mut Context<Self>) {
        if self.scroll.set_list_hovered(*hovered) {
            cx.notify();
        }
    }
}

impl popover::ScrollRailHost for LabsPage {
    fn rail_bar(&mut self) -> &mut popover::MenuScrollbarState {
        self.scroll.rail_bar()
    }

    fn rail_scroll(&self) -> Option<gpui::ScrollHandle> {
        self.scroll.rail_scroll()
    }
}

impl Render for LabsPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).for_settings_surface();
        let settings = match &self.settings {
            Loadable::Ready(settings) => Some(settings.clone()),
            _ => None,
        };
        let mut card = widgets::section_card(&theme);
        for (ix, lab) in LABS.iter().enumerate() {
            let on = settings.as_ref().is_some_and(|s| (lab.on)(s));
            let flip = lab.flip;
            let title = lab.title;
            let row = widgets::card_row(&theme, ix == 0)
                .child(
                    div()
                        .flex_1()
                        .min_w(px(160.0))
                        .flex()
                        .flex_col()
                        .child(widgets::row_title(&theme, title))
                        .child(
                            div()
                                .mt(px(Theme::TEXT_STACK_GAP))
                                .text_size(crate::typography::ui_rems(
                                    widgets::ROW_DESCRIPTION_SIZE,
                                ))
                                .line_height(crate::typography::ui_rems(16.0))
                                .text_color(theme.text_muted)
                                .child(lab.description),
                        ),
                )
                .child(
                    widgets::toggle_switch(&theme, on, format!("labs-{}", lab.key))
                        .id(SharedString::from(format!("labs-{}-toggle", lab.key)))
                        .tab_index(0)
                        .role(gpui::Role::Switch)
                        .aria_label(title)
                        .aria_toggled(if on { gpui::Toggled::True } else { gpui::Toggled::False })
                        .focus_visible(|s| s.border_2().border_color(theme.accent).opacity(1.0))
                        .when(settings.is_none(), |el| el.opacity(0.5))
                        .when_some(settings.clone(), |el, settings| {
                            el.cursor_pointer().on_click(cx.listener(move |page, _, _, cx| {
                                let mut next = settings.clone();
                                flip(&mut next);
                                page.request(Some(next), cx);
                            }))
                        }),
                );
            card = card.child(row);
            // Automatic device choice: how much to prefer each device.
            if lab.key == "auto-device"
                && on
                && let Some(settings) = &settings
            {
                let devices = self.state.read(cx).devices.clone();
                if devices.len() >= 2 {
                    for device in &devices {
                        card = card.child(Self::device_weight_row(&theme, device, settings, cx));
                    }
                }
            }
        }

        let column = widgets::page_column()
            .child(widgets::page_header(&theme, "Labs", None))
            .child(widgets::page_subtitle(
                &theme,
                "Experimental features on this device, off until you turn them on. They may change or go away. A change reaches new turns and new chats.",
            ))
            .child(card)
            .when_some(self.error.clone(), |el, error| el.child(widgets::error_strip(&theme, error)))
            .when_some(
                match &self.settings {
                    Loadable::Error(error) => Some(error.clone()),
                    _ => None,
                },
                |el, error| el.child(widgets::error_strip(&theme, error)),
            );

        let scrollbar = popover::rail(self, "labs-settings-page-scrollbar", &theme, cx);
        div()
            .id("labs-settings-page-host")
            .relative()
            .size_full()
            .on_hover(cx.listener(Self::on_scroll_hovered))
            .child(
                crate::edge_fade::edge_faded(
                    16.0,
                    true,
                    true,
                    div()
                        .id("labs-settings-page")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll.scroll)
                        .child(column),
                )
                .fade_overflow_y(&self.scroll.scroll),
            )
            .children(scrollbar)
    }
}
