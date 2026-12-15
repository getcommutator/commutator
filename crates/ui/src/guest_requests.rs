//! Guest links (Labs): the open chat's link and what its guest wrote,
//! docked above the composer like the queue. A guest's message runs only when
//! the owner sends it (a queued message of the chat); Dismiss drops it. With
//! Send automatically on, the host's engine sends each one as it comes.
//! The link itself is made from the chat menu (Share with guest).

use gpui::{AnyElement, Context, ElementId, SharedString, Task, div, prelude::*, px};
use serde::Deserialize;

use commutator_rpc::methods;

use crate::composer::Composer;
use crate::theme::Theme;

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GuestShareView {
    guest_name: Option<String>,
    expires_at: i64,
    #[serde(default)]
    requests: Vec<GuestRequestView>,
    #[serde(default)]
    auto_send: bool,
}

#[derive(Clone, Deserialize)]
struct GuestRequestView {
    id: String,
    text: String,
}

/// The selected chat's `WatchGuestShare`, restarted when the selection moves.
#[derive(Default)]
pub(crate) struct GuestShareWatch {
    chat_id: Option<String>,
    view: Option<GuestShareView>,
    _task: Option<Task<()>>,
}

fn button(id: impl Into<ElementId>, label: &'static str, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex_none()
        .px(px(8.0))
        .py(px(2.0))
        .rounded(px(5.0))
        .cursor_pointer()
        .text_xs()
        .text_color(theme.text)
        .bg(crate::theme::ink(0.06))
        .hover(|style| style.bg(crate::theme::ink(0.12)))
        .child(label)
}

impl Composer {
    fn follow_guest_share(&mut self, cx: &mut Context<Self>) {
        let (chat_id, engine) = {
            let state = self.state.read(cx);
            (state.selected_chat.clone(), state.engine().cloned())
        };
        if self.guest_share.chat_id == chat_id {
            return;
        }
        self.guest_share = GuestShareWatch { chat_id: chat_id.clone(), ..Default::default() };
        let (Some(chat_id), Some(engine)) = (chat_id, engine) else {
            return;
        };
        // ponytail: one watch per selected chat, Lab on or off; an engine
        // without guest links refuses it and the strip stays away.
        self.guest_share._task = Some(cx.spawn(async move |this, cx| {
            let params = serde_json::json!({ "chatId": chat_id });
            let Ok(mut rx) = engine.client().subscribe_checked(methods::WATCH_GUEST_SHARE, params).await else {
                return;
            };
            while let Some(value) = rx.recv().await {
                let view = serde_json::from_value::<Option<GuestShareView>>(value).ok().flatten();
                let alive = this.update(cx, |this, cx| {
                    if this.guest_share.chat_id.as_deref() == Some(chat_id.as_str()) {
                        this.guest_share.view = view;
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    return;
                }
            }
        }));
    }

    fn guest_call(&mut self, method: &'static str, params: serde_json::Value, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        cx.spawn(async move |_, cx| {
            if let Err(error) = engine.client().call(method, params).await {
                cx.update(|cx| crate::toast::show(cx, crate::toast::ToastKind::Error, error.to_string()));
            }
        })
        .detach();
    }

    /// The strip, or `None` when the open chat isn't shared.
    pub(crate) fn render_guest_panel(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.follow_guest_share(cx);
        let view = self.guest_share.view.clone()?;
        let chat_id = self.guest_share.chat_id.clone()?;
        let theme = Theme::of(cx).clone();
        let until = chrono::DateTime::from_timestamp_millis(view.expires_at)
            .map(|at| at.with_timezone(&chrono::Local).format("%H:%M").to_string())
            .unwrap_or_default();
        let name = view.guest_name.clone().unwrap_or_else(|| "Guest".into());
        let heading = match &view.guest_name {
            Some(name) => format!("Shared with {name} until {until}"),
            None => format!("Guest link not opened yet · valid until {until}"),
        };
        let stop_chat = chat_id.clone();
        let auto_chat = chat_id.clone();
        let auto_on = view.auto_send;
        let auto = button("guest-auto-send", if auto_on { "Auto-send on" } else { "Send automatically" }, &theme)
            .when(auto_on, |b| b.bg(crate::theme::ink(0.16)))
            .tooltip(crate::tooltip::text_tooltip(if auto_on {
                "The guest's messages go straight to the agent. Click to hold them for Send again."
            } else {
                "Send the guest's messages to the agent as they come, with this chat's permissions."
            }))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.guest_call(
                    methods::SET_GUEST_AUTO_SEND,
                    serde_json::json!({ "chatId": auto_chat, "on": !auto_on }),
                    cx,
                )
            }));
        let mut panel = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .p(px(8.0))
            .rounded(px(10.0))
            .border_1()
            .border_color(theme.border)
            .bg(crate::popover::surface_bg(&theme))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .text_xs()
                    .text_color(theme.text_muted)
                    .child(div().flex_1().child(SharedString::from(heading)))
                    .child(auto)
                    .child(button("guest-stop", "Stop sharing", &theme).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.guest_call(
                                methods::STOP_GUEST_SHARE,
                                serde_json::json!({ "chatId": stop_chat }),
                                cx,
                            )
                        },
                    ))),
            );
        for request in view.requests {
            let resolve = |send: bool| {
                let chat_id = chat_id.clone();
                let id = request.id.clone();
                cx.listener(move |this: &mut Self, _, _, cx| {
                    this.guest_call(
                        methods::RESOLVE_GUEST_REQUEST,
                        serde_json::json!({ "chatId": chat_id, "id": id, "send": send }),
                        cx,
                    )
                })
            };
            panel = panel.child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_sm()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.text_muted)
                                    .child(SharedString::from(format!("{name} asks"))),
                            )
                            .child(div().line_clamp(4).child(SharedString::from(request.text.clone()))),
                    )
                    .child(
                        button(SharedString::from(format!("guest-send-{}", request.id)), "Send", &theme)
                            .on_click(resolve(true)),
                    )
                    .child(
                        button(SharedString::from(format!("guest-dismiss-{}", request.id)), "Dismiss", &theme)
                            .on_click(resolve(false)),
                    ),
            );
        }
        Some(panel.into_any_element())
    }
}
