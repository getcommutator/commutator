//! Agents' requests to change the MCP servers (Commutator MCP's
//! `request_mcp_change`), answered wherever the person is: the oldest one
//! waiting floats over every route as a card with Allow / Decline, until it's
//! answered. The engine asks through the app-wide `WatchMcpServers`
//! (`AppState::mcp_servers`) and refuses a request while no window follows
//! it, so this card is how every request reaches the person.
//!
//! Allowed, the change is the engine's to make (as Settings → MCP would make
//! it); a server it adds that signs in opens Settings → MCP on its sign-in.

use super::*;
use commutator_proto::{McpAuthKind, McpRequestStatus, McpRequestView, McpServersSnapshot};

use crate::settings::mcp::{self as mcp_page, McpPage};

const CARD_WIDTH: f32 = 360.0;
const EDGE: f32 = 16.0;

impl Shell {
    /// Settings → MCP, made once and kept.
    pub(super) fn ensure_mcp_page(&mut self, cx: &mut Context<Self>) -> Entity<McpPage> {
        let state = self.state.clone();
        self.mcp_page
            .get_or_insert_with(|| cx.new(|cx| McpPage::new(state, cx)))
            .clone()
    }

    /// The person's answer to request `id`. Allowed, a server it added that
    /// signs in in the browser starts its sign-in in Settings → MCP; anything
    /// else says it's done (or why it couldn't be).
    fn answer_mcp_request(&mut self, id: String, approve: bool, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        if !self.mcp_answering.insert(id.clone()) {
            return;
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            let params = serde_json::json!({ "id": id, "approve": approve });
            let answered = engine
                .client()
                .call(methods::RESOLVE_MCP_REQUEST, params)
                .await
                .map_err(|e| e.to_string())
                .and_then(|v| {
                    serde_json::from_value::<McpRequestView>(v).map_err(|e| e.to_string())
                });
            // The servers as they stand after it, to know what it made.
            let after = match &answered {
                Ok(view) if approve && view.status == McpRequestStatus::Approved => engine
                    .client()
                    .call(methods::LIST_MCP_SERVERS, serde_json::json!({}))
                    .await
                    .ok()
                    .and_then(|v| serde_json::from_value::<McpServersSnapshot>(v).ok()),
                _ => None,
            };
            this.update(cx, |shell, cx| {
                shell.mcp_answering.remove(&id);
                if let Some(after) = after.clone() {
                    shell.state.update(cx, |state, cx| {
                        if state.apply_mcp_servers(after) {
                            cx.notify();
                        }
                    });
                }
                match answered {
                    Err(error) => crate::toast::error(
                        cx,
                        format!("Couldn't answer the agent: {}", mcp_page::friendly(&error)),
                    ),
                    Ok(_) if !approve => {}
                    Ok(view) if view.status == McpRequestStatus::Failed => crate::toast::error(
                        cx,
                        format!(
                            "Couldn't do it for {}: {}",
                            view.title,
                            mcp_page::friendly(view.error.as_deref().unwrap_or(""))
                        ),
                    ),
                    Ok(view) => {
                        let signs_in = view.server_id.as_deref().and_then(|server| {
                            after
                                .as_ref()?
                                .servers
                                .iter()
                                .find(|s| s.id == server)
                                .filter(|s| {
                                    s.enabled
                                        && s.auth_kind == McpAuthKind::OAuth
                                        && s.status != commutator_proto::McpServerStatus::Connected
                                })
                                .map(|s| s.id.clone())
                        });
                        match signs_in {
                            Some(server) => {
                                shell.open_settings(SettingsSection::Mcp, cx);
                                let page = shell.ensure_mcp_page(cx);
                                page.update(cx, |page, cx| page.sign_in(server, cx));
                            }
                            None => crate::toast::success(cx, format!("Done: {}", view.title)),
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The oldest request waiting, as a card over the window's top-right
    /// corner; nothing when none waits.
    pub(super) fn render_mcp_request(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (request, waiting, who) = {
            let state = self.state.read(cx);
            let (request, waiting) =
                mcp_page::notice_request(state.mcp_servers.as_ref(), &self.mcp_answering)?;
            let who = mcp_page::request_who(request, &state.chats);
            (request.clone(), waiting, who)
        };
        let theme = Theme::of(cx).for_popup();
        let detail = mcp_page::request_detail(&request);
        let more = (waiting > 1).then(|| format!("{} more waiting", waiting - 1));
        let decline_id = request.id.clone();
        let allow_id = request.id.clone();
        let button = |id: &'static str, tone, label: &'static str| {
            settings::widgets::text_action(&theme, tone, label)
                .id(id)
                .tab_index(0)
                .role(gpui::Role::Button)
                .focus_visible(|s| s.border_2().border_color(theme.accent).opacity(1.0))
        };
        let card = div()
            .id("mcp-request-card")
            .role(gpui::Role::AlertDialog)
            .aria_label(mcp_page::request_title(&request))
            .w(px(CARD_WIDTH))
            .p(px(16.0))
            .rounded(px(popover::CARD_RADIUS))
            .border_1()
            .border_color(theme.border)
            .bg(popover::surface_bg(&theme))
            .occlude()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .text_color(theme.text)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        icon(icons::REMOTE_SERVER)
                            .size(px(16.0))
                            .flex_none()
                            .text_color(theme.text_muted),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(crate::typography::ui_rems(13.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child(SharedString::from(mcp_page::request_title(&request))),
                    ),
            )
            .child(
                div()
                    .text_size(crate::typography::ui_rems(12.5))
                    .text_color(theme.text_muted)
                    .child(SharedString::from(who)),
            )
            .when_some(detail, |el, detail| {
                el.child(
                    div()
                        .px(px(8.0))
                        .py(px(6.0))
                        .rounded(px(6.0))
                        .bg(crate::theme::ink(0.05))
                        .font_family(theme.font_mono.clone())
                        .text_size(crate::typography::ui_rems(11.5))
                        .child(SharedString::from(detail)),
                )
            })
            .child(
                div()
                    .text_size(crate::typography::ui_rems(12.0))
                    .text_color(theme.text_muted.opacity(0.75))
                    .child("Nothing changes until you allow it."),
            )
            .child(
                div()
                    .mt(px(6.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .text_size(crate::typography::ui_rems(11.5))
                            .text_color(theme.text_muted.opacity(0.75))
                            .children(more.map(SharedString::from)),
                    )
                    .child(
                        button(
                            "mcp-request-decline",
                            settings::widgets::ActionTone::Quiet,
                            "Decline",
                        )
                        .on_click(cx.listener(move |shell, _, _, cx| {
                            shell.answer_mcp_request(decline_id.clone(), false, cx)
                        })),
                    )
                    .child(
                        button(
                            "mcp-request-allow",
                            settings::widgets::ActionTone::Solid,
                            "Allow",
                        )
                        .on_click(cx.listener(move |shell, _, _, cx| {
                            shell.answer_mcp_request(allow_id.clone(), true, cx)
                        })),
                    ),
            );
        let viewport = window.viewport_size();
        let width = px(CARD_WIDTH
            .min(f32::from(viewport.width) - 2.0 * EDGE)
            .max(0.0));
        Some(
            gpui::deferred(
                gpui::anchored()
                    .position(gpui::point(
                        viewport.width - px(EDGE) - width,
                        px(Theme::TITLEBAR_HEIGHT + 8.0),
                    ))
                    .child(motion::fade_in(
                        SharedString::from(format!("mcp-request-{}", request.id)),
                        div().child(crate::frost::frosted(
                            popover::CARD_RADIUS,
                            crate::frost::MENU_BLUR,
                            card,
                        )),
                    )),
            )
            .with_priority(3)
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use commutator_proto::McpChange;

    fn shell(cx: &mut gpui::TestAppContext, path: &std::path::Path) -> gpui::WindowHandle<Shell> {
        cx.update(|cx| {
            gpui_base::init(cx);
            cx.set_global(Theme::default());
            crate::app_menus::init(cx);
            crate::history::init(
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
                cx,
            );
        });
        cx.add_window(|_, cx| {
            let state = cx.new(|_| AppState::new());
            Shell::new(
                state,
                EngineBootConfig {
                    data_dir: path.into(),
                    ipc_port: 0,
                    default_harness: commutator_proto::HarnessId::Mock,
                },
                cx,
            )
        })
    }

    fn request(id: &str) -> McpRequestView {
        McpRequestView {
            id: id.into(),
            change: McpChange::Remove {
                server: "linear".into(),
            },
            reason: None,
            chat_id: None,
            title: "Linear".into(),
            status: McpRequestStatus::Pending,
            server_id: None,
            error: None,
            created_at: 1,
        }
    }

    /// A pending request floats over the window until an answer is under
    /// way; with none waiting the card takes no room.
    #[gpui::test]
    fn a_waiting_request_shows_until_it_is_being_answered(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let window = shell(cx, dir.path());
        window
            .update(cx, |shell, window, cx| {
                assert!(
                    shell.render_mcp_request(window, cx).is_none(),
                    "nothing yet"
                );
                shell.state.update(cx, |state, _| {
                    state.apply_mcp_servers(McpServersSnapshot {
                        requests: vec![request("r1")],
                        ..Default::default()
                    });
                });
                assert!(shell.render_mcp_request(window, cx).is_some());
            })
            .unwrap();
        cx.update_window(window.into(), |_, window, cx| window.draw(cx).clear())
            .unwrap();
        window
            .update(cx, |shell, window, cx| {
                shell.mcp_answering.insert("r1".into());
                assert!(shell.render_mcp_request(window, cx).is_none());
            })
            .unwrap();
    }
}
