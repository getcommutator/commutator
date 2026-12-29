//! Agents' simulator tools (Commutator MCP's `simulator_*`), which come the
//! way of the browser's (`browser_agent.rs`) and work on the calling chat's
//! simulator tabs, where the person watches.
use super::*;
use crate::simulator::{Device, SimulatorSurface, agent};
use gpui::WeakEntity;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

/// How long `simulator_open` waits: less than the engine does for its answer.
const OPEN_WITHIN: Duration = Duration::from_secs(50);

fn is(device: &Device, wanted: &str) -> bool {
    device.udid.eq_ignore_ascii_case(wanted) || device.name.eq_ignore_ascii_case(wanted)
}

impl Shell {
    fn chat_simulators(&self, chat: &str) -> Vec<(u64, Entity<SimulatorSurface>)> {
        self.right_tabs
            .get(chat)
            .into_iter()
            .flatten()
            .filter_map(|surface| match surface {
                RightSurface::Simulator(id) => self.simulators.get(id).map(|(s, _)| (*id, s.clone())),
                _ => None,
            })
            .collect()
    }

    /// The tab showing `device`, else the one the chat's panel shows, else its newest.
    fn agent_simulator(&self, chat: &str, device: Option<&str>, cx: &App) -> Option<Entity<SimulatorSurface>> {
        let tabs = self.chat_simulators(chat);
        let shown = self.panels.get(chat).right_active;
        match device {
            Some(wanted) => tabs.iter().find(|(_, s)| s.read(cx).device().is_some_and(|d| is(d, wanted))),
            None => tabs.iter().find(|(id, _)| RightSurface::Simulator(*id) == shown).or(tabs.last()),
        }
        .map(|(_, simulator)| simulator.clone())
    }
}

pub(super) async fn carry_out(
    this: &WeakEntity<Shell>,
    chat: String,
    op: &str,
    request: &Value,
    cx: &mut gpui::AsyncWindowContext,
) -> Result<Value, String> {
    let gone = |_| "the Commutator window closed".to_string();
    let wanted = request["device"].as_str();
    let tab = this
        .update(cx, |this, cx| this.agent_simulator(&chat, wanted, cx))
        .map_err(gone)?;
    match op {
        "simulator_devices" => {
            let devices = cx.background_spawn(async { agent::list() }).await?;
            let rows: Vec<Value> = devices
                .iter()
                .map(|d| json!({ "id": d.udid, "name": d.name, "runtime": d.runtime, "running": d.booted }))
                .collect();
            Ok(json!({ "devices": rows }))
        }
        "simulator_open" => {
            let shown = tab.filter(|tab| tab.read_with(cx, |s, _| s.device().is_some()));
            let tab = match shown {
                Some(tab) => tab,
                None => {
                    let devices = cx.background_spawn(async { agent::list() }).await?;
                    let device = match wanted {
                        Some(wanted) => devices
                            .into_iter()
                            .find(|d| is(d, wanted))
                            .ok_or_else(|| format!("no simulator {wanted:?}: simulator_devices lists them"))?,
                        None => devices.into_iter().find(|d| d.booted).ok_or(
                            "no simulator is running: say which `device` to start (simulator_devices lists them)",
                        )?,
                    };
                    this.update_in(cx, |this, window, cx| {
                        if !this.state.read(cx).chats.iter().any(|row| row.id == chat) {
                            return Err("this chat isn't in this Commutator window".to_string());
                        }
                        let idle = this
                            .chat_simulators(&chat)
                            .into_iter()
                            .find(|(_, s)| s.read(cx).device().is_none());
                        let tab = match idle {
                            Some((_, tab)) => tab,
                            None => this.add_simulator_surface_in(chat.clone(), window, cx).1,
                        };
                        tab.update(cx, |tab, cx| tab.show(device, cx));
                        // The person sees the agent's tab in the chat's panel.
                        this.panels.update(&chat, |p| p.changes_open = true);
                        cx.notify();
                        Ok(tab)
                    })
                    .map_err(gone)??
                }
            };
            let since = Instant::now();
            while !tab.read_with(cx, |tab, _| tab.ready())? {
                if since.elapsed() > OPEN_WITHIN {
                    return Ok(json!({ "starting": true, "note": "It is still starting: call simulator_open again to go on waiting." }));
                }
                cx.background_executor().timer(Duration::from_millis(200)).await;
            }
            agent::screenshot(&tab, cx).await
        }
        "simulator_screenshot" | "simulator_act" => {
            let tab = tab.ok_or("no such simulator tab beside this chat: simulator_open opens one")?;
            if op == "simulator_act" {
                agent::act(&tab, request, cx).await
            } else {
                agent::screenshot(&tab, cx).await
            }
        }
        other => Err(format!("unknown simulator call: {other}")),
    }
}
