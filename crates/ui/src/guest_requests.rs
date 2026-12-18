//! Guest links (Labs): the open chat's guests and what they wrote, docked
//! above the composer like the queue. A guest's message runs only when the
//! owner sends it (a queued message of the chat); Dismiss drops it. With
//! Send automatically on, the host's engine sends each one as it comes.
//! The first link is made from the chat menu (Share with guest); + makes one
//! for each more person, and each guest can be removed on their own.

use std::time::Duration;

use gpui::{AnyElement, Context, SharedString, Task, div, prelude::*, px};
use serde::Deserialize;

use commutator_rpc::methods;

use crate::composer::{Composer, QUEUE_COMPOSER_OVERLAP};
use crate::icons::{self, icon};
use crate::theme::Theme;
use crate::tooltip::text_tooltip;

// The Todo and background trays' measures, so the stack reads as one.
const ROW_HEIGHT: f32 = 32.0;
const ROW_PAD_X: f32 = 8.0;
const TEXT_SIZE: f32 = 12.5;
const ACTION_SIZE: f32 = 24.0;
const SIDE_INSET: f32 = 16.0;
const TOOLTIP_DELAY: Duration = Duration::from_millis(350);

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GuestShareView {
    guest_name: Option<String>,
    expires_at: i64,
    /// Empty from an engine with one guest a link (`guest_name` is theirs).
    #[serde(default)]
    guests: Vec<GuestView>,
    #[serde(default)]
    requests: Vec<GuestRequestView>,
    #[serde(default)]
    auto_send: bool,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GuestView {
    id: String,
    name: Option<String>,
    /// Their profile photo, when they joined signed in.
    #[serde(default)]
    picture: Option<String>,
    expires_at: i64,
}

#[derive(Clone, Deserialize)]
struct GuestRequestView {
    id: String,
    text: String,
    #[serde(default)]
    attachments: Vec<GuestAttachmentView>,
    /// Who wrote it (empty from an engine with one guest a link).
    #[serde(default)]
    name: String,
}

#[derive(Clone, Deserialize)]
struct GuestAttachmentView {
    name: String,
}

/// The selected chat's `WatchGuestShare`, restarted when the selection moves.
#[derive(Default)]
pub(crate) struct GuestShareWatch {
    chat_id: Option<String>,
    view: Option<GuestShareView>,
    _task: Option<Task<()>>,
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
                // `{"share": view}`; an engine from before that sends the view bare.
                let view = value.get("share").cloned().unwrap_or(value);
                let view = serde_json::from_value::<Option<GuestShareView>>(view).ok().flatten();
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

    /// A link for one more person, copied.
    fn invite_guest(&mut self, chat_id: String, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        cx.spawn(async move |_, cx| {
            let reply =
                engine.client().call(methods::SHARE_CHAT_WITH_GUEST, serde_json::json!({ "chatId": chat_id })).await;
            cx.update(|cx| match reply {
                Ok(reply) => {
                    if let Some(url) = reply["url"].as_str() {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(url.to_owned()));
                    }
                    crate::toast::show(
                        cx,
                        crate::toast::ToastKind::Success,
                        "Link for one more guest copied: one browser, 24 hours.",
                    );
                }
                Err(error) => crate::toast::show(cx, crate::toast::ToastKind::Error, error.to_string()),
            });
        })
        .detach();
    }

    /// The tray, or `None` when the open chat isn't shared. It tops the
    /// composer's tray stack, one step narrower than the `trays_below` under it.
    pub(crate) fn render_guest_panel(&mut self, trays_below: usize, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.follow_guest_share(cx);
        let view = self.guest_share.view.clone()?;
        let chat_id = self.guest_share.chat_id.clone()?;
        let theme = Theme::of(cx).clone();
        let until = |ms: i64| {
            chrono::DateTime::from_timestamp_millis(ms)
                .map(|at| until_label(at.with_timezone(&chrono::Local), chrono::Local::now()))
                .unwrap_or_default()
        };
        // One guest reads as before, in the header; more get a row each.
        let many = view.guests.len() > 1;
        let (who, when) = match (&view.guest_name, many) {
            (_, true) => (format!("{} guests", view.guests.len()), String::new()),
            (Some(name), false) => (name.clone(), format!("until {}", until(view.expires_at))),
            (None, false) => ("Guest link".to_owned(), format!("not opened yet · until {}", until(view.expires_at))),
        };
        // A message's author, when there's anyone else it could be from.
        let named = many || view.requests.iter().any(|r| Some(&r.name) != view.guests.first().and_then(|g| g.name.as_ref()));

        let invite_chat = chat_id.clone();
        let invite = div()
            .id("guest-invite")
            .role(gpui::Role::Button)
            .aria_label("Invite another guest")
            .size(px(ACTION_SIZE))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(5.0))
            .cursor_pointer()
            .hover(|s| s.bg(crate::theme::ink(0.07)))
            .tooltip(text_tooltip("Invite another guest: copies a new link for one more browser"))
            .tooltip_show_delay(TOOLTIP_DELAY)
            .on_click(cx.listener(move |this, _, _, cx| this.invite_guest(invite_chat.clone(), cx)))
            .child(icon(icons::PLUS).size(px(14.0)).text_color(theme.text_muted));

        let auto_chat = chat_id.clone();
        let auto_on = view.auto_send;
        let auto = div()
            .id("guest-auto-send")
            .role(gpui::Role::Switch)
            .aria_label("Auto-send")
            .flex_none()
            .flex()
            .items_center()
            .gap(px(6.0))
            .pl(px(8.0))
            .cursor_pointer()
            .text_size(px(TEXT_SIZE))
            .text_color(theme.text_faint)
            .tooltip(text_tooltip(if auto_on {
                "The guest's messages go straight to the agent. Turn off to hold them for Send."
            } else {
                "Send the guest's messages to the agent as they arrive, with this chat's permissions."
            }))
            .tooltip_show_delay(TOOLTIP_DELAY)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.guest_call(
                    methods::SET_GUEST_AUTO_SEND,
                    serde_json::json!({ "chatId": auto_chat, "on": !auto_on }),
                    cx,
                )
            }))
            .child("Auto-send")
            .child(crate::settings::widgets::toggle_switch(&theme, auto_on, "guest-auto-send"));

        let stop_chat = chat_id.clone();
        // A red stop, like a background command's: it ends the link for good.
        let danger = theme.danger;
        let stop = div()
            .id("guest-stop")
            .role(gpui::Role::Button)
            .aria_label("Stop sharing")
            .size(px(ACTION_SIZE))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(5.0))
            .cursor_pointer()
            .hover(move |s| s.bg(danger.opacity(0.14)))
            .tooltip(text_tooltip("Stop sharing"))
            .tooltip_show_delay(TOOLTIP_DELAY)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.guest_call(methods::STOP_GUEST_SHARE, serde_json::json!({ "chatId": stop_chat }), cx)
            }))
            .child(icon(icons::STOP).size(px(10.0)).text_color(danger));

        let header = div()
            .h(px(ROW_HEIGHT))
            .px(px(ROW_PAD_X))
            .flex()
            .items_center()
            .gap(px(8.0))
            // One guest who joined signed in shows their photo; otherwise the people mark.
            .child(match view.guests.first().filter(|g| !many && g.picture.is_some()) {
                Some(guest) => crate::pull_requests::avatar(guest.picture.clone(), guest.name.as_deref().unwrap_or("?"), 14.0, &theme),
                None => icon(icons::LUCIDE_USERS).size(px(14.0)).text_color(theme.text_muted).into_any_element(),
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_baseline()
                    .gap(px(6.0))
                    .text_size(px(TEXT_SIZE))
                    .child(div().flex_none().font_weight(gpui::FontWeight::MEDIUM).text_color(theme.text).child(who))
                    .child(div().min_w_0().truncate().text_color(theme.text_faint).child(when)),
            )
            .child(invite)
            .child(auto)
            .child(stop);

        let mut surface = crate::queue::queue_panel_surface(&theme, cx.has_active_drag()).child(header);
        for guest in view.guests.iter().filter(|_| many) {
            let remove_chat = chat_id.clone();
            let guest_id = guest.id.clone();
            let remove = div()
                .id(SharedString::from(format!("guest-remove-{}", guest.id)))
                .role(gpui::Role::Button)
                .aria_label("Remove this guest")
                .size(px(ACTION_SIZE))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(5.0))
                .cursor_pointer()
                .hover(move |s| s.bg(danger.opacity(0.14)))
                .tooltip(text_tooltip("Remove this guest: their link ends"))
                .tooltip_show_delay(TOOLTIP_DELAY)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.guest_call(
                        methods::REMOVE_GUEST,
                        serde_json::json!({ "chatId": remove_chat, "guestId": guest_id }),
                        cx,
                    )
                }))
                .child(icon(icons::LUCIDE_USER_ROUND_X).size(px(13.0)).text_color(theme.text_muted));
            let (name, note) = match &guest.name {
                Some(name) => (name.clone(), format!("until {}", until(guest.expires_at))),
                None => ("Link".to_owned(), format!("not opened yet · until {}", until(guest.expires_at))),
            };
            surface = surface.child(
                div()
                    .h(px(ROW_HEIGHT))
                    .pl(px(ROW_PAD_X + 22.0))
                    .pr(px(ROW_PAD_X))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .text_size(px(TEXT_SIZE))
                    .when(guest.name.is_some(), |row| {
                        row.child(crate::pull_requests::avatar(guest.picture.clone(), &name, 14.0, &theme))
                    })
                    .child(div().flex_none().font_weight(gpui::FontWeight::MEDIUM).text_color(theme.text).child(name))
                    .child(div().flex_1().min_w_0().truncate().text_color(theme.text_faint).child(note))
                    .child(remove),
            );
        }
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
            let send = div()
                .id(SharedString::from(format!("guest-send-{}", request.id)))
                .role(gpui::Role::Button)
                .aria_label("Send to the agent")
                .flex_none()
                .h(px(ACTION_SIZE))
                .px(px(8.0))
                .flex()
                .items_center()
                .rounded(px(6.0))
                .cursor_pointer()
                .text_size(px(11.5))
                .text_color(theme.text_muted)
                .hover(|s| s.bg(crate::theme::ink(0.07)).text_color(theme.text))
                .tooltip(text_tooltip("Send to the agent as a queued message"))
                .tooltip_show_delay(TOOLTIP_DELAY)
                .on_click(resolve(true))
                .child("Send");
            // A stop square, as the queue's and a background command's: the
            // message never reaches the agent.
            let dismiss = div()
                .id(SharedString::from(format!("guest-dismiss-{}", request.id)))
                .role(gpui::Role::Button)
                .aria_label("Dismiss")
                .size(px(ACTION_SIZE))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(5.0))
                .cursor_pointer()
                .hover(move |s| s.bg(danger.opacity(0.14)))
                .tooltip(text_tooltip("Dismiss"))
                .tooltip_show_delay(TOOLTIP_DELAY)
                .on_click(resolve(false))
                .child(icon(icons::STOP).size(px(10.0)).text_color(theme.text_muted));
            // One line per message, like the queue; the whole text on hover.
            let mut line = request.text.split_whitespace().collect::<Vec<_>>().join(" ");
            // The guest's files ride along with Send; name them after the text.
            if !request.attachments.is_empty() {
                let names: Vec<&str> = request.attachments.iter().map(|a| a.name.as_str()).collect();
                let files = names.join(", ");
                line = if line.is_empty() { files } else { format!("{line} · {files}") };
            }
            surface = surface.child(
                div()
                    .id(SharedString::from(format!("guest-request-{}", request.id)))
                    .h(px(ROW_HEIGHT))
                    .pl(px(ROW_PAD_X + 22.0))
                    .pr(px(ROW_PAD_X))
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .rounded(px(crate::queue::ROW_RADIUS))
                    .hover(|s| s.bg(theme.element_hover))
                    .when(named && !request.name.is_empty(), |row| {
                        row.child(
                            div()
                                .flex_none()
                                .mr(px(2.0))
                                .text_size(px(TEXT_SIZE))
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(theme.text_muted)
                                .child(request.name.clone()),
                        )
                    })
                    .child(
                        div()
                            .id(SharedString::from(format!("guest-text-{}", request.id)))
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(TEXT_SIZE))
                            .text_color(theme.text)
                            .tooltip(text_tooltip(request.text.clone()))
                            .tooltip_show_delay(TOOLTIP_DELAY)
                            .child(line),
                    )
                    .child(send)
                    .child(dismiss),
            );
        }
        // The lowest strip hides behind the tray below; keep the last row clear.
        let surface = surface.child(div().h(px(2.0)));

        Some(
            div()
                .mx(px(SIDE_INSET * (trays_below + 1) as f32))
                .mb(px(-(Theme::SPACE_SM + QUEUE_COMPOSER_OVERLAP)))
                .child(crate::frost::frosted(crate::queue::PANEL_RADIUS, crate::frost::MENU_BLUR, surface))
                .into_any_element(),
        )
    }
}

/// When a link ends, as the tray says it: `18:01` today, `tomorrow 18:01`,
/// else the date too.
fn until_label(at: chrono::DateTime<chrono::Local>, now: chrono::DateTime<chrono::Local>) -> String {
    let time = at.format("%H:%M");
    match (at.date_naive() - now.date_naive()).num_days() {
        0 => time.to_string(),
        1 => format!("tomorrow {time}"),
        _ => format!("{} {time}", at.format("%b %-d")),
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    #[test]
    fn a_link_ending_tomorrow_says_so() {
        let at = |d, h| chrono::Local.with_ymd_and_hms(2026, 12, d, h, 1, 0).unwrap();
        assert_eq!(super::until_label(at(15, 18), at(15, 9)), "18:01");
        assert_eq!(super::until_label(at(16, 18), at(15, 19)), "tomorrow 18:01");
        assert_eq!(super::until_label(at(18, 18), at(15, 19)), "Dec 18 18:01");
    }
}
