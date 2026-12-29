//! Desktop banners, posted by the engine so they keep coming with the app's
//! window closed: a run finished, an agent is waiting on you, a run failed,
//! the connection went away, agent updates are ready.
//!
//! Only desktop engines post (the app's background engine and its
//! in-process fallback call [`enable`]); a server or Cloud machine never
//! does. The decision is the one the app used to make itself:
//!
//! - one baseline per session; a row's first appearance seeds it silently,
//!   so a boot or replay never rings;
//! - side chats keep their baselines current but never ring;
//! - preferences come from the app's `ui-settings.json` (read when a banner
//!   is due, so changes apply at once): `notificationsEnabled`, one per kind
//!   (`notificationsCompletionEnabled`, `…Input…`, `…Failure…`,
//!   `…Connection…`), `notificationsBackgroundOnly`,
//!   `agentUpdateNotifications`;
//! - "background only" holds banners while any app window is focused, as
//!   viewports report through `SetViewportFocus` (the app's chime covers
//!   the foreground case).
//!
//! The app keeps the chimes; it uses [`SessionNotificationState`] and
//! [`ConnectivityNotificationState`] for them, so sound and banner always
//! agree on what happened.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use commutator_proto::view::{Indicator, effective_indicator};
use commutator_proto::{Chat, ConnectivityState, HarnessUpdatePhase, HarnessUpdateStatus, Session};

static ENABLED: AtomicBool = AtomicBool::new(false);

/// How long a finish waits to stand before it rings. The person's own
/// message often comes with one: a steer or a queued row taken as a turn
/// ends publishes that end with Working (their message carries the turn on),
/// and a send that replaces the runtime marks the old turn's end a moment
/// before the new one starts. Neither is "finished"; a turn that follows
/// within this window takes the finish with it.
const DONE_SETTLE: chrono::Duration = chrono::Duration::seconds(2);

/// This process shows desktop banners: engines assembled from now on post
/// them (and advertise [`commutator_proto::capabilities::DESKTOP_NOTIFICATIONS_V1`]).
pub fn enable() {
    ENABLED.store(true, Ordering::SeqCst);
}

pub fn enabled() -> bool {
    ENABLED.load(Ordering::SeqCst)
}

/// What a transition calls for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ping {
    /// A run finished.
    Done,
    /// An agent is waiting on an answer.
    Request,
    /// A run failed, or the connection went away.
    Attention,
}

/// Notification baseline is separate from the visual activity indicator:
/// going idle can mean cancellation, expiry, or an internal handoff.
#[derive(Debug, Clone)]
pub struct SessionNotificationState {
    indicator: Indicator,
    last_completed_turn: Option<String>,
    fresh: bool,
}

impl SessionNotificationState {
    pub fn new(session: &Session, now: chrono::DateTime<chrono::Utc>) -> Self {
        Self {
            indicator: effective_indicator(Some(session), now),
            last_completed_turn: session.last_completed_turn.clone(),
            fresh: now
                .signed_duration_since(session.updated_at)
                .num_milliseconds()
                <= commutator_proto::view::SESSION_STALE_MS,
        }
    }

    /// Call after saving the new baseline, including when delivery is pending
    /// or outputs are disabled. Suppressed pings must never be replayed later.
    pub fn ping_since(&self, prev: &Self, send_pending: bool) -> Option<Ping> {
        if self.indicator == Indicator::Errored && prev.indicator != Indicator::Errored {
            return Some(Ping::Attention);
        }
        if self.indicator == Indicator::AwaitingInput && prev.indicator != Indicator::AwaitingInput
        {
            return Some(Ping::Request);
        }
        if !send_pending
            && self.fresh
            && self.last_completed_turn.is_some()
            && self.last_completed_turn != prev.last_completed_turn
        {
            return Some(Ping::Done);
        }
        None
    }
}

/// The engine already holds raw transport degradation for four seconds before
/// exposing `Offline` or `Reconnecting`. Notify once when that durable state is
/// first crossed; booting into an outage is seeded silently.
pub fn connectivity_ping_since(
    current: ConnectivityState,
    previous: ConnectivityState,
) -> Option<Ping> {
    let degraded = matches!(
        current,
        ConnectivityState::Offline | ConnectivityState::Reconnecting
    );
    let was_degraded = matches!(
        previous,
        ConnectivityState::Offline | ConnectivityState::Reconnecting
    );
    (degraded && !was_degraded).then_some(Ping::Attention)
}

/// A fresh observer can see `Connected` while the four-second degradation
/// grace is still measuring an outage that predates it. Arm alerts only
/// after a longer healthy observation, or after recovery from a boot-time
/// outage. Runtime replacement resets the observation flag.
#[derive(Debug, Default)]
pub struct ConnectivityNotificationState {
    previous: Option<ConnectivityState>,
    first_observed_at: Option<Instant>,
    armed: bool,
}

impl ConnectivityNotificationState {
    const STARTUP_QUIET: Duration = Duration::from_secs(5);

    pub fn update(
        &mut self,
        current: ConnectivityState,
        observed: bool,
        now: Instant,
    ) -> Option<Ping> {
        if !observed {
            *self = Self::default();
            return None;
        }
        let first = *self.first_observed_at.get_or_insert(now);
        let previous = self.previous.replace(current);
        if !self.armed {
            if now.duration_since(first) >= Self::STARTUP_QUIET {
                self.armed = true;
                return previous.and_then(|previous| connectivity_ping_since(current, previous));
            }
            return None;
        }
        previous.and_then(|previous| connectivity_ping_since(current, previous))
    }
}

/// Which app windows are focused, as their viewports report. A report goes
/// stale after [`Self::TTL`] — focused viewports repeat it — so a viewport
/// that died focused never holds banners back for good.
#[derive(Clone, Default)]
pub struct ViewportFocus(Arc<Mutex<HashMap<String, Instant>>>);

impl ViewportFocus {
    pub const TTL: Duration = Duration::from_secs(45);

    pub fn set(&self, viewport: &str, focused: bool) {
        self.set_at(viewport, focused, Instant::now());
    }

    fn set_at(&self, viewport: &str, focused: bool, now: Instant) {
        let mut map = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if focused {
            map.insert(viewport.to_owned(), now);
        } else {
            map.remove(viewport);
        }
    }

    /// Some app window is focused.
    pub fn any(&self) -> bool {
        self.any_at(Instant::now())
    }

    fn any_at(&self, now: Instant) -> bool {
        let mut map = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        map.retain(|_, at| now.saturating_duration_since(*at) < Self::TTL);
        !map.is_empty()
    }
}

/// The app's banner preferences, from `{data_dir}/ui-settings.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Prefs {
    enabled: bool,
    completion: bool,
    input: bool,
    failure: bool,
    connection: bool,
    background_only: bool,
    agent_updates: bool,
}

impl Prefs {
    /// Whether a session's `ping` may show, by its kind.
    fn wants(&self, ping: Ping) -> bool {
        match ping {
            Ping::Done => self.completion,
            Ping::Request => self.input,
            Ping::Attention => self.failure,
        }
    }

    fn read(data_dir: &Path) -> Self {
        let value = std::fs::read(data_dir.join("ui-settings.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok());
        Self::from_value(value.as_ref())
    }

    fn from_value(value: Option<&serde_json::Value>) -> Self {
        let flag = |key: &str| {
            value
                .and_then(|v| v.get(key))
                .and_then(|v| v.as_bool())
                .unwrap_or(true)
        };
        Self {
            enabled: flag("notificationsEnabled"),
            completion: flag("notificationsCompletionEnabled"),
            input: flag("notificationsInputEnabled"),
            failure: flag("notificationsFailureEnabled"),
            connection: flag("notificationsConnectionEnabled"),
            background_only: flag("notificationsBackgroundOnly"),
            agent_updates: flag("agentUpdateNotifications"),
        }
    }
}

/// What a banner asked for by something other than a session (a plugin's,
/// through `PostNotification`) came to: shown, or why not.
pub(crate) fn asked_outcome(
    prefs_enabled: bool,
    background_only: bool,
    focused: bool,
    desktop: bool,
) -> &'static str {
    if !desktop {
        "unavailable"
    } else if !prefs_enabled {
        "off"
    } else if background_only && focused {
        "held"
    } else {
        "posted"
    }
}

/// A banner asked for (a plugin's): shown as the engine's own are, under
/// the same Settings (`notificationsEnabled`, "only when in the
/// background"), clicking it opening `target` (a session). What it came to.
pub(crate) fn post_asked(
    data_dir: &Path,
    focus: &ViewportFocus,
    title: &str,
    body: &str,
    target: Option<&str>,
) -> &'static str {
    let prefs = Prefs::read(data_dir);
    let outcome = asked_outcome(prefs.enabled, prefs.background_only, focus.any(), enabled());
    if outcome == "posted" {
        commutator_notify::post(title, body, target);
    }
    outcome
}

/// A banner a plugin asked for (`PostNotification`, a service's
/// `commutator.notify`): its body cut to 500 characters, paced per `source` (a
/// few a minute), then as [`post_asked`]. The outcome word.
pub(crate) fn post_for(
    data_dir: &Path,
    focus: &ViewportFocus,
    source: &str,
    title: &str,
    body: &str,
    session: Option<&str>,
) -> &'static str {
    static PACE: std::sync::LazyLock<Mutex<HashMap<String, std::collections::VecDeque<Instant>>>> =
        std::sync::LazyLock::new(Default::default);
    let body: String = body.chars().take(500).collect();
    let paced = {
        let mut pace = PACE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        !asked_in_time(pace.entry(source.to_owned()).or_default(), Instant::now())
    };
    if paced {
        return "paced";
    }
    let target = session.filter(|s| !s.is_empty() && s.len() <= 200);
    post_asked(data_dir, focus, title, &body, target)
}

/// Whether one more banner from a source may show, given when its last
/// ones did: at most [`ASKED_PER_MINUTE`] a minute, [`ASKED_APART`] apart.
pub(crate) fn asked_in_time(
    history: &mut std::collections::VecDeque<Instant>,
    now: Instant,
) -> bool {
    while history
        .front()
        .is_some_and(|at| now.duration_since(*at) >= Duration::from_secs(60))
    {
        history.pop_front();
    }
    let apart = history
        .back()
        .is_none_or(|at| now.duration_since(*at) >= ASKED_APART);
    if apart && history.len() < ASKED_PER_MINUTE {
        history.push_back(now);
        return true;
    }
    false
}

/// Banners a source (a plugin) may show a minute, and how far apart.
pub(crate) const ASKED_PER_MINUTE: usize = 4;
pub(crate) const ASKED_APART: Duration = Duration::from_secs(5);

const VERSIONLESS: &str = "versionless";

fn versionless_key(device: &str, harness: commutator_proto::HarnessId) -> String {
    format!("{device}:{harness:?}:{VERSIONLESS}")
}

/// One banner per release: versioned releases deduplicate by version,
/// versionless availability until the agent reports current again.
fn update_key(device: &str, status: &HarnessUpdateStatus) -> Option<String> {
    if status.phase != HarnessUpdatePhase::Available {
        return None;
    }
    Some(match status.latest_version.as_deref() {
        Some(version) => format!("{device}:{:?}:{version}", status.harness),
        None => versionless_key(device, status.harness),
    })
}

type Post = Box<dyn Fn(&str, &str, Option<&str>) + Send>;
/// A session ping for the account's phones: (ping, title, body, chat).
type Phone = Box<dyn Fn(Ping, &str, &str, &str) + Send>;
/// A chat's new phase, for the phones' Live Activities.
type Activity = Box<dyn Fn(&ActivityRow) + Send>;

/// What a Live Activity shows of one chat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ActivityRow {
    pub chat_id: String,
    pub title: String,
    /// The folder the chat works in.
    pub project: Option<String>,
    /// `working`, `input`, `failed`, `done`, or `idle` (off the card).
    pub phase: &'static str,
    /// The harness's id (`claude-code`, `codex`…): the card's mark.
    pub harness: Option<&'static str>,
}

fn ping_body(ping: Ping) -> &'static str {
    match ping {
        Ping::Done => "Run finished",
        Ping::Request => "Waiting on your input",
        Ping::Attention => "Run failed",
    }
}

/// The decision state, separate from the watches so it can be driven by tests.
struct Notifier {
    data_dir: PathBuf,
    device: String,
    focus: ViewportFocus,
    post: Post,
    /// Signed in to a server: the same pings go to the account's phones,
    /// whatever the desktop's banner settings (the phone has its own).
    phone: Option<Phone>,
    /// Signed in: each top-level chat's phase changes go to the phones'
    /// Live Activities.
    activity: Option<Activity>,
    /// The phase last sent per chat, and the completed turn when it went
    /// to work (a different one when it stops means it finished).
    phases: HashMap<String, (&'static str, Option<String>)>,
    baselines: HashMap<String, SessionNotificationState>,
    /// Finishes waiting to stand ([`DONE_SETTLE`]): chat → its title and
    /// when it rings.
    settling: HashMap<String, (String, chrono::DateTime<chrono::Utc>)>,
    connectivity: ConnectivityNotificationState,
    updates_seen: HashSet<String>,
}

impl Notifier {
    fn new(data_dir: PathBuf, device: String, focus: ViewportFocus, post: Post) -> Self {
        Self {
            data_dir,
            device,
            focus,
            post,
            phone: None,
            activity: None,
            phases: HashMap::new(),
            baselines: HashMap::new(),
            settling: HashMap::new(),
            connectivity: ConnectivityNotificationState::default(),
            updates_seen: HashSet::new(),
        }
    }

    /// Whether a banner may show now (and its preferences, read fresh).
    fn allowed(&self) -> Option<Prefs> {
        let prefs = Prefs::read(&self.data_dir);
        (prefs.enabled && !(prefs.background_only && self.focus.any())).then_some(prefs)
    }

    fn sessions(
        &mut self,
        sessions: &[Session],
        chats: &[Chat],
        now: chrono::DateTime<chrono::Utc>,
    ) {
        let mut due = Vec::new();
        for session in sessions {
            let status = SessionNotificationState::new(session, now);
            let chat = chats.iter().find(|chat| chat.id == session.chat_id);
            let prev = self
                .baselines
                .insert(session.chat_id.clone(), status.clone());
            // Side chats keep their baselines current but never ring.
            if !chat.is_some_and(Chat::is_top_level) {
                continue;
            }
            if let Some(chat) = chat {
                self.track_activity(chat, &status);
            }
            // A turn going on (or asking, or failing) takes a waiting
            // finish with it.
            if status.indicator != Indicator::None {
                self.settling.remove(&session.chat_id);
            }
            if let Some(prev) = prev
                && let Some(ping) = status.ping_since(&prev, false)
            {
                let title = chat
                    .and_then(|chat| chat.title.clone())
                    .unwrap_or_else(|| "New session".into());
                match ping {
                    // Published with the next turn already running: the
                    // person's message carried it on, nothing finished.
                    Ping::Done if status.indicator == Indicator::Working => {}
                    Ping::Done => {
                        self.settling
                            .insert(session.chat_id.clone(), (title, now + DONE_SETTLE));
                    }
                    _ => due.push((title, ping, session.chat_id.clone())),
                }
            }
        }
        self.post_due(due);
    }

    /// Send `chat`'s phase on when it changed (first sight included, so a
    /// restarted engine brings the card up to date).
    fn track_activity(&mut self, chat: &Chat, status: &SessionNotificationState) {
        let Some(activity) = &self.activity else { return };
        let (last, turn) = self
            .phases
            .get(&chat.id)
            .cloned()
            .unwrap_or(("idle", None));
        let next = match status.indicator {
            Indicator::Working => "working",
            Indicator::AwaitingInput => "input",
            Indicator::Errored => "failed",
            // Stopped: finished if a turn completed since it went to work,
            // else interrupted (off the card).
            _ if matches!(last, "working" | "input") => {
                if status.last_completed_turn != turn { "done" } else { "idle" }
            }
            _ => last,
        };
        // A finish you've already looked at is gone from the app, so it goes
        // off the card too.
        let next = if next == "done" && !chat.unseen() { "idle" } else { next };
        if next == last {
            return;
        }
        let turn = if matches!(next, "working" | "input") && !matches!(last, "working" | "input") {
            status.last_completed_turn.clone()
        } else {
            turn
        };
        self.phases.insert(chat.id.clone(), (next, turn));
        activity(&ActivityRow {
            chat_id: chat.id.clone(),
            title: chat.title.clone().unwrap_or_else(|| "New session".into()),
            project: chat
                .cwd
                .as_deref()
                .and_then(|cwd| Path::new(cwd).file_name())
                .map(|name| name.to_string_lossy().into_owned()),
            phase: next,
            harness: chat.config.as_ref().map(|config| config.harness.as_str()),
        });
    }

    /// When the next waiting finish rings.
    fn next_settled(&self) -> Option<chrono::DateTime<chrono::Utc>> {
        self.settling.values().map(|(_, at)| *at).min()
    }

    /// Ring the finishes that have stood for [`DONE_SETTLE`].
    fn flush(&mut self, now: chrono::DateTime<chrono::Utc>) {
        let stood: Vec<String> = self
            .settling
            .iter()
            .filter(|(_, (_, at))| *at <= now)
            .map(|(chat, _)| chat.clone())
            .collect();
        let due = stood
            .into_iter()
            .filter_map(|chat| {
                let (title, _) = self.settling.remove(&chat)?;
                Some((title, Ping::Done, chat))
            })
            .collect();
        self.post_due(due);
    }

    fn post_due(&mut self, due: Vec<(String, Ping, String)>) {
        if let Some(phone) = &self.phone {
            for (title, ping, chat_id) in &due {
                phone(*ping, title, ping_body(*ping), chat_id);
            }
        }
        if due.is_empty() {
            return;
        }
        let Some(prefs) = self.allowed() else { return };
        for (title, ping, chat_id) in due {
            if !prefs.wants(ping) {
                continue;
            }
            let body = ping_body(ping);
            tracing::info!(chat = %chat_id, body, "desktop banner");
            (self.post)(&title, body, Some(&chat_id));
        }
    }

    fn connectivity(&mut self, state: ConnectivityState, now: Instant) {
        if self.connectivity.update(state, true, now).is_none()
            || !self.allowed().is_some_and(|prefs| prefs.connection)
        {
            return;
        }
        let body = match state {
            ConnectivityState::Offline => "Your device is offline",
            _ => "Commutator is trying to reconnect",
        };
        (self.post)("Connection unavailable", body, None);
    }

    /// New releases not bannered yet (a confirmed current/updated status
    /// re-arms versionless availability).
    fn unseen_updates(&mut self, statuses: &[HarnessUpdateStatus]) -> Vec<String> {
        for status in statuses {
            if matches!(
                status.phase,
                HarnessUpdatePhase::Current | HarnessUpdatePhase::Updated
            ) {
                self.updates_seen
                    .remove(&versionless_key(&self.device, status.harness));
            }
        }
        statuses
            .iter()
            .filter_map(|status| update_key(&self.device, status))
            .filter(|key| !self.updates_seen.contains(key))
            .collect()
    }

    /// Release discoveries finish independently, so the caller debounces and
    /// this delivers one aggregate banner for everything new.
    fn updates(&mut self, statuses: &[HarnessUpdateStatus]) {
        let new = self.unseen_updates(statuses);
        if new.is_empty() {
            return;
        }
        let count = new.len();
        self.updates_seen.extend(new);
        if !self.allowed().is_some_and(|prefs| prefs.agent_updates) {
            return;
        }
        let body = if count == 1 {
            "A coding agent update is ready"
        } else {
            "Coding agent updates are ready"
        };
        (self.post)(
            &format!(
                "{count} agent update{} available",
                if count == 1 { "" } else { "s" }
            ),
            body,
            Some(commutator_notify::AGENT_UPDATES_TARGET),
        );
    }
}

/// Watch this engine's sessions, connectivity and agent updates and post
/// banners for them until the runtime shuts down.
pub(crate) fn spawn(
    core: &crate::EngineCore,
    data_dir: PathBuf,
    auth: crate::Auth,
) -> tokio::task::JoinHandle<()> {
    let mut sessions = core
        .workspace
        .merged_sessions_watch(core.sessions.watch_sessions());
    let mut chats = core.workspace.watch_chats();
    let mut connectivity = core.doc_host.watch_connectivity();
    let mut updates = core.harness_updates.watch();
    let mut notifier = Notifier::new(
        data_dir,
        core.device_id.clone(),
        core.viewport_focus.clone(),
        // A headless machine only notifies phones.
        if enabled() {
            Box::new(commutator_notify::post)
        } else {
            Box::new(|_: &str, _: &str, _: Option<&str>| {})
        },
    );
    notifier.phone = Some(phone_push(auth.clone()));
    notifier.activity = Some(activity_push(auth.clone()));
    let mut widgets = core.phone_widgets.watch();
    tokio::spawn(async move {
        const UPDATE_DEBOUNCE: Duration = Duration::from_secs(1);
        // Phone widgets go to the server at most once a minute, the last list
        // of the minute; one kept from before goes once at start.
        const WIDGETS_EVERY: Duration = Duration::from_secs(60);
        let mut widgets_due = (!widgets.borrow_and_update().is_empty()).then(tokio::time::Instant::now);
        let mut widgets_sent: Option<tokio::time::Instant> = None;
        // Seed every baseline silently.
        notifier.sessions(
            &sessions.borrow_and_update(),
            &chats.borrow_and_update(),
            chrono::Utc::now(),
        );
        notifier.connectivity(connectivity.borrow_and_update().state, Instant::now());
        let mut updates_due: Option<tokio::time::Instant> =
            Some(tokio::time::Instant::now() + UPDATE_DEBOUNCE);
        loop {
            let settles_at = notifier.next_settled();
            tokio::select! {
                changed = sessions.changed() => {
                    if changed.is_err() { break; }
                    let sessions = sessions.borrow_and_update().clone();
                    notifier.sessions(&sessions, &chats.borrow(), chrono::Utc::now());
                }
                changed = chats.changed() => {
                    if changed.is_err() { break; }
                    let chats = chats.borrow_and_update().clone();
                    notifier.sessions(&sessions.borrow(), &chats, chrono::Utc::now());
                }
                changed = connectivity.changed() => {
                    if changed.is_err() { break; }
                    let state = connectivity.borrow_and_update().state;
                    notifier.connectivity(state, Instant::now());
                }
                changed = widgets.changed() => {
                    if changed.is_err() { break; }
                    widgets.borrow_and_update();
                    let now = tokio::time::Instant::now();
                    widgets_due.get_or_insert(widgets_sent.map_or(now, |at| (at + WIDGETS_EVERY).max(now)));
                }
                _ = async {
                    match widgets_due {
                        Some(at) => tokio::time::sleep_until(at).await,
                        None => std::future::pending().await,
                    }
                } => {
                    widgets_due = None;
                    widgets_sent = Some(tokio::time::Instant::now());
                    widgets_push(&auth, &widgets.borrow());
                }
                changed = updates.changed() => {
                    if changed.is_err() { break; }
                    updates.borrow_and_update();
                    updates_due.get_or_insert(tokio::time::Instant::now() + UPDATE_DEBOUNCE);
                }
                _ = async {
                    match settles_at {
                        Some(at) => {
                            let wait = (at - chrono::Utc::now()).to_std().unwrap_or_default();
                            tokio::time::sleep(wait).await;
                        }
                        None => std::future::pending().await,
                    }
                } => {
                    notifier.flush(chrono::Utc::now());
                }
                _ = async {
                    match updates_due {
                        Some(at) => tokio::time::sleep_until(at).await,
                        None => std::future::pending().await,
                    }
                } => {
                    updates_due = None;
                    let statuses = updates.borrow().clone();
                    notifier.updates(&statuses);
                }
            }
        }
    })
}

/// Hands pings to the server for the account's phones (`POST /push`), as
/// whoever is signed in when one is due; signed out, nothing goes.
fn phone_push(auth: crate::Auth) -> Phone {
    Box::new(move |ping, title, body, chat_id| {
        let Some(account) = auth.account() else { return };
        let kind = match ping {
            Ping::Done => "done",
            Ping::Request => "input",
            Ping::Attention => "failed",
        };
        let (title, body, chat_id) = (title.to_owned(), body.to_owned(), chat_id.to_owned());
        tokio::spawn(async move {
            if let Err(err) =
                commutator_account::push(&account.server_url, &account.token, &chat_id, kind, &title, &body).await
            {
                tracing::debug!(error = %err, "phone push not sent");
            }
        });
    })
}

/// Hands this machine's phone widgets to the server (`POST /widgets`), which
/// nudges the account's phones; signed out, nothing goes.
fn widgets_push(auth: &crate::Auth, widgets: &[commutator_proto::PhoneWidget]) {
    let Some(account) = auth.account() else { return };
    let Ok(list) = serde_json::to_value(widgets) else { return };
    tokio::spawn(async move {
        if let Err(err) = commutator_account::phone_widgets(&account.server_url, &account.token, &list).await {
            tracing::debug!(error = %err, "phone widgets not sent");
        }
    });
}

/// Hands chat phases to the server for the phones' Live Activities (`POST
/// /activity`), in order: one at a time, so a quick working → done never
/// lands the wrong way round.
fn activity_push(auth: crate::Auth) -> Activity {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<ActivityRow>();
    tokio::spawn(async move {
        while let Some(row) = rx.recv().await {
            let Some(account) = auth.account() else { continue };
            if let Err(err) = commutator_account::activity(
                &account.server_url,
                &account.token,
                &row.chat_id,
                &row.title,
                row.project.as_deref(),
                row.phase,
                row.harness,
            )
            .await
            {
                tracing::warn!(error = %err, "live activity phase not sent");
            }
        }
    });
    Box::new(move |row| {
        let _ = tx.send(row.clone());
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_plugin_s_banner_keeps_to_the_settings_and_its_pace() {
        assert_eq!(asked_outcome(true, false, true, true), "posted");
        assert_eq!(
            asked_outcome(true, true, true, true),
            "held",
            "only when in the background, and a window is in front"
        );
        assert_eq!(asked_outcome(true, true, false, true), "posted");
        assert_eq!(asked_outcome(false, false, false, true), "off");
        assert_eq!(
            asked_outcome(true, false, false, false),
            "unavailable",
            "a server never shows banners"
        );
        let mut history = std::collections::VecDeque::new();
        let t0 = Instant::now();
        assert!(asked_in_time(&mut history, t0));
        assert!(
            !asked_in_time(&mut history, t0 + Duration::from_secs(1)),
            "too soon after the last"
        );
        let mut at = t0;
        for _ in 1..ASKED_PER_MINUTE {
            at += ASKED_APART;
            assert!(asked_in_time(&mut history, at));
        }
        assert!(
            !asked_in_time(&mut history, at + ASKED_APART),
            "a minute's worth"
        );
        assert!(
            asked_in_time(&mut history, t0 + Duration::from_secs(61)),
            "a minute on, one more"
        );
    }

    use super::*;
    use std::sync::{Arc, Mutex};

    fn baseline(indicator: Indicator, turn: Option<&str>) -> SessionNotificationState {
        SessionNotificationState {
            indicator,
            last_completed_turn: turn.map(str::to_owned),
            fresh: true,
        }
    }

    #[test]
    fn interrupted_and_expired_activity_never_ping() {
        let working = baseline(Indicator::Working, Some("old"));
        let idle = baseline(Indicator::None, Some("old"));
        assert_eq!(idle.ping_since(&working, false), None);
        // An older host without explicit completion metadata is silent too.
        assert_eq!(
            baseline(Indicator::None, None).ping_since(&baseline(Indicator::Working, None), false),
            None
        );
    }

    #[test]
    fn a_run_error_pings_once_and_never_masquerades_as_completion() {
        let working = baseline(Indicator::Working, Some("old"));
        let errored = baseline(Indicator::Errored, Some("failed"));
        assert_eq!(errored.ping_since(&working, false), Some(Ping::Attention));
        assert_eq!(errored.ping_since(&errored, false), None);
    }

    #[test]
    fn durable_connectivity_degradation_pings_once_per_outage() {
        use commutator_proto::ConnectivityState as State;

        assert_eq!(
            connectivity_ping_since(State::Connected, State::Disabled),
            None
        );
        assert_eq!(
            connectivity_ping_since(State::Reconnecting, State::Connected),
            Some(Ping::Attention)
        );
        assert_eq!(
            connectivity_ping_since(State::Offline, State::Reconnecting),
            None
        );
        assert_eq!(
            connectivity_ping_since(State::Connected, State::Offline),
            None
        );
        assert_eq!(
            connectivity_ping_since(State::Offline, State::Connected),
            Some(Ping::Attention)
        );
    }

    #[test]
    fn ordinary_queue_completions_survive_coalesced_working_states() {
        let first = baseline(Indicator::Working, None);
        let second = baseline(Indicator::Working, Some("first"));
        assert_eq!(second.ping_since(&first, false), Some(Ping::Done));
        assert_eq!(second.ping_since(&second, false), None);
        let last = baseline(Indicator::None, Some("second"));
        assert_eq!(last.ping_since(&second, false), Some(Ping::Done));
        assert_eq!(last.ping_since(&last, false), None);
    }

    #[test]
    fn pending_send_consumes_completion_but_preserves_input_requests() {
        let before = baseline(Indicator::Working, None);
        let settled = baseline(Indicator::None, Some("first"));
        assert_eq!(settled.ping_since(&before, true), None);
        assert_eq!(settled.ping_since(&settled, false), None);
        let question = baseline(Indicator::AwaitingInput, Some("first"));
        assert_eq!(question.ping_since(&settled, true), Some(Ping::Request));
        assert_eq!(question.ping_since(&question, false), None);
    }

    #[test]
    fn stale_completion_is_consumed_without_replaying_on_a_heartbeat() {
        let before = baseline(Indicator::Working, None);
        let mut stale = baseline(Indicator::None, Some("old"));
        stale.fresh = false;
        assert_eq!(stale.ping_since(&before, false), None);
        let refreshed = baseline(Indicator::Working, Some("old"));
        assert_eq!(refreshed.ping_since(&stale, false), None);
    }

    #[test]
    fn connectivity_boot_outages_seed_silently_then_later_outages_alert() {
        use commutator_proto::ConnectivityState as State;
        let t0 = Instant::now();

        // Warm daemon: the first authoritative snapshot is already degraded.
        let mut warm = ConnectivityNotificationState::default();
        assert_eq!(warm.update(State::Disabled, false, t0), None);
        assert_eq!(warm.update(State::Offline, true, t0), None);
        assert_eq!(
            warm.update(State::Connected, true, t0 + Duration::from_secs(6)),
            None
        );
        assert_eq!(
            warm.update(State::Offline, true, t0 + Duration::from_secs(7)),
            Some(Ping::Attention)
        );

        // Cold daemon: the engine's grace initially masks the existing outage.
        let mut cold = ConnectivityNotificationState::default();
        assert_eq!(cold.update(State::Connected, true, t0), None);
        assert_eq!(
            cold.update(State::Offline, true, t0 + Duration::from_secs(4)),
            None
        );
        assert_eq!(
            cold.update(State::Connected, true, t0 + Duration::from_secs(5)),
            None
        );
        assert_eq!(
            cold.update(State::Reconnecting, true, t0 + Duration::from_secs(6)),
            Some(Ping::Attention)
        );

        // A quiet healthy boot may not publish another frame until the first
        // genuine outage; elapsed time arms that transition itself.
        let mut healthy = ConnectivityNotificationState::default();
        assert_eq!(healthy.update(State::Connected, true, t0), None);
        assert_eq!(
            healthy.update(State::Offline, true, t0 + Duration::from_secs(6)),
            Some(Ping::Attention)
        );

        // Replacing the runtime returns to bootstrap semantics even if the
        // prior runtime had already armed alerts.
        assert_eq!(
            healthy.update(State::Disabled, false, t0 + Duration::from_secs(7)),
            None
        );
        assert_eq!(
            healthy.update(State::Offline, true, t0 + Duration::from_secs(7)),
            None
        );
    }

    #[test]
    fn focus_reports_expire_and_clear() {
        let focus = ViewportFocus::default();
        let now = Instant::now();
        assert!(!focus.any_at(now));
        focus.set_at("window", true, now);
        assert!(focus.any_at(now + Duration::from_secs(10)));
        // A viewport that died focused stops holding banners back.
        assert!(!focus.any_at(now + ViewportFocus::TTL + Duration::from_secs(1)));
        focus.set_at("window", true, now);
        focus.set_at("window", false, now);
        assert!(!focus.any_at(now));
    }

    #[test]
    fn preferences_default_on_and_read_the_app_settings() {
        assert_eq!(
            Prefs::from_value(None),
            Prefs {
                enabled: true,
                completion: true,
                input: true,
                failure: true,
                connection: true,
                background_only: true,
                agent_updates: true
            }
        );
        let value = serde_json::json!({
            "notificationsEnabled": false,
            "notificationsBackgroundOnly": false,
            "notificationsCompletionEnabled": false,
            "theme": "dark",
        });
        assert_eq!(
            Prefs::from_value(Some(&value)),
            Prefs {
                enabled: false,
                completion: false,
                input: true,
                failure: true,
                connection: true,
                background_only: false,
                agent_updates: true
            }
        );
    }

    type Posted = Arc<Mutex<Vec<(String, String, Option<String>)>>>;

    fn notifier(dir: &Path) -> (Notifier, Posted, ViewportFocus) {
        let posted: Posted = Arc::default();
        let sink = posted.clone();
        let focus = ViewportFocus::default();
        let notifier = Notifier::new(
            dir.to_path_buf(),
            "mac".into(),
            focus.clone(),
            Box::new(move |title, body, target| {
                sink.lock()
                    .unwrap()
                    .push((title.into(), body.into(), target.map(str::to_owned)));
            }),
        );
        (notifier, posted, focus)
    }

    fn session(chat_id: &str, turn: Option<&str>, now: chrono::DateTime<chrono::Utc>) -> Session {
        serde_json::from_value(serde_json::json!({
            "chatId": chat_id,
            "deviceId": "mac",
            "status": "idle",
            "updatedAt": now,
            "lastCompletedTurn": turn,
        }))
        .expect("session fixture")
    }

    fn chat(id: &str, title: &str, parent: Option<&str>) -> Chat {
        let mut chat: Chat = serde_json::from_value(serde_json::json!({
            "id": id,
            "title": title,
            "deviceId": "mac",
            "archived": false,
            "cwd": null,
            "branch": null,
            "checkoutId": null,
            "config": null,
            "lastMessagePreview": null,
            "lastMessageAt": null,
            "createdAt": chrono::Utc::now(),
        }))
        .expect("chat fixture");
        chat.parent_chat_id = parent.map(str::to_owned);
        chat
    }

    #[test]
    fn finished_runs_banner_top_level_chats_unless_focused_or_off() {
        let dir = tempfile::tempdir().unwrap();
        let (mut notifier, posted, focus) = notifier(dir.path());
        let now = chrono::Utc::now();
        let chats = [
            chat("a", "Fix the build", None),
            chat("side", "Side", Some("a")),
        ];
        // First sight seeds silently.
        notifier.sessions(
            &[
                session("a", Some("t1"), now),
                session("side", Some("s1"), now),
            ],
            &chats,
            now,
        );
        assert!(posted.lock().unwrap().is_empty());
        // A finished run on the top-level chat banners; the side chat doesn't.
        notifier.sessions(
            &[
                session("a", Some("t2"), now),
                session("side", Some("s2"), now),
            ],
            &chats,
            now,
        );
        // (Once it has settled: a finish waits a moment for a turn to follow.)
        notifier.flush(now + DONE_SETTLE);
        assert_eq!(
            *posted.lock().unwrap(),
            vec![(
                "Fix the build".into(),
                "Run finished".into(),
                Some("a".into())
            )]
        );
        // A focused window holds it back (background-only is the default).
        focus.set("window", true);
        notifier.sessions(&[session("a", Some("t3"), now)], &chats, now);
        notifier.flush(now + DONE_SETTLE);
        assert_eq!(posted.lock().unwrap().len(), 1);
        // Banners off: nothing, focused or not.
        focus.set("window", false);
        std::fs::write(
            dir.path().join("ui-settings.json"),
            r#"{"notificationsEnabled": false}"#,
        )
        .unwrap();
        notifier.sessions(&[session("a", Some("t4"), now)], &chats, now);
        notifier.flush(now + DONE_SETTLE);
        assert_eq!(posted.lock().unwrap().len(), 1);
    }

    fn working(chat_id: &str, turn: Option<&str>, now: chrono::DateTime<chrono::Utc>) -> Session {
        let mut row = session(chat_id, turn, now);
        row.status = commutator_proto::SessionStatus::Working;
        row.started_at = Some(now);
        row
    }

    /// Your own message never rings "finished". These are the rows
    /// crates/engine/src/sessions.rs publishes at such a send.
    #[test]
    fn a_send_steer_or_queued_send_never_rings_finished() {
        let dir = tempfile::tempdir().unwrap();
        let (mut notifier, posted, _) = notifier(dir.path());
        let chats = [chat("a", "Fix the build", None)];
        let t0 = chrono::Utc::now();
        let at = |ms: i64| t0 + chrono::Duration::milliseconds(ms);
        notifier.sessions(&[session("a", Some("t1"), at(0))], &chats, at(0));

        // A plain send to an idle chat: Working, the marker as it was.
        notifier.sessions(&[working("a", Some("t1"), at(10))], &chats, at(10));
        notifier.flush(at(10_000));
        // A steer (or a queued row taken) as the turn ends: the end is
        // published with Working, the person's message carrying it on.
        notifier.sessions(&[working("a", Some("t2"), at(20))], &chats, at(20));
        notifier.flush(at(10_000));
        // A send that replaces the runtime: the held end lands Idle, then
        // the new turn starts a moment later.
        notifier.sessions(&[session("a", Some("t3"), at(30))], &chats, at(30));
        notifier.sessions(&[working("a", Some("t3"), at(200))], &chats, at(200));
        notifier.flush(at(10_000));
        assert!(
            posted.lock().unwrap().is_empty(),
            "rang on a send: {:?}",
            posted.lock().unwrap()
        );

        // The turn your message started finishing: that rings, once.
        notifier.sessions(&[session("a", Some("t4"), at(20_000))], &chats, at(20_000));
        notifier.flush(at(30_000));
        notifier.flush(at(40_000));
        assert_eq!(posted.lock().unwrap().len(), 1);
    }

    /// A question or a failure doesn't wait: it rings at once.
    #[test]
    fn a_question_or_failure_rings_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let (mut notifier, posted, _) = notifier(dir.path());
        let chats = [chat("a", "Fix the build", None)];
        let now = chrono::Utc::now();
        notifier.sessions(&[working("a", Some("t1"), now)], &chats, now);
        let mut asking = working("a", Some("t1"), now);
        asking.status = commutator_proto::SessionStatus::AwaitingInput;
        notifier.sessions(&[asking], &chats, now);
        assert_eq!(posted.lock().unwrap().len(), 1);
        assert_eq!(posted.lock().unwrap()[0].1, "Waiting on your input");
    }

    /// Each kind has its own switch: with finishes off, a question and a
    /// failure still show; the connection's is apart from a run's failure.
    #[test]
    fn each_kind_of_banner_turns_off_alone() {
        let kinds = [
            ("notificationsCompletionEnabled", "Run finished"),
            ("notificationsInputEnabled", "Waiting on your input"),
            ("notificationsFailureEnabled", "Run failed"),
            ("notificationsConnectionEnabled", "Your device is offline"),
        ];
        for (key, silenced) in kinds {
            let dir = tempfile::tempdir().unwrap();
            let (mut notifier, posted, _) = notifier(dir.path());
            std::fs::write(
                dir.path().join("ui-settings.json"),
                serde_json::json!({ key: false }).to_string(),
            )
            .unwrap();
            let chats = [chat("a", "Fix the build", None)];
            let now = chrono::Utc::now();
            let t0 = Instant::now();
            notifier.connectivity(ConnectivityState::Connected, t0);
            notifier.connectivity(ConnectivityState::Connected, t0 + Duration::from_secs(6));
            notifier.connectivity(ConnectivityState::Offline, t0 + Duration::from_secs(7));
            notifier.sessions(&[session("a", Some("t1"), now)], &chats, now);
            notifier.sessions(&[session("a", Some("t2"), now)], &chats, now);
            notifier.flush(now + DONE_SETTLE);
            for status in [
                commutator_proto::SessionStatus::AwaitingInput,
                commutator_proto::SessionStatus::Errored,
            ] {
                let mut row = working("a", Some("t2"), now);
                row.status = status;
                notifier.sessions(&[row], &chats, now);
            }
            let shown: Vec<String> = posted.lock().unwrap().iter().map(|p| p.1.clone()).collect();
            for (_, body) in kinds {
                assert_eq!(shown.iter().any(|s| s == body), body != silenced, "{key}: {shown:?}");
            }
        }
    }

    /// Phones get the pings even with the desktop's banners off or a window
    /// in front: they have their own settings.
    #[test]
    fn phones_hear_every_ping_whatever_the_desktop_settings() {
        let dir = tempfile::tempdir().unwrap();
        let (mut notifier, posted, focus) = notifier(dir.path());
        let phoned: Arc<Mutex<Vec<(Ping, String, String)>>> = Arc::default();
        let sink = phoned.clone();
        notifier.phone = Some(Box::new(move |ping, title, _, chat| {
            sink.lock().unwrap().push((ping, title.into(), chat.into()));
        }));
        std::fs::write(dir.path().join("ui-settings.json"), r#"{"notificationsEnabled": false}"#).unwrap();
        focus.set("window", true);
        let chats = [chat("a", "Fix the build", None), chat("side", "Side", Some("a"))];
        let now = chrono::Utc::now();
        notifier.sessions(&[session("a", Some("t1"), now), session("side", Some("s1"), now)], &chats, now);
        notifier.sessions(&[session("a", Some("t2"), now), session("side", Some("s2"), now)], &chats, now);
        notifier.flush(now + DONE_SETTLE);
        assert!(posted.lock().unwrap().is_empty());
        assert_eq!(*phoned.lock().unwrap(), vec![(Ping::Done, "Fix the build".into(), "a".into())]);
    }

    /// A chat's Live Activity row follows it: working, then done when a turn
    /// completed, idle when it was stopped; side chats never show.
    #[test]
    fn chats_phases_go_to_the_live_activity() {
        let dir = tempfile::tempdir().unwrap();
        let (mut notifier, _, _) = notifier(dir.path());
        let sent: Arc<Mutex<Vec<(String, &'static str)>>> = Arc::default();
        let sink = sent.clone();
        notifier.activity = Some(Box::new(move |row| {
            sink.lock().unwrap().push((row.chat_id.clone(), row.phase));
        }));
        let mut a = chat("a", "Fix the build", None);
        a.cwd = Some("/src/commutator".into());
        let now = chrono::Utc::now();
        // Not looked at yet: a finish already seen goes off the card.
        a.last_message_at = Some(now);
        let chats = [a, chat("side", "Side", Some("a"))];
        notifier.sessions(&[session("a", Some("t1"), now), working("side", None, now)], &chats, now);
        notifier.sessions(&[working("a", Some("t1"), now), working("side", None, now)], &chats, now);
        notifier.sessions(&[session("a", Some("t2"), now)], &chats, now);
        notifier.sessions(&[working("a", Some("t2"), now)], &chats, now);
        notifier.sessions(&[session("a", Some("t2"), now)], &chats, now);
        assert_eq!(
            *sent.lock().unwrap(),
            vec![
                ("a".into(), "working"),
                ("a".into(), "done"),
                ("a".into(), "working"),
                ("a".into(), "idle"),
            ]
        );
    }

    #[test]
    fn agent_updates_banner_once_per_release() {
        let dir = tempfile::tempdir().unwrap();
        let (mut notifier, posted, _) = notifier(dir.path());
        let status = |phase: &str, version: Option<&str>| -> HarnessUpdateStatus {
            serde_json::from_value(serde_json::json!({
                "harness": "codex",
                "phase": phase,
                "latestVersion": version,
            }))
            .expect("update fixture")
        };
        notifier.updates(&[status("available", Some("1.2"))]);
        notifier.updates(&[status("available", Some("1.2"))]);
        assert_eq!(posted.lock().unwrap().len(), 1);
        assert_eq!(
            posted.lock().unwrap()[0].2.as_deref(),
            Some(commutator_notify::AGENT_UPDATES_TARGET)
        );
        // Versionless availability re-arms after the agent reports current.
        notifier.updates(&[status("available", None)]);
        notifier.updates(&[status("current", None)]);
        notifier.updates(&[status("available", None)]);
        assert_eq!(posted.lock().unwrap().len(), 3);
    }
}
