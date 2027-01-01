//! Sessions: one chat's doc mirror, its incrementally maintained transcript,
//! the composer state, and every command a viewer can issue.
//!
//! Writer discipline (what a viewer writes into the session doc):
//! - `commands`: append-only own entries (run / steer / interrupt /
//!   respondInput) with client-minted message ids for optimistic echo;
//! - `queue`: enqueue + reorder. Edits and removals go through the host
//!   (lease / acknowledgement RPCs) because it serializes them with delivery.
//!
//! The host writes all transcript entries and command outcomes.

mod snapshot;
pub(crate) mod transcript;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock, Weak};

use tokio::sync::watch;
use commutator_doc::{
    CommandBasedOn, MessagePart, MessageRole, MessageStatus, QueueDeliveryGate, QueuedMessage,
    SessionCommandEntry, SessionCommandPayload, SessionCommandStatus, SessionDoc,
    SessionMessageEntry,
};
use commutator_proto::{
    ChatIndicator, ContextUsage, RunRequest, SandboxLevel, SecretStatus, UserInputAnswer,
    WorktreeSpec,
};

pub use snapshot::{
    AppendHint, ComposerState, Entry, GuestFile, GuestRequest, GuestShare, HostCapabilities,
    HostInfo, InputRequest, LiveStatus, LocalEcho, PendingKind, PendingSend, QueueGate, QueueItem, RoomState, SecretRequest,
    SessionSnapshot, SnapshotDelta, TranscriptLoad,
};
use transcript::{Dirty, Tracker};

use crate::attachments;
use crate::client::ClientInner;
use crate::connectivity::{ConnectivityState, SendState, send_state};
use crate::error::{ClientError, Result};
use crate::{lock, now_ms, read, write};

/// Coalescing window for remote-import republishes (one display frame).
const REFRESH_FRAME: std::time::Duration = std::time::Duration::from_millis(16);
/// How long an empty transcript on screen says it's syncing. Past this, saying so
/// would be an endless spinner, so it says what it's waiting for instead.
const LOAD_PATIENCE_MS: i64 = 20_000;

impl Drop for SessionCore {
    fn drop(&mut self) {
        self.tasks.cancel();
    }
}

/// What to do with a message typed while the agent is working.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum BusyPolicy {
    /// Park it on the shared queue until the turn ends (the default).
    #[default]
    Queue,
    /// Deliver mid-turn: a steer command into the live turn when the
    /// harness steers mid-turn (the host holds it for turn-boundary agents
    /// and never interrupts to deliver it); otherwise it queues.
    Steer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QueueAction {
    SendNow,
    Steer,
    Remove,
}

/// Image bytes picked in the composer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutgoingAttachment {
    pub name: String,
    pub mime_type: String,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SendRequest {
    pub text: String,
    pub attachments: Vec<OutgoingAttachment>,
    /// Host-side isolated worktree for this run (new-session "New worktree").
    pub worktree: Option<WorktreeSpec>,
    pub busy: BusyPolicy,
}

impl SendRequest {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Default::default()
        }
    }
}

/// A guest link just made: the address to hand the guest, and its end.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuestLink {
    pub url: String,
    pub expires_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SendOutcome {
    /// A new turn was requested (`run`); echo id = `message_id`.
    Started { message_id: String },
    /// Delivered into the live turn (`steer`).
    Steered { message_id: String },
    /// Parked on the shared queue.
    Queued { queue_id: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueEditLease {
    pub row_id: String,
    pub lease_id: String,
    /// Row text at lease time (edit starts from this).
    pub text: String,
    pub base_text_hash: String,
    pub expires_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueueEditStart {
    Acquired(QueueEditLease),
    /// Another editor holds the row.
    Locked,
    /// The row left the queue.
    Missing,
    /// Host unreachable / capability missing.
    Unavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueEditAction {
    /// Save the new text.
    Commit,
    /// Keep the old text, release the row.
    Cancel,
    /// Delete the row.
    Discard,
    /// Release without changing anything.
    Release,
}

impl QueueEditAction {
    fn wire(self) -> &'static str {
        match self {
            QueueEditAction::Commit => "commit",
            QueueEditAction::Cancel => "cancel",
            QueueEditAction::Discard => "discard",
            QueueEditAction::Release => "releaseUnchanged",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueEditFinish {
    Finished,
    /// The row changed under the lease (hash mismatch).
    Conflict,
    Missing,
    /// The lease was superseded or expired.
    Lost,
    Unavailable,
}

/// Mutable per-session state behind one lock.
struct CoreState {
    tracker: Tracker,
    queue: Vec<QueuedMessage>,
    commands: Vec<SessionCommandEntry>,
    context_usage: Option<ContextUsage>,
    /// Stable echo entries by message id.
    echoes: HashMap<String, Arc<Entry>>,
    pending: Vec<PendingSend>,
    /// Delivery-grace clock per message id (retry restarts it).
    grace_started: HashMap<String, i64>,
    queue_actions_pending: HashSet<String>,
    queue_error: Option<String>,
    guest_share: Option<GuestShare>,
    last_submitted: Option<String>,
    transfer_progress: Option<f64>,
    hydrated: bool,
    /// The chat has entries before the ones held here.
    earlier: bool,
    transcript_revision: u64,
    composer_revision: u64,
}

pub(crate) struct SessionCore {
    pub(crate) chat_id: String,
    client: Weak<ClientInner>,
    /// When a view last attached (ms): the idle clock's and the load's starting point.
    attached_at_ms: std::sync::atomic::AtomicI64,
    refresh_wake: Arc<tokio::sync::Notify>,
    tasks: tokio_util::sync::CancellationToken,
    doc: Arc<SessionDoc>,
    write_gate: Mutex<()>,
    dirty: Arc<Mutex<Dirty>>,
    _subscription: loro::Subscription,
    state: Mutex<CoreState>,
    transcript_tx: watch::Sender<Arc<SessionSnapshot>>,
    composer: RwLock<Arc<ComposerState>>,
    /// Serializes composer recomputes: each reads its inputs and publishes
    /// under it, so an older read can't land after a newer one.
    recompute_gate: Mutex<()>,
    view_attached: AtomicBool,
    /// A page before the held entries is wanted ([`Self::load_earlier`]), and
    /// its waker.
    loading_earlier: AtomicBool,
    load_earlier_wake: Arc<tokio::sync::Notify>,
    /// The guest link watch, while a view is attached.
    guest_watch: Mutex<Option<tokio_util::sync::CancellationToken>>,
    /// Last open/attach/detach (warm-set eviction order).
    touched_ms: std::sync::atomic::AtomicI64,
}

impl SessionCore {
    pub(crate) fn new(
        chat_id: &str,
        client: &Arc<ClientInner>,
        doc: SessionDoc,
    ) -> Arc<Self> {
        let doc = Arc::new(doc);
        let dirty = Arc::new(Mutex::new(Dirty::all()));
        let sink = dirty.clone();
        let subscription = doc.doc().subscribe_root(Arc::new(move |event| {
            lock(&sink).observe(&event);
        }));
        let (transcript_tx, _) = watch::channel(Arc::new(SessionSnapshot {
            chat_id: chat_id.to_owned(),
            ..Default::default()
        }));
        let composer = Arc::new(empty_composer(chat_id));
        let refresh_wake = Arc::new(tokio::sync::Notify::new());
        let tasks = client.cancel.child_token();
        let core = Arc::new(Self {
            chat_id: chat_id.to_owned(),
            client: Arc::downgrade(client),
            attached_at_ms: std::sync::atomic::AtomicI64::new(0),
            refresh_wake: refresh_wake.clone(),
            tasks: tasks.clone(),
            doc,
            write_gate: Mutex::new(()),
            dirty,
            _subscription: subscription,
            state: Mutex::new(CoreState {
                tracker: Tracker::new(),
                queue: Vec::new(),
                commands: Vec::new(),
                context_usage: None,
                echoes: HashMap::new(),
                pending: Vec::new(),
                grace_started: HashMap::new(),
                queue_actions_pending: HashSet::new(),
                queue_error: None,
                guest_share: None,
                last_submitted: None,
                transfer_progress: None,
                hydrated: false,
                earlier: false,
                transcript_revision: 0,
                composer_revision: 0,
            }),
            transcript_tx,
            composer: RwLock::new(composer),
            recompute_gate: Mutex::new(()),
            view_attached: AtomicBool::new(false),
            loading_earlier: AtomicBool::new(false),
            load_earlier_wake: Arc::default(),
            guest_watch: Mutex::new(None),
            touched_ms: std::sync::atomic::AtomicI64::new(now_ms()),
        });
        // Coalesced republish for remote imports (a backfill of N rows costs
        // ~one refresh per frame, not N).
        let weak = Arc::downgrade(&core);
        crate::runtime::shared().spawn(async move {
            loop {
                tokio::select! {
                    _ = tasks.cancelled() => return,
                    _ = refresh_wake.notified() => {}
                }
                let Some(core) = weak.upgrade() else { return };
                core.refresh();
                drop(core);
                tokio::time::sleep(REFRESH_FRAME).await;
            }
        });
        core
    }

    /// Remote change landed: refresh on the next frame.
    pub(crate) fn schedule_refresh(&self) {
        self.refresh_wake.notify_one();
    }

    pub(crate) fn doc(&self) -> &Arc<SessionDoc> {
        &self.doc
    }

    /// Cancelled when this session is dropped (its background tasks stop).
    pub(crate) fn cancel_token(&self) -> tokio_util::sync::CancellationToken {
        self.tasks.clone()
    }

    fn client(&self) -> Result<Arc<ClientInner>> {
        self.client.upgrade().ok_or(ClientError::Closed)
    }

    pub(crate) fn set_hydrated(&self) {
        lock(&self.state).hydrated = true;
    }

    pub(crate) fn set_earlier(&self, earlier: bool) {
        lock(&self.state).earlier = earlier;
    }

    /// Ask for the page before the held entries, if there's one and it isn't
    /// on its way. Cheap: the transcript calls it as it scrolls.
    fn load_earlier(&self) {
        if self.snapshot().earlier && !self.loading_earlier.swap(true, Ordering::AcqRel) {
            self.load_earlier_wake.notify_one();
        }
    }

    pub(crate) fn loading_earlier(&self) -> bool {
        self.loading_earlier.load(Ordering::Acquire)
    }

    pub(crate) fn loaded_earlier(&self) {
        self.loading_earlier.store(false, Ordering::Release);
    }

    pub(crate) fn load_earlier_wake(&self) -> Arc<tokio::sync::Notify> {
        self.load_earlier_wake.clone()
    }

    /// Serialized doc write, then an incremental refresh.
    pub(crate) fn write<R>(
        &self,
        f: impl FnOnce(&SessionDoc) -> std::result::Result<R, commutator_doc::DocError>,
    ) -> Result<R> {
        let result = {
            let _gate = lock(&self.write_gate);
            f(&self.doc)?
        };
        self.refresh();
        Ok(result)
    }

    pub(crate) fn snapshot(&self) -> Arc<SessionSnapshot> {
        self.transcript_tx.borrow().clone()
    }

    pub(crate) fn subscribe(&self) -> watch::Receiver<Arc<SessionSnapshot>> {
        self.transcript_tx.subscribe()
    }

    pub(crate) fn composer(&self) -> Arc<ComposerState> {
        read(&self.composer).clone()
    }

    /// Oldest unadopted send (feeds the workspace row badge).
    pub(crate) fn send_state(&self) -> Option<SendState> {
        oldest_state(&lock(&self.state).pending)
    }

    pub(crate) fn has_pending_sends(&self) -> bool {
        !lock(&self.state).pending.is_empty()
    }

    /// Apply queued doc events + time-driven state; publish what changed.
    pub(crate) fn refresh(&self) {
        let Ok(client) = self.client() else { return };
        let dirty = std::mem::take(&mut *lock(&self.dirty));
        let now = now_ms();
        let degraded = client.chat_delivery_degraded(&self.chat_id);
        let workspace = client.workspace.snapshot();
        let (indicator_working, working_since_ms) = workspace
            .session(&self.chat_id)
            .map_or((false, None), |row| {
                (
                    row.host_indicator == ChatIndicator::Working,
                    row.working_since_ms,
                )
            });
        drop(workspace);
        let mut transcript_event = None;
        let send_before;
        let send_after;
        {
            let mut st = lock(&self.state);
            send_before = oldest_state(&st.pending);
            let change = st.tracker.refresh(self.doc.doc(), &dirty);
            if dirty.queue {
                st.queue = self.doc.read_queue().unwrap_or_default();
            }
            if dirty.commands {
                st.commands = self.doc.read_commands().unwrap_or_default();
            }
            if dirty.meta {
                st.context_usage = self.doc.context_usage();
            }
            let echoes_changed =
                derive_pending(&mut st, &client.config.device_id, degraded, now);
            send_after = oldest_state(&st.pending);
            let previous = self.snapshot();
            let streaming = st
                .tracker
                .entries()
                .last()
                .is_some_and(|e| e.is_streaming());
            let live = LiveFlags {
                // Saved mid-turn and with no way to hear the rest, a streaming tail
                // is only a copy of what was. "Writing…" with a clock running would
                // read as stuck, for as long as the host stays away.
                working: (indicator_working || streaming) && !degraded,
                working_since_ms,
            };
            let live_changed = previous.working != live.working
                || previous.working_since_ms != live.working_since_ms
                || previous.hydrated != st.hydrated
                || previous.earlier != st.earlier;
            if change.is_some()
                || echoes_changed
                || dirty.meta
                || live_changed
                || st.transcript_revision == 0
            {
                st.transcript_revision += 1;
                let snapshot = build_snapshot(&self.chat_id, &st, change, live, &previous);
                transcript_event = Some(snapshot.revision);
                self.transcript_tx.send_replace(Arc::new(snapshot));
            }
        }
        if let Some(revision) = transcript_event {
            client.events.session(&self.chat_id, revision);
        }
        self.recompute_composer(&client);
        if send_before != send_after {
            client.recompute_workspace();
        }
    }

    /// Rebuild the composer view (also after workspace/connectivity changes).
    pub(crate) fn recompute_composer(&self, client: &Arc<ClientInner>) {
        let _gate = lock(&self.recompute_gate);
        let workspace = client.workspace.snapshot();
        let row = workspace.session(&self.chat_id).cloned();
        let snapshot = self.snapshot();
        let degraded = client.chat_delivery_degraded(&self.chat_id);
        let room = client.room_state(&self.chat_id);
        let mut st = lock(&self.state);
        let host_id = row
            .as_ref()
            .map(|r| r.device_id.clone())
            .unwrap_or_default();
        let device = workspace.device(&host_id);
        let capabilities =
            client.host_capabilities(&host_id, row.as_ref().and_then(|r| r.harness.as_deref()));
        let indicator = row.as_ref().map_or(ChatIndicator::Idle, |r| r.indicator);
        let host_indicator = row
            .as_ref()
            .map_or(ChatIndicator::Idle, |r| r.host_indicator);
        let busy = matches!(
            host_indicator,
            ChatIndicator::Working | ChatIndicator::AwaitingInput
        );
        let turn_running = host_indicator == ChatIndicator::Working || snapshot.streaming;
        let transcript_load = self.transcript_load(client, &snapshot, device, st.hydrated);
        let mut next = ComposerState {
            chat_id: self.chat_id.clone(),
            revision: 0,
            title: row
                .as_ref()
                .map_or_else(|| "New session".into(), |r| r.title.clone()),
            host: HostInfo {
                device_id: host_id.clone(),
                name: device.map(|d| d.name.clone()),
                online: device.is_some_and(|d| d.online),
                capabilities,
            },
            live: LiveStatus {
                indicator,
                turn_running,
                working_since_ms: row.as_ref().and_then(|r| r.working_since_ms),
                streaming: snapshot.streaming,
                // Unreachable, a stop would wait in the doc and could land on a later turn.
                can_interrupt: (busy || snapshot.streaming) && !degraded,
            },
            queue: st
                .queue
                .iter()
                .map(|item| queue_item(item, &client.config.device_id, &st.queue_actions_pending))
                .collect(),
            pending_sends: st.pending.clone(),
            send_state: oldest_state(&st.pending),
            delivery_degraded: degraded,
            room,
            transfer_progress: st.transfer_progress,
            open_input: open_input(st.tracker.entries()),
            open_secret: open_secret(st.tracker.entries()),
            queue_error: st.queue_error.clone(),
            last_submitted_message_id: st.last_submitted.clone(),
            context_usage: st.context_usage,
            transcript_load,
            background: row
                .as_ref()
                .map(|r| r.background_tasks.clone())
                .unwrap_or_default(),
            guest_share: st.guest_share.clone(),
        };
        let current = self.composer();
        next.revision = current.revision;
        if *current == next {
            return;
        }
        st.composer_revision += 1;
        next.revision = st.composer_revision;
        drop(st);
        let revision = next.revision;
        *write(&self.composer) = Arc::new(next);
        client.events.composer(&self.chat_id, revision);
    }

    /// Why the transcript is empty, if it is. Anything held here shows at once, so
    /// the row is only read for a chat this device has nothing of.
    fn transcript_load(
        &self,
        client: &Arc<ClientInner>,
        snapshot: &SessionSnapshot,
        device: Option<&crate::workspace::DeviceView>,
        answered: bool,
    ) -> TranscriptLoad {
        if client.is_demo() || !snapshot.entries.is_empty() {
            return TranscriptLoad::Ready;
        }
        let attached_at = self.attached_at_ms.load(Ordering::Acquire);
        snapshot::transcript_load(snapshot::LoadInputs {
            has_content: false,
            has_messages: client
                .workspace
                .chat(&self.chat_id)
                .is_some_and(|chat| chat.last_message_at.is_some()),
            network: client.network_online()
                && client.connectivity().state != ConnectivityState::Offline,
            answered,
            host_online: device.is_some_and(|d| d.online),
            waited_too_long: self.view_attached()
                && attached_at > 0
                && now_ms() - attached_at >= LOAD_PATIENCE_MS,
        })
    }

    fn update_state(&self, f: impl FnOnce(&mut CoreState)) {
        f(&mut lock(&self.state));
        if let Ok(client) = self.client() {
            self.recompute_composer(&client);
        }
    }

    #[allow(dead_code)] // attachment escort progress (live uploads)
    pub(crate) fn set_transfer_progress(&self, progress: Option<f64>) {
        self.update_state(|st| st.transfer_progress = progress);
    }

    fn last_entry_id(&self) -> Option<String> {
        self.snapshot()
            .entries
            .get(..self.snapshot().transcript_len)
            .and_then(|e| e.last())
            .map(|e| e.id.clone())
    }

    fn queue_command(&self, device_id: &str, payload: SessionCommandPayload) -> Result<String> {
        self.queue_command_as(crate::new_id(), device_id, payload)
    }

    fn queue_command_as(
        &self,
        id: String,
        device_id: &str,
        payload: SessionCommandPayload,
    ) -> Result<String> {
        let now = now_ms();
        let entry = SessionCommandEntry {
            id,
            payload,
            issued_by: device_id.to_owned(),
            issued_at: now,
            based_on: self.last_entry_id().map(|turn_id| CommandBasedOn {
                turn_id: Some(turn_id),
                frontier: None,
            }),
            expires_at: Some(now + commutator_doc::COMMAND_DEFAULT_TTL_MS),
            status: SessionCommandStatus::Pending,
            resolution: None,
        };
        let id = entry.id.clone();
        self.write(|doc| doc.queue_command(&entry))?;
        Ok(id)
    }

    /// Upload staged `pending://` bytes to the engine under their upload ids;
    /// it holds the command (or queue row) until they land. A failed upload
    /// rejects the command with the reason, so the send turns Failed (and
    /// `retry_delivery` ships it again) instead of waiting forever.
    pub(crate) fn ship_attachments(
        self: &Arc<Self>,
        client: &ClientInner,
        command_id: Option<String>,
        files: Vec<(String, String, Arc<Vec<u8>>)>,
    ) {
        let crate::client::Backend::Local(local) = client.backend() else {
            return;
        };
        if files.is_empty() {
            return;
        }
        let local = local.clone();
        let core = self.clone();
        crate::runtime::shared().spawn(async move {
            let upload = async |upload_id: &str, name: &str, data: &[u8]| {
                if !local.connected() {
                    return Err(ClientError::HostUnavailable("no engine connection".into()));
                }
                local.upload(upload_id, name, data, None).await
            };
            let mut failure = None;
            for (upload_id, name, data) in &files {
                // ponytail: 5 tries over ~8s, then Failed; the user retries.
                let mut wait = std::time::Duration::from_millis(500);
                let mut result = upload(upload_id, name, data).await;
                for _ in 0..4 {
                    if result.is_ok() {
                        break;
                    }
                    tokio::time::sleep(wait).await;
                    wait *= 2;
                    result = upload(upload_id, name, data).await;
                }
                if let Err(err) = result {
                    failure = Some(format!("Couldn't upload {name}: {err}"));
                    break;
                }
            }
            let Some(reason) = failure else { return };
            tracing::warn!(chat = %core.chat_id, %reason, "attachment upload failed");
            if let Some(id) = &command_id {
                let _ = core.write(|doc| {
                    doc.set_command_status(id, SessionCommandStatus::Rejected, Some(&reason))
                });
            }
            core.update_state(|st| st.queue_error = Some(reason));
        });
    }

    pub(crate) fn view_attached(&self) -> bool {
        self.view_attached.load(Ordering::Acquire)
    }

    pub(crate) fn touch(&self) {
        self.touched_ms.store(now_ms(), Ordering::Release);
    }

    pub(crate) fn touched_ms(&self) -> i64 {
        self.touched_ms.load(Ordering::Acquire)
    }
}

fn empty_composer(chat_id: &str) -> ComposerState {
    ComposerState {
        chat_id: chat_id.to_owned(),
        revision: 0,
        title: "New session".into(),
        host: HostInfo {
            device_id: String::new(),
            name: None,
            online: false,
            capabilities: HostCapabilities::default(),
        },
        live: LiveStatus {
            indicator: ChatIndicator::Idle,
            turn_running: false,
            working_since_ms: None,
            streaming: false,
            can_interrupt: false,
        },
        queue: Vec::new(),
        pending_sends: Vec::new(),
        send_state: None,
        delivery_degraded: false,
        room: RoomState::default(),
        transfer_progress: None,
        open_input: None,
        open_secret: None,
        queue_error: None,
        last_submitted_message_id: None,
        context_usage: None,
        transcript_load: TranscriptLoad::Ready,
        background: Vec::new(),
        guest_share: None,
    }
}

fn oldest_state(pending: &[PendingSend]) -> Option<SendState> {
    pending.iter().min_by_key(|p| p.sent_at_ms).map(|oldest| {
        if pending.iter().any(|p| p.state == SendState::Failed) {
            SendState::Failed
        } else {
            oldest.state
        }
    })
}

fn queue_item(item: &QueuedMessage, device_id: &str, pending: &HashSet<String>) -> QueueItem {
    QueueItem {
        id: item.id.clone(),
        text: item.text.clone(),
        visible_text: attachments::queue_visible_text(&item.text, &item.attachments),
        attachments: item.attachments.clone(),
        hold_for_turn_end: item.hold_for_turn_end,
        issued_by: item.issued_by.clone(),
        from_this_device: item.issued_by == device_id,
        issued_at_ms: item.issued_at,
        edited_at_ms: item.edited_at,
        gate: item.delivery_gate.as_ref().map(|gate| match gate {
            QueueDeliveryGate::Editing {
                owner_device_id,
                expires_at_ms,
                ..
            } => QueueGate::Editing {
                owner_device_id: owner_device_id.clone(),
                expires_at_ms: *expires_at_ms,
                mine: owner_device_id == device_id,
            },
            QueueDeliveryGate::ReviewRequired {
                owner_device_id, ..
            } => QueueGate::ReviewRequired {
                owner_device_id: owner_device_id.clone(),
            },
        }),
        action_pending: pending.contains(&item.id),
    }
}

/// The newest unresolved question with at least one question to answer.
fn open_input(entries: &[Arc<Entry>]) -> Option<InputRequest> {
    for entry in entries.iter().rev() {
        for part in entry.message.parts.iter().rev() {
            if let MessagePart::Input {
                request_id,
                questions,
                resolved: false,
                ..
            } = part
                && !questions.is_empty()
            {
                return Some(InputRequest {
                    entry_id: entry.id.clone(),
                    request_id: request_id.clone(),
                    questions: questions.clone(),
                });
            }
        }
    }
    None
}

/// The newest pending secret request on the last assistant entry.
fn open_secret(entries: &[Arc<Entry>]) -> Option<SecretRequest> {
    let entry = entries
        .iter()
        .rev()
        .find(|e| e.message.role == MessageRole::Assistant)?;
    entry.message.parts.iter().rev().find_map(|part| match part {
        MessagePart::Secret {
            request_id,
            label,
            reason,
            url,
            fields,
            host_key,
            status: SecretStatus::Pending,
            ..
        } => Some(SecretRequest {
            entry_id: entry.id.clone(),
            request_id: request_id.clone(),
            label: label.clone(),
            reason: reason.clone(),
            url: url.clone(),
            fields: fields.clone(),
            host_key: host_key.clone(),
        }),
        _ => None,
    })
}

/// Own run/steer commands whose message hasn't landed = pending echoes.
/// Returns whether the echo set/states changed.
fn derive_pending(
    st: &mut CoreState,
    device_id: &str,
    degraded: bool,
    now: i64,
) -> bool {
    struct Attempt {
        text: String,
        kind: PendingKind,
        first_issued: i64,
        live: bool,
        dead: bool,
    }
    let mut order: Vec<String> = Vec::new();
    let mut attempts: HashMap<String, Attempt> = HashMap::new();
    for command in &st.commands {
        if command.issued_by != device_id {
            continue;
        }
        let (message_id, text, kind) = match &command.payload {
            SessionCommandPayload::Run {
                request,
                message_id,
            } => (message_id, &request.prompt, PendingKind::Run),
            SessionCommandPayload::Steer {
                prompt,
                message_id: Some(message_id),
            } => (message_id, prompt, PendingKind::Steer),
            _ => continue,
        };
        if st.tracker.contains_id(message_id) {
            continue;
        }
        let expired = now >= command.effective_expiry();
        let (live, dead) = match command.status {
            SessionCommandStatus::Pending => (!expired, expired),
            SessionCommandStatus::Applied => (true, false),
            SessionCommandStatus::Rejected
            | SessionCommandStatus::Expired
            | SessionCommandStatus::Superseded => (false, true),
            SessionCommandStatus::Cancelled => continue,
        };
        let attempt = attempts.entry(message_id.clone()).or_insert_with(|| {
            order.push(message_id.clone());
            Attempt {
                text: text.clone(),
                kind,
                first_issued: command.issued_at,
                live: false,
                dead: false,
            }
        });
        attempt.live |= live;
        attempt.dead |= dead;
    }
    let mut next = Vec::with_capacity(order.len());
    for message_id in order {
        let attempt = &attempts[&message_id];
        // No path, or no host: this send is saved and goes when one's back, so that
        // doesn't count against it. "Not delivered" is for a path that's up and failing.
        if degraded && attempt.live {
            st.grace_started.insert(message_id.clone(), now);
        }
        let started = st
            .grace_started
            .get(&message_id)
            .copied()
            .unwrap_or(attempt.first_issued);
        let parsed = attachments::parse_user_message(&attempt.text);
        let dead = attempt.dead && !attempt.live;
        let state = send_state(started, degraded, dead, now);
        next.push(PendingSend {
            state,
            message_id,
            text: attempt.text.clone(),
            visible_text: parsed.text,
            images: parsed.images.into_iter().map(|i| i.path).collect(),
            kind: attempt.kind,
            sent_at_ms: attempt.first_issued,
        });
    }
    let live_ids: HashSet<&str> = next.iter().map(|p| p.message_id.as_str()).collect();
    st.grace_started
        .retain(|id, _| live_ids.contains(id.as_str()));
    let changed = next != st.pending;
    if changed {
        // Rebuild echo entries, reusing unchanged Arcs.
        let mut echoes = HashMap::with_capacity(next.len());
        for pending in &next {
            let reuse = st.echoes.get(&pending.message_id).filter(|e| {
                e.echo.as_ref().map(|x| x.state) == Some(pending.state)
                    && matches!(e.message.parts.first(), Some(MessagePart::Text { text, .. }) if *text == pending.text)
            });
            let entry = match reuse {
                Some(entry) => entry.clone(),
                None => {
                    let rev = st.tracker.next_rev();
                    Arc::new(Entry {
                        id: pending.message_id.clone(),
                        rev,
                        message: Arc::new(SessionMessageEntry {
                            id: pending.message_id.clone(),
                            role: MessageRole::User,
                            parts: vec![MessagePart::Text {
                                id: "t0".into(),
                                text: pending.text.clone(),
                            }],
                            created_at: pending.sent_at_ms,
                            device_id: device_id.to_owned(),
                            status: Some(MessageStatus::Complete),
                            continuation_of: None,
                            duration_ms: None,
                        }),
                        echo: Some(LocalEcho {
                            state: pending.state,
                            sent_at_ms: pending.sent_at_ms,
                        }),
                        append: None,
                    })
                }
            };
            echoes.insert(pending.message_id.clone(), entry);
        }
        st.echoes = echoes;
        st.pending = next;
    }
    changed
}


#[derive(Clone, Copy)]
struct LiveFlags {
    working: bool,
    working_since_ms: Option<i64>,
}

fn build_snapshot(
    chat_id: &str,
    st: &CoreState,
    change: Option<transcript::TranscriptChange>,
    live: LiveFlags,
    previous: &SessionSnapshot,
) -> SessionSnapshot {
    let transcript = st.tracker.entries();
    let mut entries: Vec<Arc<Entry>> = Vec::with_capacity(transcript.len() + st.pending.len());
    entries.extend(transcript.iter().cloned());
    let transcript_len = entries.len();
    for pending in &st.pending {
        if let Some(echo) = st.echoes.get(&pending.message_id) {
            entries.push(echo.clone());
        }
    }
    let index: HashMap<String, usize> = entries
        .iter()
        .enumerate()
        .map(|(i, e)| (e.id.clone(), i))
        .collect();
    let streaming = transcript.last().is_some_and(|e| e.is_streaming());
    let mut snapshot = SessionSnapshot {
        chat_id: chat_id.to_owned(),
        revision: st.transcript_revision,
        entries,
        transcript_len,
        streaming,
        working: live.working,
        working_since_ms: live.working_since_ms,
        pending: st.pending.clone(),
        context_usage: st.context_usage,
        hydrated: st.hydrated,
        earlier: st.earlier,
        delta: SnapshotDelta::default(),
        index: Arc::new(index),
    };
    snapshot.delta = match change {
        Some(change) if change.reset => SnapshotDelta {
            reset: true,
            changed: snapshot.entries.iter().map(|e| e.id.clone()).collect(),
            removed: Vec::new(),
        },
        _ => snapshot.changes_since(previous),
    };
    snapshot
}

/// Stops a [`SessionHandle::watch`] when dropped.
#[derive(Debug)]
pub struct SnapshotWatch {
    cancel: tokio_util::sync::CancellationToken,
}

impl Drop for SnapshotWatch {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// One open chat. Cheap to clone; all clones share the session.
#[derive(Clone)]
pub struct SessionHandle {
    pub(crate) core: Arc<SessionCore>,
}

impl std::fmt::Debug for SessionHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionHandle")
            .field("chat_id", &self.core.chat_id)
            .finish()
    }
}

impl SessionHandle {
    pub fn chat_id(&self) -> &str {
        &self.core.chat_id
    }

    /// The current transcript (O(1): an `Arc` clone).
    pub fn snapshot(&self) -> Arc<SessionSnapshot> {
        self.core.snapshot()
    }

    /// Transcript subscription for Rust consumers (the layout engine). The
    /// watch coalesces: after `changed()`, diff with
    /// [`SessionSnapshot::changes_since`] against the last snapshot you
    /// processed rather than trusting `delta` alone.
    pub fn subscribe(&self) -> watch::Receiver<Arc<SessionSnapshot>> {
        self.core.subscribe()
    }

    /// Callback-style subscription: `f` gets the current snapshot at once,
    /// then every newer one (coalesced — diff with
    /// [`SessionSnapshot::changes_since`]). Runs on a client runtime thread;
    /// dropping the returned guard stops it.
    pub fn watch(&self, f: impl Fn(Arc<SessionSnapshot>) + Send + Sync + 'static) -> SnapshotWatch {
        let mut rx = self.subscribe();
        let cancel = tokio_util::sync::CancellationToken::new();
        let token = cancel.clone();
        crate::runtime::shared().spawn(async move {
            let first = rx.borrow_and_update().clone();
            f(first);
            loop {
                tokio::select! {
                    _ = token.cancelled() => return,
                    changed = rx.changed() => if changed.is_err() { return },
                }
                let next = rx.borrow_and_update().clone();
                f(next);
            }
        });
        SnapshotWatch { cancel }
    }

    pub fn composer(&self) -> Arc<ComposerState> {
        self.core.composer()
    }

    /// The transcript's view nears the top: load the page before it, when the
    /// snapshot says there's one (`earlier`). Nothing while one is coming.
    pub fn load_earlier(&self) {
        self.core.load_earlier();
    }

    /// Tell the client whether a transcript view is on screen (marks seen on
    /// attach).
    pub fn set_view_attached(&self, attached: bool) {
        let was = self.core.view_attached.swap(attached, Ordering::AcqRel);
        self.core.touch();
        if attached && !was {
            self.core.attached_at_ms.store(now_ms(), Ordering::Release);
        }
        if attached != was
            && let Ok(client) = self.core.client()
        {
            self.core.recompute_composer(&client);
        }
        if attached != was {
            self.follow_guest_share(attached);
        }
        if attached && !was {
            self.mark_seen();
        }
    }

    pub fn mark_seen(&self) {
        if let Ok(client) = self.core.client() {
            client.mark_seen(&self.core.chat_id);
        }
    }

    /// Send a message: a new turn when idle; while the agent works, park it
    /// on the shared queue (or steer, per `busy`). Attachments ride
    /// `pending://` refs; their bytes upload behind the send
    /// (`ship_attachments`).
    pub fn send(&self, request: SendRequest) -> Result<SendOutcome> {
        let client = self.core.client()?;
        let chat = client
            .workspace
            .chat(&self.core.chat_id)
            .ok_or_else(|| ClientError::NotFound(self.core.chat_id.clone()))?;
        if request.text.trim().is_empty() && request.attachments.is_empty() {
            return Err(ClientError::InvalidArgument("empty message".into()));
        }
        let composer = self.composer();
        // A turn is running, or a Run of ours is about to start one on a
        // reachable host (don't double-start in that ~RTT window).
        let starting = composer
            .pending_sends
            .iter()
            .any(|p| p.kind == PendingKind::Run && p.state == SendState::Sending);
        let busy = composer.live.turn_running || starting;
        let caps = &composer.host.capabilities;
        if !request.attachments.is_empty()
            && !composer.host.capabilities.queued_attachments
            && !client.is_demo()
        {
            return Err(ClientError::Unsupported(
                "the host is too old for image attachments — update Commutator on it".into(),
            ));
        }
        let refs = client.stage_attachments(&chat.device_id, &request.attachments)?;
        let files = client.staged_bytes(&chat.device_id, &refs)?;
        let prompt_text = request.text.trim_end().to_owned();
        let device_id = client.config.device_id.clone();

        // Steering is a Steer command, never a queue row: the host no longer
        // steers rows on its own, and the row's only other exit on mobile was
        // an interrupting Send now, which killed the live turn (and a Codex
        // app-server's subagents with it).
        let steer = busy
            && request.busy == BusyPolicy::Steer
            && caps.mid_turn_steering == Some(true)
            && refs.is_empty();
        let outcome = if !steer
            && busy
            && caps.message_queue
            && (refs.is_empty() || caps.queue_attachments)
        {
            let text = if refs.is_empty() || caps.clean_attachment_text {
                if prompt_text.is_empty() {
                    attachments::ATTACHMENT_ONLY_TEXT.to_owned()
                } else {
                    prompt_text.clone()
                }
            } else {
                attachments::with_attachments(&prompt_text, &refs)
            };
            let id = self.enqueue_inner(
                &device_id,
                &text,
                refs.clone(),
                request.busy == BusyPolicy::Queue,
            )?;
            self.core.ship_attachments(&client, None, files);
            SendOutcome::Queued { queue_id: id }
        } else {
            let content = attachments::with_attachments(&prompt_text, &refs);
            let message_id = crate::new_id();
            if busy {
                self.core.queue_command(
                    &device_id,
                    SessionCommandPayload::Steer {
                        prompt: content,
                        message_id: Some(message_id.clone()),
                    },
                )?;
                SendOutcome::Steered { message_id }
            } else {
                let config = chat.config.as_ref();
                let request = RunRequest {
                    prompt: content,
                    harness: config.map(|c| c.harness),
                    model: config.and_then(|c| c.model.clone()),
                    reasoning: config.and_then(|c| c.reasoning),
                    model_options: config.map(|c| c.model_options.clone()).unwrap_or_default(),
                    cwd: chat.cwd.clone().unwrap_or_else(|| "~".into()),
                    sandbox: config.map_or(SandboxLevel::WorkspaceWrite, |c| c.sandbox),
                    auto_approve: false,
                    access: config.map(|c| c.access).unwrap_or_default(),
                    plan: config.is_some_and(|c| c.plan),
                    code_mode: false,
                    commutator_mcp_only: false,
                    resume: None,
                    attachments: refs.clone(),
                    worktree: request.worktree.clone(),
                    mcp: None,
                    env: Default::default(),
                    extra_mcp: Vec::new(),
                };
                let command_id = self.core.queue_command(
                    &device_id,
                    SessionCommandPayload::Run {
                        request,
                        message_id: message_id.clone(),
                    },
                )?;
                self.core.ship_attachments(&client, Some(command_id), files);
                SendOutcome::Started { message_id }
            }
        };
        if let SendOutcome::Started { message_id } | SendOutcome::Steered { message_id } = &outcome
        {
            let id = message_id.clone();
            self.core.update_state(|st| st.last_submitted = Some(id));
        }
        client.after_command(&self.core);
        Ok(outcome)
    }

    /// Stop the live turn.
    pub fn interrupt(&self) -> Result<()> {
        let client = self.core.client()?;
        self.core.queue_command(
            &client.config.device_id,
            SessionCommandPayload::Interrupt {},
        )?;
        client.after_command(&self.core);
        Ok(())
    }

    /// Answer the open question panel.
    pub fn respond_input(&self, request_id: &str, answers: Vec<UserInputAnswer>) -> Result<()> {
        let client = self.core.client()?;
        self.core.queue_command(
            &client.config.device_id,
            SessionCommandPayload::RespondInput {
                request_id: request_id.to_owned(),
                answers,
            },
        )?;
        client.after_command(&self.core);
        Ok(())
    }

    /// Answer the open secret request: `Some` seals the values to the chat's
    /// host (only it can open them), `None` declines. Fails, sending nothing,
    /// when `request_id` isn't the open request.
    pub fn answer_secret(
        &self,
        request_id: &str,
        values: Option<BTreeMap<String, String>>,
    ) -> Result<()> {
        let open = self
            .core
            .composer()
            .open_secret
            .clone()
            .filter(|s| s.request_id == request_id)
            .ok_or_else(|| ClientError::NotFound(format!("secret request {request_id}")))?;
        let sealed = match values {
            Some(values) => Some(
                commutator_rpc::secret_box::seal(
                    &open.host_key,
                    &self.core.chat_id,
                    &open.request_id,
                    &values,
                )
                .map_err(|err| ClientError::Internal(err.to_string()))?,
            ),
            None => None,
        };
        let client = self.core.client()?;
        self.core.queue_command(
            &client.config.device_id,
            SessionCommandPayload::AnswerSecret {
                request_id: open.request_id,
                sealed,
            },
        )?;
        client.after_command(&self.core);
        Ok(())
    }

    /// The command ledger as JSON, for tests that check what left the device.
    #[doc(hidden)]
    pub fn command_ledger_json(&self) -> String {
        let commands = self.core.doc().read_commands().unwrap_or_default();
        serde_json::to_string(&commands).unwrap_or_default()
    }

    fn enqueue_inner(
        &self,
        device_id: &str,
        text: &str,
        attachments: Vec<String>,
        hold_for_turn_end: bool,
    ) -> Result<String> {
        let mut item = QueuedMessage::new(crate::new_id(), text, device_id);
        item.attachments = attachments;
        item.hold_for_turn_end = hold_for_turn_end;
        item.issued_at = now_ms();
        let id = item.id.clone();
        self.core.write(|doc| doc.push_queued(&item))?;
        Ok(id)
    }

    /// Park a message on the shared queue directly.
    pub fn enqueue(
        &self,
        text: &str,
        attachments: Vec<String>,
        hold_for_turn_end: bool,
    ) -> Result<String> {
        let client = self.core.client()?;
        if text.trim().is_empty() {
            return Err(ClientError::InvalidArgument("empty message".into()));
        }
        let id = self.enqueue_inner(
            &client.config.device_id,
            text,
            attachments,
            hold_for_turn_end,
        )?;
        client.after_command(&self.core);
        Ok(id)
    }

    /// Move a queue row to `to` (clamped). Rows under a delivery gate or with
    /// an action in flight don't move.
    pub fn move_queued(&self, id: &str, to: usize) -> Result<bool> {
        {
            let st = lock(&self.core.state);
            let row = st.queue.iter().find(|q| q.id == id);
            if row.is_none_or(|r| r.delivery_gate.is_some())
                || st.queue_actions_pending.contains(id)
            {
                return Ok(false);
            }
        }
        let moved = self.core.write(|doc| doc.move_queued(id, to))?;
        if moved && let Ok(client) = self.core.client() {
            client.after_command(&self.core);
        }
        Ok(moved)
    }

    /// Nudge a row one slot up (`-1`) or down (`+1`).
    pub fn move_queued_by(&self, id: &str, delta: i32) -> Result<bool> {
        let (from, count) = {
            let st = lock(&self.core.state);
            (st.queue.iter().position(|q| q.id == id), st.queue.len())
        };
        let Some(from) = from else { return Ok(false) };
        let to = from as i64 + delta as i64;
        if to < 0 || to >= count as i64 {
            return Ok(false);
        }
        self.move_queued(id, to as usize)
    }

    async fn queue_rpc(
        &self,
        method: &'static str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value> {
        let client = self.core.client()?;
        let host = self.composer().host.device_id.clone();
        if host.is_empty() {
            return Err(ClientError::HostUnavailable("no host".into()));
        }
        client.host_rpc(&host, method, params).await
    }

    pub async fn begin_queued_edit(&self, id: &str, instance_id: &str) -> QueueEditStart {
        let composer = self.composer();
        if !composer.host.capabilities.queue_edit_lease
            || !composer
                .queue
                .iter()
                .any(|q| q.id == id && !q.action_pending)
        {
            return QueueEditStart::Unavailable;
        }
        let Ok(client) = self.core.client() else {
            return QueueEditStart::Unavailable;
        };
        let reply = self
            .queue_rpc(
                commutator_rpc::methods::BEGIN_QUEUED_MESSAGE_EDIT,
                serde_json::json!({
                    "chatId": self.core.chat_id,
                    "id": id,
                    "editorDeviceId": client.config.device_id,
                    "editorInstanceId": instance_id,
                }),
            )
            .await;
        match reply {
            Ok(value) => match value.get("outcome").and_then(|o| o.as_str()) {
                Some("acquired") => {
                    let field = |k: &str| value.get(k).and_then(|v| v.as_str()).map(str::to_owned);
                    match (
                        field("leaseId"),
                        field("baseTextHash"),
                        value.get("expiresAtMs").and_then(|v| v.as_i64()),
                    ) {
                        (Some(lease_id), Some(base_text_hash), Some(expires_at_ms)) => {
                            QueueEditStart::Acquired(QueueEditLease {
                                row_id: id.to_owned(),
                                lease_id,
                                text: field("text").unwrap_or_default(),
                                base_text_hash,
                                expires_at_ms,
                            })
                        }
                        _ => QueueEditStart::Unavailable,
                    }
                }
                Some("locked") => QueueEditStart::Locked,
                _ => QueueEditStart::Missing,
            },
            Err(_) => QueueEditStart::Unavailable,
        }
    }

    pub async fn renew_queued_edit(&self, lease: &QueueEditLease) -> bool {
        self.queue_rpc(
            commutator_rpc::methods::RENEW_QUEUED_MESSAGE_EDIT,
            serde_json::json!({
                "chatId": self.core.chat_id,
                "id": lease.row_id,
                "leaseId": lease.lease_id,
            }),
        )
        .await
        .is_ok_and(|v| v.get("outcome").and_then(|o| o.as_str()) == Some("renewed"))
    }

    pub async fn finish_queued_edit(
        &self,
        lease: &QueueEditLease,
        action: QueueEditAction,
        text: Option<String>,
    ) -> QueueEditFinish {
        let mut params = serde_json::json!({
            "chatId": self.core.chat_id,
            "id": lease.row_id,
            "leaseId": lease.lease_id,
            "action": action.wire(),
            "expectedTextHash": lease.base_text_hash,
        });
        if let Some(text) = text {
            params["text"] = serde_json::Value::String(text);
        }
        match self
            .queue_rpc(commutator_rpc::methods::FINISH_QUEUED_MESSAGE_EDIT, params)
            .await
        {
            Ok(value) => match value.get("outcome").and_then(|o| o.as_str()) {
                Some("committed" | "cancelled" | "discarded" | "released") => {
                    QueueEditFinish::Finished
                }
                Some("conflict") => QueueEditFinish::Conflict,
                Some("missing") => QueueEditFinish::Missing,
                _ => QueueEditFinish::Lost,
            },
            Err(_) => QueueEditFinish::Unavailable,
        }
    }

    async fn queue_action(&self, id: &str, action: QueueAction) -> Result<bool> {
        let send_now = action != QueueAction::Remove;
        {
            let mut st = lock(&self.core.state);
            let Some(row) = st.queue.iter().find(|q| q.id == id) else {
                return Ok(false);
            };
            if st.queue_actions_pending.contains(id) || (send_now && row.delivery_gate.is_some()) {
                return Ok(false);
            }
            st.queue_actions_pending.insert(id.to_owned());
            st.queue_error = None;
        }
        if let Ok(client) = self.core.client() {
            self.core.recompute_composer(&client);
        }
        let method = match action {
            QueueAction::SendNow => commutator_rpc::methods::SEND_QUEUED_MESSAGE_NOW,
            QueueAction::Steer => commutator_rpc::methods::STEER_QUEUED_MESSAGE_NOW,
            QueueAction::Remove => commutator_rpc::methods::REMOVE_QUEUED_MESSAGE,
        };
        let result = self
            .queue_rpc(
                method,
                serde_json::json!({ "chatId": self.core.chat_id, "id": id }),
            )
            .await;
        let label = if send_now { "send now" } else { "remove" };
        let key = if send_now { "sent" } else { "removed" };
        let outcome = match result {
            Ok(value) if value.get(key).and_then(|v| v.as_bool()) == Some(true) => {
                if !send_now {
                    // Apply only a confirmed removal; sends leave it to sync.
                    let _ = self.core.write(|doc| doc.remove_queued(id));
                }
                Ok(true)
            }
            Ok(_) => Err(
                "The host did not confirm the action. The message may have already left the queue."
                    .to_owned(),
            ),
            Err(err) => Err(format!(
                "Couldn't complete {label}. Check the connection to the chat host and the queue before retrying. ({err})"
            )),
        };
        let id = id.to_owned();
        match outcome {
            Ok(done) => {
                self.core.update_state(|st| {
                    st.queue_actions_pending.remove(&id);
                });
                Ok(done)
            }
            Err(message) => {
                self.core.update_state(|st| {
                    st.queue_actions_pending.remove(&id);
                    st.queue_error = Some(message.clone());
                });
                Err(ClientError::HostUnavailable(message))
            }
        }
    }

    /// Follow the chat's guest link while it is on screen (`WatchGuestShare`):
    /// the tray above the composer. A host without guest links refuses the
    /// watch and the tray stays away.
    fn follow_guest_share(&self, on: bool) {
        let token = self.core.tasks.child_token();
        if let Some(old) = std::mem::replace(&mut *lock(&self.core.guest_watch), on.then(|| token.clone())) {
            old.cancel();
        }
        if !on {
            self.core.update_state(|st| st.guest_share = None);
            return;
        }
        let core = Arc::downgrade(&self.core);
        crate::runtime::shared().spawn(async move {
            loop {
                let Some(stream) = (|| {
                    let core = core.upgrade()?;
                    let client = core.client().ok()?;
                    let host = core.composer().host.device_id.clone();
                    let params = serde_json::json!({ "chatId": core.chat_id });
                    Some(async move { client.host_subscribe(&host, commutator_rpc::methods::WATCH_GUEST_SHARE, params).await })
                })() else {
                    return;
                };
                let stream = tokio::select! {
                    _ = token.cancelled() => return,
                    stream = stream => stream,
                };
                if let Ok(mut stream) = stream {
                    loop {
                        let item = tokio::select! {
                            _ = token.cancelled() => return,
                            item = stream.recv() => item,
                        };
                        let Some(item) = item else { break };
                        // `{"share": view}`, `null` once the link is gone.
                        let share = serde_json::from_value::<Option<GuestShare>>(item["share"].clone()).ok().flatten();
                        let Some(core) = core.upgrade() else { return };
                        core.update_state(|st| st.guest_share = share);
                    }
                }
                // ponytail: retry every 5s while on screen, refused or dropped alike.
                tokio::select! {
                    _ = token.cancelled() => return,
                    _ = tokio::time::sleep(std::time::Duration::from_secs(5)) => {}
                }
            }
        });
    }

    /// Open a guest link for this chat (its host's Labs must allow it): one
    /// browser, 24 hours; each new link is for one more person. Returns the link.
    pub async fn share_with_guest(&self) -> Result<GuestLink> {
        let reply = self
            .queue_rpc(
                commutator_rpc::methods::SHARE_CHAT_WITH_GUEST,
                serde_json::json!({ "chatId": self.core.chat_id }),
            )
            .await?;
        serde_json::from_value(reply).map_err(|err| ClientError::HostUnavailable(err.to_string()))
    }

    /// End this chat's guest link.
    pub async fn stop_guest_share(&self) -> Result<()> {
        self.queue_rpc(
            commutator_rpc::methods::STOP_GUEST_SHARE,
            serde_json::json!({ "chatId": self.core.chat_id }),
        )
        .await
        .map(drop)
    }

    /// End one person's link ([`GuestShare::guests`]); the share ends with its last.
    pub async fn remove_guest(&self, guest_id: &str) -> Result<()> {
        self.queue_rpc(
            commutator_rpc::methods::REMOVE_GUEST,
            serde_json::json!({ "chatId": self.core.chat_id, "guestId": guest_id }),
        )
        .await
        .map(drop)
    }

    /// Send one of the guest's waiting messages to the agent (as a queued
    /// message), or dismiss it.
    pub async fn resolve_guest_request(&self, id: &str, send: bool) -> Result<()> {
        self.queue_rpc(
            commutator_rpc::methods::RESOLVE_GUEST_REQUEST,
            serde_json::json!({ "chatId": self.core.chat_id, "id": id, "send": send }),
        )
        .await
        .map(drop)
    }

    /// Send the guest's messages as they come, without asking.
    pub async fn set_guest_auto_send(&self, on: bool) -> Result<()> {
        self.queue_rpc(
            commutator_rpc::methods::SET_GUEST_AUTO_SEND,
            serde_json::json!({ "chatId": self.core.chat_id, "on": on }),
        )
        .await
        .map(drop)
    }

    /// Ask the host to stop one of [`ComposerState::background`]. `false`
    /// when it isn't listed any more (it ended meanwhile); it leaves the list
    /// when the agent reports it gone, not on this call.
    pub async fn stop_background_task(&self, task_id: &str) -> Result<bool> {
        let reply = self
            .queue_rpc(
                commutator_rpc::methods::STOP_BACKGROUND_TASK,
                serde_json::json!({ "chatId": self.core.chat_id, "taskId": task_id }),
            )
            .await?;
        Ok(reply.get("stopping").and_then(|v| v.as_bool()) == Some(true))
    }

    /// The tail of one background process's output; `None` once it isn't
    /// listed.
    pub async fn background_task_output(
        &self,
        task_id: &str,
    ) -> Result<Option<commutator_proto::BackgroundTaskOutput>> {
        let reply = self
            .queue_rpc(
                commutator_rpc::methods::READ_BACKGROUND_TASK_OUTPUT,
                serde_json::json!({ "chatId": self.core.chat_id, "taskId": task_id }),
            )
            .await?;
        serde_json::from_value(reply).map_err(|err| ClientError::HostUnavailable(err.to_string()))
    }

    /// Deliver a queued row now (interrupting the live turn if needed).
    pub async fn send_queued_now(&self, id: &str) -> Result<bool> {
        self.queue_action(id, QueueAction::SendNow).await
    }

    /// Deliver a queued row without interrupting: steered into a live turn
    /// that reads mid-turn, else sent next at the turn boundary.
    pub async fn steer_queued_now(&self, id: &str) -> Result<bool> {
        self.queue_action(id, QueueAction::Steer).await
    }

    /// A row's primary action, as the desktop resolves it: text never
    /// interrupts the turn (steer / send next); only attachments, which need
    /// a fresh request, send now.
    pub async fn deliver_queued_now(&self, id: &str) -> Result<bool> {
        let has_attachments = lock(&self.core.state)
            .queue
            .iter()
            .any(|q| q.id == id && !q.attachments.is_empty());
        if has_attachments {
            self.send_queued_now(id).await
        } else {
            self.steer_queued_now(id).await
        }
    }

    /// Remove a queued row (applied locally only after the host acks).
    pub async fn remove_queued(&self, id: &str) -> Result<bool> {
        self.queue_action(id, QueueAction::Remove).await
    }

    pub fn clear_queue_error(&self) {
        self.core.update_state(|st| st.queue_error = None);
    }

    /// "Not delivered — tap to retry": restart grace clocks, re-issue dead
    /// attempts (fresh command id, same message id — the host dedupes the
    /// user entry by message id).
    pub fn retry_delivery(&self) -> Result<()> {
        let client = self.core.client()?;
        let now = now_ms();
        let device_id = client.config.device_id.clone();
        let (commands, pending_ids) = {
            let mut st = lock(&self.core.state);
            let ids: Vec<String> = st.pending.iter().map(|p| p.message_id.clone()).collect();
            for id in &ids {
                st.grace_started.insert(id.clone(), now);
            }
            (st.commands.clone(), ids)
        };
        let landed = |id: &str| !pending_ids.iter().any(|p| p == id);
        let mut latest_dead: HashMap<String, SessionCommandEntry> = HashMap::new();
        let mut live: HashSet<String> = HashSet::new();
        for command in &commands {
            if command.issued_by != device_id {
                continue;
            }
            let message_id = match &command.payload {
                SessionCommandPayload::Run { message_id, .. } => message_id.clone(),
                SessionCommandPayload::Steer {
                    message_id: Some(message_id),
                    ..
                } => message_id.clone(),
                _ => continue,
            };
            if landed(&message_id) {
                continue;
            }
            let expired = now >= command.effective_expiry();
            match command.status {
                SessionCommandStatus::Pending if !expired => {
                    live.insert(message_id);
                }
                SessionCommandStatus::Applied => {
                    live.insert(message_id);
                }
                SessionCommandStatus::Rejected
                | SessionCommandStatus::Expired
                | SessionCommandStatus::Pending => {
                    let newer = latest_dead
                        .get(&message_id)
                        .is_none_or(|existing| existing.issued_at < command.issued_at);
                    if newer {
                        latest_dead.insert(message_id, command.clone());
                    }
                }
                _ => {}
            }
        }
        let host = client
            .workspace
            .chat(&self.core.chat_id)
            .map(|chat| chat.device_id)
            .unwrap_or_default();
        let mut gone = None;
        for (message_id, attempt) in latest_dead {
            if live.contains(&message_id) {
                continue;
            }
            // Its `pending://` bytes go up again; evicted ones can't.
            let refs = match &attempt.payload {
                SessionCommandPayload::Run { request, .. } => request.attachments.clone(),
                _ => Vec::new(),
            };
            let files = match client.staged_bytes(&host, &refs) {
                Ok(files) => files,
                Err(err) => {
                    gone = Some(err);
                    continue;
                }
            };
            tracing::info!(chat = %self.core.chat_id, old = %attempt.id, "retry re-issues a dead send attempt");
            let command_id = self
                .core
                .queue_command(&device_id, attempt.payload.clone())?;
            self.core.ship_attachments(&client, Some(command_id), files);
        }
        self.core.update_state(|st| st.queue_error = None);
        self.core.refresh();
        client.after_command(&self.core);
        gone.map_or(Ok(()), Err)
    }
}
