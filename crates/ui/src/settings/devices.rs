//! Settings → Devices (feature-inventory §1.5): the device registry — name,
//! platform, last-seen, an Online/Offline badge, a "This device" badge, click-to-copy id,
//! and a Rename dialog (Mutate renameDevice). A Cloud device reads "Cloud"
//! and, while its sandbox sleeps, "Asleep" rather than a last-seen time.
//! Add a server mints a one-time pair code (MintPairCode) and shows the
//! one-line install for another machine. The Engine row says which build
//! runs and, when a newer one is installed, offers a reload (StopEngine:
//! the app reconnects and starts the installed one).

use chrono::{DateTime, Utc};
use gpui::{
    AnyElement, ClipboardItem, Context, Entity, SharedString, Subscription, Task, Window, div,
    prelude::*, px,
};
use std::collections::HashMap;
use std::time::{Duration, Instant};

use commutator_proto::WorkspaceScope;
use commutator_update::{InstallMethod, UpdateState, UpdateStatus};
use commutator_rpc::methods;

use crate::composer::{ComposerInput, ComposerInputEvent};
use crate::popover;
use crate::settings::widgets;
use crate::state::AppState;
use crate::theme::Theme;

/// A device that pinged within this window shows a presence dot (engines
/// heartbeat every 15s; 70s tolerates a couple of missed beats).
pub const DEVICE_ONLINE_WINDOW_SECS: i64 = 70;

/// Presence: last-seen within the online window (future timestamps count). Pure.
pub fn device_online(last_seen: Option<DateTime<Utc>>, now: DateTime<Utc>) -> bool {
    last_seen
        .is_some_and(|at| now.signed_duration_since(at).num_seconds() <= DEVICE_ONLINE_WINDOW_SECS)
}

/// Compact last-seen line. Pure.
pub fn format_last_seen(last_seen: Option<DateTime<Utc>>, now: DateTime<Utc>) -> String {
    let Some(at) = last_seen else {
        return "never seen".to_string();
    };
    let secs = now.signed_duration_since(at).num_seconds();
    if secs < 60 {
        "just now".to_string()
    } else if secs < 3600 {
        format!("{}m ago", secs / 60)
    } else if secs < 86_400 {
        format!("{}h ago", secs / 3600)
    } else {
        format!("{}d ago", secs / 86_400)
    }
}

/// Scope-aware copy: a local registry describes only the active local
/// workspace and must not imply that account device metadata is already live.
pub fn devices_subtitle(scope: Option<WorkspaceScope>) -> &'static str {
    match scope {
        Some(WorkspaceScope::Local) => "Devices in this local workspace.",
        Some(WorkspaceScope::Synced) => "Devices synced to this workspace.",
        Some(WorkspaceScope::Development) | None => "Devices in this workspace.",
    }
}

/// What reloading the engine costs, said under the banner. Pure.
pub fn reload_note(working: usize) -> String {
    match working {
        0 => "Reload to start it. It takes a few seconds.".to_string(),
        1 => "1 chat is working, so it didn't restart. Reloading stops it; it picks up again after."
            .to_string(),
        n => format!(
            "{n} chats are working, so it didn't restart. Reloading stops them; they pick up again after."
        ),
    }
}

/// The one-liner that adds a machine (the server's install.sh, with the
/// pair code). Pure.
pub fn install_command(server: &str, code: &str) -> String {
    format!(
        "curl -fsSL {server}/install.sh | sh -s -- --code {code}",
        server = server.trim_end_matches('/')
    )
}

/// How much longer a pair code stays good, as `9:32`; expired codes say so.
/// Pure.
pub fn pair_countdown(expires_in: u64, minted: Instant, now: Instant) -> String {
    let left = expires_in.saturating_sub(now.saturating_duration_since(minted).as_secs());
    match left {
        0 => "expired".to_string(),
        secs => format!("{}:{:02}", secs / 60, secs % 60),
    }
}

/// The commit a build id was built from (its part before the build-time
/// seconds): what tells two engines apart at a glance. Pure.
pub fn build_commit(build: &str) -> &str {
    build.split('.').next().unwrap_or(build)
}

/// Whether the update asked under `update_id` is over on the device: its
/// report for that id left InProgress, or (an older engine, no id) nothing
/// newer is left to install. Pure.
pub fn update_ended(status: &UpdateStatus, update_id: &str) -> bool {
    match &status.update {
        Some(report) if !update_id.is_empty() && report.id == update_id => {
            report.state != UpdateState::InProgress
        }
        _ => !status.update_available,
    }
}

/// How another device's engine takes an update from here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateRoute {
    /// It installs the update itself (`ApplyUpdate`).
    Apply,
    /// A Linux server the old installer laid out as a plain binary, which
    /// can't replace itself: run the current installer there instead, which
    /// installs the newest release in the layout that can.
    Reinstall,
}

/// Whether and how `status`'s update can be installed from here. Pure.
pub fn update_route(status: &UpdateStatus, platform: &str) -> Option<UpdateRoute> {
    if !status.update_available || status.held.is_some() {
        return None;
    }
    match status.can_apply_remotely {
        // Older engines don't say: try, and show their refusal.
        Some(true) | None => Some(UpdateRoute::Apply),
        Some(false)
            if platform == "linux" && status.install == Some(InstallMethod::Unmanaged) =>
        {
            Some(UpdateRoute::Reinstall)
        }
        Some(false) => None,
    }
}

/// The installer this app ships, run on a server in a unit of its own: it
/// stops the engine `RunCommand` runs in, which would take a plain child down
/// with it. `PATH` is the login shell's, which the installer writes into the
/// engine's service for the agents it starts.
pub fn reinstall_command() -> String {
    use base64::Engine as _;
    let script = base64::engine::general_purpose::STANDARD
        .encode(include_str!("../../../../scripts/install.sh"));
    format!(
        "f=\"$HOME/.commutator/install.sh\" && mkdir -p \"$HOME/.commutator\" && \
         printf %s '{script}' | base64 -d > \"$f\" && \
         systemd-run --user --collect --quiet --setenv=PATH=\"$PATH\" sh \"$f\""
    )
}

/// How long an update may take before the page stops waiting for it.
const UPDATE_PATIENCE: Duration = Duration::from_secs(180);

struct RenameDialog {
    device_id: String,
    input: Entity<ComposerInput>,
    _events: Subscription,
}

/// A minted pair code (MintPairCode) and the server it signs a machine in
/// to: the Add a server dialog's live state.
struct PairDialog {
    server: String,
    code: String,
    /// Seconds the code stays good for, counted from `minted`.
    expires_in: u64,
    minted: Instant,
}

impl PairDialog {
    /// The command the dialog shows and copies.
    fn command(&self) -> String {
        install_command(&self.server, &self.code)
    }
}

pub struct DevicesPage {
    state: Entity<AppState>,
    scroll: widgets::PageScroll,
    rename: Option<RenameDialog>,
    /// Add a server: a minted pair code, and the minting task while one runs.
    pair: Option<PairDialog>,
    pair_task: Option<Task<()>>,
    /// Keeps the pair code's countdown re-rendering while the dialog is open.
    pair_clock: Option<Task<()>>,
    /// Device id whose id-chip shows "Copied" right now ("add-server-command"
    /// while the install one-liner's Copy shows it).
    copied: Option<String>,
    error: Option<SharedString>,
    task: Option<Task<()>>,
    copy_task: Option<Task<()>>,
    /// This device's engine runs an older binary than the one installed (an
    /// update or a rebuild it couldn't restart into): the chats working in it.
    engine_reload: Option<usize>,
    reload_task: Option<Task<()>>,
    /// Other devices' engines: each online one's `UpdateStatus` stream
    /// (followed through its restarts by this engine), by device id.
    remote_updates: HashMap<String, UpdateStatus>,
    update_watches: HashMap<String, Task<()>>,
    /// Updates asked of a device (`ApplyUpdate`) that haven't ended yet: the
    /// update id it answered with, empty until it answers.
    applying: HashMap<String, String>,
    /// This device's background settings (`GetBackgroundSettings`), as the
    /// engine sent them; `None` until read, or when it doesn't answer.
    background: Option<serde_json::Value>,
    background_task: Option<Task<()>>,
    /// One CloudStatus read per visit (kept alive, never polled).
    _observe: Subscription,
}

impl DevicesPage {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&state, |page, _, cx| {
            page.watch_remote_updates(cx);
            cx.notify();
        });
        let mut page = Self {
            state,
            scroll: widgets::PageScroll::default(),
            rename: None,
            pair: None,
            pair_task: None,
            pair_clock: None,
            copied: None,
            error: None,
            task: None,
            copy_task: None,
            engine_reload: None,
            reload_task: None,
            remote_updates: HashMap::new(),
            update_watches: HashMap::new(),
            applying: HashMap::new(),
            background: None,
            background_task: None,
            _observe: observe,
        };
        page.check_engine(cx);
        page.background_settings(None, cx);
        page.watch_remote_updates(cx);
        page
    }

    /// Follow `UpdateStatus` of every other online device not followed yet.
    /// A watch that fails or ends drops out, so the next state change (a
    /// presence heartbeat at the latest) asks again.
    fn watch_remote_updates(&mut self, cx: &mut Context<Self>) {
        let (engine, targets) = {
            let state = self.state.read(cx);
            let Some(engine) = state.engine().cloned() else {
                return;
            };
            let now = Utc::now();
            let targets: Vec<String> = state
                .listed_devices()
                .filter(|d| state.local_device_id.as_deref() != Some(d.id.as_str()))
                .filter(|d| state.device_online(&d.id, now))
                .filter(|d| !self.update_watches.contains_key(&d.id))
                .map(|d| d.id.clone())
                .collect();
            (engine, targets)
        };
        for device_id in targets {
            let engine = engine.clone();
            let id = device_id.clone();
            let task = cx.spawn(async move |this, cx| {
                let params = serde_json::json!({ "targetDeviceId": id });
                if let Ok(mut stream) = engine
                    .client()
                    .subscribe_checked(methods::UPDATE_STATUS, params)
                    .await
                {
                    while let Some(value) = stream.recv().await {
                        let Ok(status) = serde_json::from_value::<UpdateStatus>(value) else {
                            continue;
                        };
                        let alive = this.update(cx, |page, cx| {
                            if page
                                .applying
                                .get(&id)
                                .is_some_and(|update_id| update_ended(&status, update_id))
                            {
                                page.applying.remove(&id);
                            }
                            page.remote_updates.insert(id.clone(), status);
                            cx.notify();
                        });
                        if alive.is_err() {
                            return;
                        }
                    }
                }
                // Not reached, or the stream ended: retry on a later change.
                cx.background_executor().timer(Duration::from_secs(15)).await;
                this.update(cx, |page, _| page.update_watches.remove(&id)).ok();
            });
            self.update_watches.insert(device_id, task);
        }
    }

    /// Install the newest release on another device; its `UpdateStatus`
    /// (followed through the restart) says when it's done.
    fn apply_remote_update(&mut self, device_id: String, cx: &mut Context<Self>) {
        let route = {
            let state = self.state.read(cx);
            let platform = state
                .listed_devices()
                .find(|d| d.id == device_id)
                .map(|d| d.platform.clone())
                .unwrap_or_default();
            self.remote_updates
                .get(&device_id)
                .and_then(|status| update_route(status, &platform))
        };
        let (Some(route), Some(engine)) = (route, self.state.read(cx).engine().cloned()) else {
            return;
        };
        if self.applying.contains_key(&device_id) {
            return;
        }
        self.applying.insert(device_id.clone(), String::new());
        let id = device_id;
        cx.spawn(async move |this, cx| {
            let result = match route {
                UpdateRoute::Apply => engine
                    .client()
                    .call(
                        methods::APPLY_UPDATE,
                        serde_json::json!({ "targetDeviceId": id }),
                    )
                    .await
                    .map(|reply| reply["updateId"].as_str().unwrap_or_default().to_owned())
                    .map_err(|err| err.to_string()),
                UpdateRoute::Reinstall => engine
                    .client()
                    .call(
                        methods::RUN_COMMAND,
                        serde_json::json!({
                            "targetDeviceId": id,
                            "command": reinstall_command(),
                            "timeoutMs": 60_000,
                        }),
                    )
                    .await
                    .map_err(|err| err.to_string())
                    .and_then(|outcome| match outcome["exitCode"].as_i64() {
                        Some(0) => Ok(String::new()),
                        _ => Err(outcome["output"].as_str().unwrap_or("").trim().to_owned()),
                    }),
            };
            let asked = this.update(cx, |page, cx| {
                match result {
                    Ok(update_id) => {
                        // Older engines answer no id: their new version ends it.
                        let ended = page
                            .remote_updates
                            .get(&id)
                            .is_some_and(|status| update_ended(status, &update_id));
                        if ended {
                            page.applying.remove(&id);
                        } else {
                            page.applying.insert(id.clone(), update_id.clone());
                        }
                        cx.notify();
                        Some(update_id)
                    }
                    Err(err) => {
                        page.applying.remove(&id);
                        page.error = Some(format!("Couldn't update the engine: {err}").into());
                        cx.notify();
                        None
                    }
                }
            });
            let Ok(Some(update_id)) = asked else {
                return;
            };
            // A device that never comes back (or comes back on the old
            // version) mustn't spin forever.
            cx.background_executor().timer(UPDATE_PATIENCE).await;
            this.update(cx, |page, cx| {
                if page.applying.get(&id) == Some(&update_id) {
                    page.applying.remove(&id);
                    page.error =
                        Some("The update didn't finish in time. Check the device and try again.".into());
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Update every other device that has an update it can take from here.
    fn update_all(&mut self, ids: Vec<String>, cx: &mut Context<Self>) {
        for id in ids {
            self.apply_remote_update(id, cx);
        }
    }

    /// Reads this device's background settings, or saves `save` (shown at
    /// once, put back if the save fails). An engine that doesn't answer
    /// offers no switches.
    fn background_settings(&mut self, save: Option<serde_json::Value>, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        let previous = self.background.clone();
        let saving = save.is_some();
        let (method, params) = match save {
            Some(next) => {
                self.background = Some(next.clone());
                (methods::SET_BACKGROUND_SETTINGS, next)
            }
            None => (methods::GET_BACKGROUND_SETTINGS, serde_json::json!({})),
        };
        self.background_task = Some(cx.spawn(async move |this, cx| {
            let result = engine.client().call(method, params).await;
            this.update(cx, |page, cx| {
                match result {
                    Ok(settings) => page.background = Some(settings),
                    Err(error) if saving => {
                        page.background = previous;
                        page.error = Some(format!("Couldn't save: {error}").into());
                    }
                    Err(_) => {}
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// One read per visit. Engines that don't answer it (older, headless)
    /// offer no reload.
    fn check_engine(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        self.reload_task = Some(cx.spawn(async move |this, cx| {
            let Ok(reply) = engine
                .client()
                .call(methods::ENGINE_RESTART_CHECK, serde_json::json!({}))
                .await
            else {
                return;
            };
            let stale = reply["stale"].as_bool() == Some(true);
            let working = reply["working"].as_u64().unwrap_or(0) as usize;
            this.update(cx, |page, cx| {
                page.engine_reload = stale.then_some(working);
                cx.notify();
            })
            .ok();
        }));
    }

    /// Stop the engine: the app reconnects and starts the installed one (see
    /// `AppState::engine_connection_lost`); chats it stops pick up again there.
    fn reload_engine(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        self.engine_reload = None;
        self.reload_task = Some(cx.spawn(async move |this, cx| {
            if let Err(err) = engine
                .client()
                .call(methods::STOP_ENGINE, serde_json::json!({}))
                .await
            {
                this.update(cx, |page, cx| {
                    page.error = Some(format!("Couldn't reload the engine: {err}").into());
                    cx.notify();
                })
                .ok();
            }
        }));
        cx.notify();
    }

    pub(crate) fn open_rename(
        &mut self,
        device_id: String,
        current: String,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| ComposerInput::new("Device name", cx));
        input.update(cx, |input, cx| input.set_text(current, cx));
        let events = cx.subscribe(&input, |this: &mut Self, _, event, cx| {
            if matches!(event, ComposerInputEvent::Submitted) {
                this.submit_rename(cx);
            }
        });
        self.rename = Some(RenameDialog {
            device_id,
            input,
            _events: events,
        });
        cx.notify();
    }

    /// Escape that reached Settings unclaimed closes the rename and pair
    /// dialogs first, so it never closes Settings under one. Returns whether
    /// it did.
    pub(crate) fn dismiss_on_escape(&mut self, cx: &mut Context<Self>) -> bool {
        if self.rename.is_none() && self.pair.is_none() {
            return false;
        }
        self.rename = None;
        self.pair = None;
        cx.notify();
        true
    }

    fn submit_rename(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.rename.take() else {
            return;
        };
        let name = dialog.input.read(cx).text().trim().to_string();
        if name.is_empty() {
            cx.notify();
            return;
        }
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        let params = serde_json::json!({
            "op": "renameDevice",
            "deviceId": dialog.device_id,
            "name": name,
        });
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = engine.client().call(methods::MUTATE, params).await;
            this.update(cx, |page, cx| {
                if let Err(err) = result {
                    page.error = Some(format!("Rename failed: {err}").into());
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn copy_id(&mut self, device_id: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(device_id.clone()));
        self.copied = Some(device_id);
        self.copy_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1500))
                .await;
            this.update(cx, |page, cx| {
                page.copied = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Mint a pair code for another machine (MintPairCode): the dialog shows
    /// it as a one-line install. Replacing a code that's still good mints a
    /// fresh one; only the newest is shown.
    fn add_server(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        self.pair_task = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(methods::MINT_PAIR_CODE, serde_json::json!({}))
                .await;
            this.update(cx, |page, cx| {
                page.pair_task = None;
                match result {
                    Ok(reply) => {
                        if let (Some(code), Some(server), expires_in) = (
                            reply["code"].as_str(),
                            reply["server"].as_str(),
                            reply["expiresIn"].as_u64().unwrap_or(600),
                        ) {
                            let first = page.pair.is_none();
                            page.pair = Some(PairDialog {
                                server: server.to_owned(),
                                code: code.to_owned(),
                                expires_in,
                                minted: Instant::now(),
                            });
                            if first {
                                page.keep_pair_clock(cx);
                            }
                        }
                    }
                    Err(err) => {
                        page.error = Some(format!("Couldn't mint a pair code: {err}").into());
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Repaint the countdown while the dialog is open; stops itself once the
    /// dialog closes (the next tick after, or when the page goes away).
    fn keep_pair_clock(&mut self, cx: &mut Context<Self>) {
        self.pair_clock = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(5))
                    .await;
                let alive = this
                    .update(cx, |page, cx| {
                        if page.pair.is_none() {
                            false
                        } else {
                            cx.notify();
                            true
                        }
                    })
                    .unwrap_or(false);
                if !alive {
                    break;
                }
            }
            // Free the handle so a later dialog can start the clock again.
            let _ = this.update(cx, |page, _| page.pair_clock = None);
        }));
    }

    /// Copy the install one-liner; its button reads "Copied" for a moment.
    fn copy_pair_command(&mut self, command: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(command));
        self.copied = Some("add-server-command".into());
        self.copy_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1500))
                .await;
            this.update(cx, |page, cx| {
                page.copied = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn render_rename_dialog(
        &mut self,
        viewport: gpui::Size<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = Theme::of(cx).for_popup();
        let dialog = self.rename.as_ref()?;
        let input = dialog.input.clone();
        let card = popover::dialog_card(&theme)
            .id("rename-device-card")
            .role(gpui::Role::Dialog)
            .aria_label("Rename device")
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.rename = None;
                    cx.notify();
                    cx.stop_propagation();
                }
            }))
            .child(popover::dialog_title(&theme, "Rename device"))
            .child(
                div()
                    .mt(px(12.0))
                    .child(popover::dialog_field(input.into_any_element())),
            )
            .child(
                div()
                    .mt(px(16.0))
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap(px(8.0))
                    .child(
                        widgets::text_action(&theme, widgets::ActionTone::Quiet, "Cancel")
                            .id("rename-cancel")
                            .tab_index(0)
                            .role(gpui::Role::Button)
                            .focus_visible(|s| s.border_2().border_color(theme.accent).opacity(1.0))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.rename = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        widgets::text_action(&theme, widgets::ActionTone::Solid, "Rename")
                            .id("rename-save")
                            .tab_index(0)
                            .role(gpui::Role::Button)
                            .focus_visible(|s| s.border_2().border_color(theme.accent).opacity(1.0))
                            .on_click(cx.listener(|this, _, _, cx| this.submit_rename(cx))),
                    ),
            )
            .into_any_element();
        Some(popover::modal("rename-device-dialog", viewport, card))
    }

    /// Add a server: the minted pair code as a one-line install, with a
    /// countdown and Copy. `None` with no code minted.
    fn render_pair_dialog(
        &mut self,
        viewport: gpui::Size<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = Theme::of(cx).for_popup();
        let pair = self.pair.as_ref()?;
        let command = pair.command();
        let countdown = pair_countdown(pair.expires_in, pair.minted, Instant::now());
        let expired = countdown == "expired";
        let copied = self.copied.as_deref() == Some("add-server-command");
        let copy_command = command.clone();
        let card = popover::dialog_card(&theme)
            .id("add-server-card")
            .role(gpui::Role::Dialog)
            .aria_label("Add a server")
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.pair = None;
                    cx.notify();
                    cx.stop_propagation();
                }
            }))
            .child(popover::dialog_title(&theme, "Add a server"))
            .child(
                div()
                    .mt(px(8.0))
                    .child(popover::dialog_body(
                        &theme,
                        "Run this on the machine to add — a Linux server or a build box. \
                         It installs the engine and signs it in with a one-time code; \
                         the machine then appears under Other devices.",
                    )),
            )
            // The one-liner, in the shared field frame so it reads as one
            // thing to run.
            .child(
                div().mt(px(12.0)).child(popover::dialog_field(
                    div()
                        .font_family(theme.font_mono.clone())
                        .text_size(crate::typography::ui_rems(12.0))
                        .line_height(px(17.0))
                        .text_color(theme.text)
                        .child(SharedString::from(command))
                        .into_any_element(),
                )),
            )
            .child(
                div()
                    .mt(px(8.0))
                    .text_size(crate::typography::ui_rems(12.0))
                    .text_color(if expired {
                        theme.warning_muted
                    } else {
                        theme.text_muted
                    })
                    .child(SharedString::from(if expired {
                        "The code has expired.".to_string()
                    } else {
                        format!("The code is good for {countdown} more.")
                    })),
            )
            .child(
                div()
                    .mt(px(16.0))
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap(px(8.0))
                    .child(
                        widgets::text_action(&theme, widgets::ActionTone::Quiet, "New code")
                            .id("add-server-new")
                            .tab_index(0)
                            .role(gpui::Role::Button)
                            .focus_visible(|s| {
                                s.border_2().border_color(theme.accent).opacity(1.0)
                            })
                            .on_click(cx.listener(|this, _, _, cx| this.add_server(cx))),
                    )
                    .when(!expired, |el| {
                        el.child(
                            widgets::text_action(
                                &theme,
                                widgets::ActionTone::Quiet,
                                if copied { "Copied" } else { "Copy command" },
                            )
                            .id("add-server-copy")
                            .tab_index(0)
                            .role(gpui::Role::Button)
                            .aria_label("Copy the install command")
                            .focus_visible(|s| s.border_2().border_color(theme.accent))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.copy_pair_command(copy_command.clone(), cx);
                            })),
                        )
                    })
                    .child(
                        widgets::text_action(&theme, widgets::ActionTone::Solid, "Done")
                            .id("add-server-done")
                            .tab_index(0)
                            .role(gpui::Role::Button)
                            .focus_visible(|s| s.border_2().border_color(theme.accent).opacity(1.0))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.pair = None;
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element();
        Some(popover::modal("add-server-dialog", viewport, card))
    }

    fn on_scroll_hovered(&mut self, hovered: &bool, _: &mut Window, cx: &mut Context<Self>) {
        if self.scroll.set_list_hovered(*hovered) {
            cx.notify();
        }
    }
}

impl popover::ScrollRailHost for DevicesPage {
    fn rail_bar(&mut self) -> &mut popover::MenuScrollbarState {
        self.scroll.rail_bar()
    }

    fn rail_scroll(&self) -> Option<gpui::ScrollHandle> {
        self.scroll.rail_scroll()
    }
}

/// A quiet square icon button with its name as a tooltip (a row's Copy ID,
/// Rename): one prominent action per row, the rest out of the way.
fn icon_button(
    theme: &Theme,
    id: impl Into<gpui::ElementId>,
    path: &'static str,
    label: &'static str,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex_none()
        .size(px(30.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.0))
        .cursor_pointer()
        .tab_index(0)
        .role(gpui::Role::Button)
        .aria_label(label)
        .tooltip(widgets::text_tooltip(label))
        .focus_visible(|s| s.border_2().border_color(theme.accent))
        .hover(|s| s.bg(theme.glass_hover()))
        .child(
            crate::icons::icon(path)
                .size(px(15.0))
                .text_color(theme.text_muted),
        )
}

/// Human platform label (commutator settings.devices.tsx `platformLabel`).
pub fn platform_label(platform: &str) -> &str {
    match platform {
        "macos" | "darwin" => "macOS",
        "linux" => "Linux",
        "windows" => "Windows",
        "web" => "Web",
        "ios" => "iOS",
        "android" => "Android",
        other => other,
    }
}

/// Short device id for the click-to-copy chip (`abcd1234…wxyz`).
pub fn short_id(id: &str) -> String {
    if id.len() > 12 {
        format!("{}…{}", &id[..8], &id[id.len() - 4..])
    } else {
        id.to_string()
    }
}

impl Render for DevicesPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::toast::take_error(&mut self.error, cx);
        let theme = Theme::of(cx).for_settings_surface();
        let now = Utc::now();
        let (devices, local_id, workspace_scope, signed_in, engine_build) = {
            let state = self.state.read(cx);
            (
                state
                    .listed_devices()
                    .map(|d| (d.clone(), state.device_online(&d.id, now)))
                    .collect::<Vec<_>>(),
                state.local_device_id.clone(),
                state.workspace_scope,
                state.signed_in(),
                // The running engine's build (EngineInfo), not the doc's.
                state
                    .engine()
                    .and_then(|engine| engine.engine_info().build.clone()),
            )
        };
        let copied = self.copied.clone();
        let remote_updates = self.remote_updates.clone();
        let applying = self.applying.clone();
        // Other online devices with an update they can take from here.
        let updatable: Vec<String> = devices
            .iter()
            .filter(|(d, online)| *online && local_id.as_deref() != Some(d.id.as_str()))
            .filter(|(d, _)| !applying.contains_key(&d.id))
            .filter(|(d, _)| {
                remote_updates
                    .get(&d.id)
                    .is_some_and(|status| update_route(status, &d.platform).is_some())
            })
            .map(|(d, _)| d.id.clone())
            .collect();
        let dialog = self.render_rename_dialog(window.viewport_size(), cx);
        let pair_dialog = self.render_pair_dialog(window.viewport_size(), cx);
        // Split into this device and the rest; each renders as rows in one
        // block, like every other settings page.
        let (local, others): (Vec<_>, Vec<_>) = devices
            .into_iter()
            .enumerate()
            .partition(|(_, (device, _))| local_id.as_deref() == Some(device.id.as_str()));
        // No rows yet: the engine is (re)starting or hasn't listed them.
        // The registry always holds this device once it has.
        let loading = local.is_empty() && others.is_empty();
        let device_row = |ix: usize,
                          (device, online): (commutator_proto::Device, bool),
                          first: bool| {
            let is_local = local_id.as_deref() == Some(device.id.as_str());
            let id_copied = copied.as_deref() == Some(device.id.as_str());
            let copy_id = device.id.clone();
            let rename_id = device.id.clone();
            let rename_name = device.name.clone();
            let update_id = device.id.clone();
            // Another device's engine: an update to install, or one under way.
            let update = (!is_local && online)
                .then(|| remote_updates.get(&device.id))
                .flatten();
            let updating = applying.contains_key(&device.id)
                || update.and_then(|u| u.update.as_ref()).is_some_and(|r| {
                    r.state == UpdateState::InProgress
                });
            let can_update = !updating
                && update.is_some_and(|status| update_route(status, &device.platform).is_some());
            // The version, with the one on offer beside it.
            let latest = update
                .filter(|status| status.update_available && status.held.is_none())
                .and_then(|status| status.latest_version.clone());
            let mut meta: Vec<AnyElement> = vec![
                div()
                    .child(SharedString::from(platform_label(&device.platform).to_string()))
                    .into_any_element(),
            ];
            if let Some(version) = device.version.as_deref().filter(|v| !v.is_empty()) {
                meta.push(
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(4.0))
                        .child(SharedString::from(format!("v{version}")))
                        .when_some(latest.clone(), |el, latest| {
                            el.child(div().text_color(theme.text_muted.opacity(0.5)).child("→"))
                                .child(
                                    div()
                                        .text_color(theme.accent)
                                        .child(SharedString::from(format!("v{latest}"))),
                                )
                        })
                        .into_any_element(),
                );
            }
            if !is_local && !online {
                meta.push(
                    div()
                        .child(SharedString::from(format!(
                            "Last seen {}",
                            format_last_seen(device.last_seen_at, now)
                        )))
                        .into_any_element(),
                );
            }
            // A line of its own for what needs words: under way, failed, or
            // why it can't be updated from here.
            let status_line: Option<(String, gpui::Hsla)> = update.and_then(|status| {
                let failed = status.update.as_ref().filter(|r| {
                    matches!(r.state, UpdateState::Failed | UpdateState::RolledBack)
                        && status.latest_version.as_deref() == Some(r.target_version.as_str())
                });
                if updating {
                    Some((
                        match &status.latest_version {
                            Some(v) => format!("Updating to v{v}. The engine restarts on its own."),
                            None => "Updating. The engine restarts on its own.".to_string(),
                        },
                        theme.text_muted,
                    ))
                } else if let Some(report) = failed {
                    Some((
                        report.reason.clone().unwrap_or_else(|| {
                            format!("v{} didn't install.", report.target_version)
                        }),
                        theme.danger_muted,
                    ))
                } else if latest.is_some() && !can_update {
                    status
                        .cannot_apply_reason
                        .clone()
                        .map(|reason| (reason, theme.text_muted))
                } else {
                    None
                }
            });
            let icon = match device.platform.as_str() {
                "macos" | "darwin" => crate::icons::LAPTOP,
                "linux" => crate::icons::REMOTE_SERVER,
                "ios" | "android" => crate::icons::SMARTPHONE,
                _ => crate::icons::MONITOR,
            };
            widgets::card_row(&theme, first)
                .flex_nowrap()
                .gap(px(12.0))
                .child(
                    div()
                        .relative()
                        .flex_none()
                        .child(widgets::row_tile(&theme, icon))
                        // Presence, for other devices: green when it's there.
                        .when(!is_local, |el| {
                            el.child(
                                div()
                                    .absolute()
                                    .right(px(1.0))
                                    .bottom(px(7.0))
                                    .size(px(7.0))
                                    .rounded_full()
                                    .bg(if online {
                                        theme.success
                                    } else {
                                        theme.text_muted.opacity(0.35)
                                    }),
                            )
                        }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(widgets::row_title(&theme, device.name.clone()))
                        .child(widgets::meta_line(&theme, meta))
                        .when_some(status_line, |el, (line, color)| {
                            el.child(widgets::meta_line(
                                &theme,
                                vec![
                                    div()
                                        .text_color(color)
                                        .child(SharedString::from(line))
                                        .into_any_element(),
                                ],
                            ))
                        }),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(2.0))
                        .when(updating, |el| {
                            el.child(
                                div().px(px(8.0)).child(crate::loaders::ring_spinner(
                                    SharedString::from(format!("device-updating-{ix}")),
                                    16.0,
                                    theme.text_muted,
                                )),
                            )
                        })
                        .when(can_update, |el| {
                            el.child(
                                widgets::text_action(&theme, widgets::ActionTone::Filled, "Update")
                                    .id(("device-update", ix))
                                    .mr(px(4.0))
                                    .tab_index(0)
                                    .role(gpui::Role::Button)
                                    .aria_label(format!("Update the engine on {}", device.name))
                                    .focus_visible(|s| s.border_2().border_color(theme.accent))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.apply_remote_update(update_id.clone(), cx);
                                    })),
                            )
                        })
                        .child(
                            icon_button(
                                &theme,
                                ("device-id", ix),
                                if id_copied { crate::icons::CHECK } else { crate::icons::COPY },
                                if id_copied { "Copied" } else { "Copy device ID" },
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.copy_id(copy_id.clone(), cx);
                            })),
                        )
                        .child(
                            icon_button(&theme, ("device-rename", ix), crate::icons::PEN, "Rename")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_rename(rename_id.clone(), rename_name.clone(), cx);
                                })),
                        ),
                )
                .into_any_element()
        };
        // The engine's version, from the local device's doc row (the version
        // it booted with), for the Engine row below.
        let local_version = local
            .first()
            .and_then(|(_, (device, _))| device.version.clone())
            .filter(|v| !v.is_empty());
        // This device's engine: which build runs, whether a newer one is
        // installed, and a reload that stops it (the app reconnects and
        // starts the installed one). Always available — the stale check only
        // decides whether it's flagged.
        let engine_stale = self.engine_reload;
        let mut engine_meta: Vec<AnyElement> = Vec::new();
        if let Some(version) = local_version.as_deref() {
            engine_meta.push(
                div()
                    .child(SharedString::from(format!("v{version}")))
                    .into_any_element(),
            );
        }
        if let Some(build) = engine_build.as_deref() {
            engine_meta.push(
                div()
                    .child(SharedString::from(format!(
                        "build {}",
                        build_commit(build)
                    )))
                    .into_any_element(),
            );
        }
        engine_meta.push(
            if engine_stale.is_some() {
                div()
                    .text_color(theme.accent)
                    .child(SharedString::from("a newer engine is installed"))
                    .into_any_element()
            } else {
                div()
                    .text_color(theme.success_muted)
                    .child(SharedString::from("up to date"))
                    .into_any_element()
            },
        );
        let engine_row = widgets::card_row(&theme, local.is_empty())
            .flex_nowrap()
            .gap(px(12.0))
            .child(widgets::row_tile(&theme, crate::icons::COMMUTATOR_LOGO))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(widgets::row_title(&theme, "Engine"))
                    .child(widgets::meta_line(&theme, engine_meta))
                    .when_some(engine_stale, |el, working| {
                        el.child(widgets::meta_line(
                            &theme,
                            vec![
                                div()
                                    .child(SharedString::from(reload_note(working)))
                                    .into_any_element(),
                            ],
                        ))
                    }),
            )
            .child(
                widgets::text_action(
                    &theme,
                    if engine_stale.is_some() {
                        widgets::ActionTone::Filled
                    } else {
                        widgets::ActionTone::Quiet
                    },
                    "Reload",
                )
                .id("engine-reload")
                .flex_none()
                .tab_index(0)
                .role(gpui::Role::Button)
                .aria_label("Reload engine")
                .tooltip(widgets::text_tooltip("Restart this device's engine"))
                .focus_visible(|s| s.border_2().border_color(theme.accent))
                .on_click(cx.listener(|this, _, _, cx| this.reload_engine(cx))),
            )
            .into_any_element();
        // Keep awake while agents work ([`commutator_engine::keep_awake`]).
        let keep_awake = self.background.clone().map(|settings| {
            let on = settings["keepAwakeWhileWorking"].as_bool().unwrap_or(true);
            let title = "Keep awake while agents work";
            widgets::card_row(&theme, false)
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
                                .text_size(crate::typography::ui_rems(widgets::ROW_DESCRIPTION_SIZE))
                                .line_height(crate::typography::ui_rems(16.0))
                                .text_color(theme.text_muted)
                                .child("This device doesn't go to sleep on its own while an agent's turn or its background work runs here. The display still sleeps."),
                        ),
                )
                .child(
                    widgets::toggle_switch(&theme, on, "devices-keep-awake")
                        .id("devices-keep-awake-toggle")
                        .tab_index(0)
                        .role(gpui::Role::Switch)
                        .aria_label(title)
                        .aria_toggled(if on { gpui::Toggled::True } else { gpui::Toggled::False })
                        .focus_visible(|s| s.border_2().border_color(theme.accent).opacity(1.0))
                        .cursor_pointer()
                        .on_click(cx.listener(move |page, _, _, cx| {
                            let mut next = settings.clone();
                            next["keepAwakeWhileWorking"] = serde_json::json!(!on);
                            page.background_settings(Some(next), cx);
                        })),
                )
        });
        let local_block = {
            let mut block = widgets::section_card(&theme).mt(px(8.0));
            for (n, (ix, device)) in local.into_iter().enumerate() {
                block = block.child(device_row(ix, device, n == 0));
            }
            block.child(engine_row).children(keep_awake)
        };
        // Add a server: pairs another machine with a one-time code — only
        // with an account to pair it into. A local workspace offers it too:
        // the server joins the account's workspace, not this one.
        let local_scope = workspace_scope == Some(WorkspaceScope::Local);
        let show_others = !local_scope || signed_in;
        let minting = self.pair_task.is_some();
        // The section's own actions sit beside its label: Update all (with
        // two or more to update) and Add a server.
        let others_header = div()
            .mt(px(28.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .child(div().flex_1().child(widgets::section_label(&theme, "Other devices")))
            .when(updatable.len() > 1, |el| {
                let count = updatable.len();
                el.child(
                    widgets::text_action(&theme, widgets::ActionTone::Filled, format!("Update all ({count})"))
                        .id("devices-update-all")
                        .tab_index(0)
                        .role(gpui::Role::Button)
                        .aria_label("Update the engine on all devices")
                        .focus_visible(|s| s.border_2().border_color(theme.accent))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.update_all(updatable.clone(), cx);
                        })),
                )
            })
            .when(signed_in, |el| {
                el.child(
                    widgets::ghost_action(&theme)
                        .id("add-server")
                        .tab_index(0)
                        .role(gpui::Role::Button)
                        .aria_label("Add a server")
                        .tooltip(widgets::text_tooltip(
                            "Install the engine on another machine with a one-time code",
                        ))
                        .focus_visible(|s| s.border_2().border_color(theme.accent))
                        .child(if minting {
                            crate::loaders::ring_spinner("pair-minting", 14.0, theme.text_muted)
                                .into_any_element()
                        } else {
                            crate::icons::icon(crate::icons::PLUS)
                                .size(px(14.0))
                                .into_any_element()
                        })
                        .child("Add a server")
                        .on_click(cx.listener(|this, _, _, cx| this.add_server(cx))),
                )
            });
        let others_block = {
            let mut block = widgets::section_card(&theme).mt(px(8.0));
            if others.is_empty() {
                block.child(
                    widgets::card_row(&theme, true).child(
                        div()
                            .text_size(crate::typography::ui_rems(13.0))
                            .text_color(theme.text_muted)
                            .child(SharedString::from(if signed_in {
                                "No other devices yet. Add a server, or sign in on another device."
                            } else {
                                "Sign in on another device to see it here."
                            })),
                    ),
                )
            } else {
                for (n, (ix, device)) in others.into_iter().enumerate() {
                    block = block.child(device_row(ix, device, n == 0));
                }
                block
            }
        };
        let card = div()
            .flex()
            .flex_col()
            .when(loading, |el| {
                el.child(
                    div()
                        .mt(px(48.0))
                        .flex()
                        .justify_center()
                        .child(crate::loaders::ring_spinner(
                            "devices-loading",
                            20.0,
                            theme.text_muted,
                        )),
                )
            })
            .when(!loading, |el| {
                el.child(widgets::section_label(&theme, "This device").mt(px(28.0)))
                    .child(local_block)
            })
            // A local-only workspace lists no other devices, only Add a server.
            .when(show_others && !loading, |el| el.child(others_header).child(others_block));

        let scrollbar = popover::rail(self, "devices-page-scrollbar", &theme, cx);
        div()
            .id("devices-page-host")
            .relative()
            .size_full()
            .on_hover(cx.listener(Self::on_scroll_hovered))
            .child(
                crate::edge_fade::edge_faded(
                    16.0,
                    true,
                    true,
                    div()
                        .id("devices-page")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll.scroll)
                        .child(
                            widgets::page_column()
                                .child(widgets::page_header(&theme, "Devices", None))
                                .child(widgets::page_subtitle(
                                    &theme,
                                    devices_subtitle(workspace_scope),
                                ))
                                .child(card),
                        ),
                )
                .fade_overflow_y(&self.scroll.scroll),
            )
            .children(scrollbar)
            .when_some(dialog, |el, dialog| el.child(dialog))
            .when_some(pair_dialog, |el, dialog| el.child(dialog))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeDelta;

    #[test]
    fn presence_window() {
        let now = Utc::now();
        assert!(device_online(Some(now - TimeDelta::seconds(10)), now));
        assert!(device_online(Some(now - TimeDelta::seconds(70)), now));
        assert!(!device_online(Some(now - TimeDelta::seconds(71)), now));
        assert!(!device_online(None, now));
        // Clock skew (future) counts as online.
        assert!(device_online(Some(now + TimeDelta::seconds(30)), now));
    }

    #[test]
    fn last_seen_formatting() {
        let now = Utc::now();
        assert_eq!(format_last_seen(None, now), "never seen");
        assert_eq!(
            format_last_seen(Some(now - TimeDelta::seconds(30)), now),
            "just now"
        );
        assert_eq!(
            format_last_seen(Some(now - TimeDelta::minutes(5)), now),
            "5m ago"
        );
        assert_eq!(
            format_last_seen(Some(now - TimeDelta::hours(3)), now),
            "3h ago"
        );
        assert_eq!(
            format_last_seen(Some(now - TimeDelta::days(2)), now),
            "2d ago"
        );
    }

    #[test]
    fn reload_note_says_what_stops() {
        assert!(!reload_note(0).contains("stops"));
        assert!(reload_note(1).starts_with("1 chat is working"));
        assert!(reload_note(3).starts_with("3 chats are working"));
    }

    #[test]
    fn local_subtitle_does_not_claim_synced_metadata() {
        let copy = devices_subtitle(Some(WorkspaceScope::Local));
        assert!(copy.contains("local workspace"));
        assert!(!copy.contains("synced"));
    }

    #[test]
    fn install_command_carries_the_pair_code() {
        assert_eq!(
            install_command("https://commutator.example/", "AB12-CD34"),
            "curl -fsSL https://commutator.example/install.sh | sh -s -- --code AB12-CD34",
        );
    }

    #[test]
    fn countdown_counts_down_to_expired() {
        let minted = Instant::now();
        assert_eq!(pair_countdown(600, minted, minted), "10:00");
        assert_eq!(
            pair_countdown(600, minted, minted + Duration::from_secs(27)),
            "9:33"
        );
        assert_eq!(
            pair_countdown(90, minted, minted + Duration::from_secs(90)),
            "expired"
        );
        // Past its window stays expired, never negative.
        assert_eq!(
            pair_countdown(90, minted, minted + Duration::from_secs(600)),
            "expired"
        );
    }

    #[test]
    fn remote_update_ends_by_its_report_or_by_nothing_left() {
        let mut status: UpdateStatus = serde_json::from_value(serde_json::json!({
            "currentVersion": "0.4.1",
            "latestVersion": "0.5.4",
            "updateAvailable": true,
            "update": {"id": "u1", "fromVersion": "0.4.1", "targetVersion": "0.5.4", "state": "inProgress"},
        }))
        .unwrap();
        assert!(!update_ended(&status, "u1"));
        // Not answered yet: still under way while an update is on offer.
        assert!(!update_ended(&status, ""));
        status.update.as_mut().unwrap().state = UpdateState::RolledBack;
        assert!(update_ended(&status, "u1"));
        // An older engine's (no id) ends once nothing newer is left.
        status.update = None;
        assert!(!update_ended(&status, ""));
        status.update_available = false;
        assert!(update_ended(&status, ""));
    }

    #[test]
    fn update_route_reinstalls_only_plain_linux_binaries() {
        let status = |json: serde_json::Value| -> UpdateStatus {
            let mut base = serde_json::json!({"currentVersion": "0.4.1", "updateAvailable": true});
            base.as_object_mut().unwrap().extend(json.as_object().unwrap().clone());
            serde_json::from_value(base).unwrap()
        };
        let unmanaged = status(serde_json::json!({"install": "unmanaged", "canApplyRemotely": false}));
        assert_eq!(update_route(&unmanaged, "linux"), Some(UpdateRoute::Reinstall));
        assert_eq!(update_route(&unmanaged, "macos"), None);
        let service = status(serde_json::json!({"install": "linuxService", "canApplyRemotely": true}));
        assert_eq!(update_route(&service, "linux"), Some(UpdateRoute::Apply));
        let by_hand = status(serde_json::json!({"install": "startedByHand", "canApplyRemotely": false}));
        assert_eq!(update_route(&by_hand, "linux"), None);
        assert_eq!(update_route(&status(serde_json::json!({})), "linux"), Some(UpdateRoute::Apply));
        let current = status(serde_json::json!({"updateAvailable": false}));
        assert_eq!(update_route(&current, "linux"), None);
    }

    #[test]
    fn reinstall_command_carries_the_installer() {
        use base64::Engine as _;
        let command = reinstall_command();
        let encoded = command.split('\'').nth(1).unwrap();
        let script = base64::engine::general_purpose::STANDARD.decode(encoded).unwrap();
        assert_eq!(script, include_bytes!("../../../../scripts/install.sh"));
        assert!(command.contains("systemd-run --user"));
    }

    #[test]
    fn build_commit_is_the_part_before_the_seconds() {
        assert_eq!(build_commit("abc123def456.1766998400"), "abc123def456");
        assert_eq!(build_commit("unknown"), "unknown");
        assert_eq!(build_commit(""), "");
    }
}
