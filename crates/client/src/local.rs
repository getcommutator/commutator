//! The client against one engine, as its JSON-RPC client: on this machine
//! over its IPC (`ws://127.0.0.1:{port}`, the bearer from
//! `{data_dir}/ipc-token`), or on another of the account's machines through
//! the Commutator server's relay ([`EngineLink`]). Same logic either way.
//!
//! Shaped like the demo host: the registry is a local-only replica and every
//! open chat a local [`SessionDoc`], so the same session pipeline (snapshot,
//! composer, pending echoes) runs unchanged. The engine is the host:
//!
//! - registry: `WatchChats` / `WatchDevices` / `WatchSpaces` / `WatchSessions`
//!   (the whole lists once, then the rows that change) folded into the replica;
//!   the engine's device beats presence while the socket is up;
//! - transcript: `WatchDocMessages` frames ([`Transcript`]: the newest entries
//!   first when a chat opens, only what changed after a reconnect), then
//!   written into the chat's doc; the queue mirrors `WatchQueue`;
//! - writes: commands the session writes into its doc go out as `QueueCommand`,
//!   queue rows as `QueueMessage`, a new chat as `Mutate createChat` — through
//!   one ordered outbox, so a chat exists before its first message; every other
//!   host call (`ListHarnesses`, queue leases, …) is forwarded as is.
//!
//! A local engine is read through JSON watches, not doc sync — the engine serves no Loro updates over IPC.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use serde::Deserialize as _;
use serde_json::{Value, json};
use tokio::sync::{Notify, mpsc, watch};
use tokio_util::sync::CancellationToken;
use commutator_doc::transcript_delta::{
    TranscriptFrame, TranscriptUpdate, apply_transcript_frame, entry_sum_of, order_sum,
};
use commutator_doc::{QueuedMessage, SessionCommandStatus, SessionDoc, SessionMessageEntry};
use commutator_proto::{Chat, Device, Session, SidebarPinChange, SidebarPreferencesState, Space};
use commutator_rpc::{LinkCache, ListWatch, RpcClient, RpcError, methods};

use crate::client::ClientInner;
use crate::connectivity::SyncPhase;
use crate::error::{ClientError, Result};
use crate::session::SessionCore;
use crate::{lock, now_ms};

const RETRY_BASE: Duration = Duration::from_millis(250);
const RETRY_CAP: Duration = Duration::from_secs(5);
/// Presence beat for the engine's device while its socket is up (fresh is 45 s).
const PRESENCE_BEAT: Duration = Duration::from_secs(10);
/// How long a (re)connect waits for a direct link before taking the relay.
const DIRECT_PAIR_WAIT: Duration = Duration::from_secs(3);
/// On the relay, how often to try moving onto a direct link (pairing in
/// between, so a phone's radio isn't kept busy by it).
const DIRECT_RETRY: Duration = Duration::from_secs(30);
/// After moving onto a direct link, how long the relay's in-flight calls get.
const RELAY_RETIRE: Duration = Duration::from_secs(10);
/// How long the engine gets to answer on a connection that may have died while
/// the app was away or the network changed; its silence alone takes 20-45 s.
// ponytail: a huge reply still arriving on a slow network can outlast this and
// costs a redial; count received bytes as an answer if that shows.
const ANSWER_WITHIN: Duration = Duration::from_secs(5);

/// One write for the engine, in the order the client made it.
struct Out {
    method: &'static str,
    params: Value,
    /// A doc command to mark rejected when the engine refuses it.
    command: Option<(String, String)>,
}

/// How the client reaches its engine.
pub(crate) enum EngineLink {
    /// The engine on this machine: its IPC port and data dir (`ipc-token`).
    Ipc { port: u16, data_dir: PathBuf },
    /// An engine on another machine, through the server relay (`device_id`'s
    /// device room).
    Relay {
        links: Arc<LinkCache>,
        device_id: String,
    },
}

impl EngineLink {
    async fn dial(&self) -> std::result::Result<Arc<RpcClient>, RpcError> {
        match self {
            EngineLink::Ipc { port, data_dir } => commutator_rpc::connect_ipc(*port, Some(data_dir))
                .await
                .map(Arc::new),
            EngineLink::Relay { links, device_id } => links.client(device_id).await,
        }
    }

    /// The connection `dial` gave closed: dial afresh next time.
    fn closed(&self) {
        if let EngineLink::Relay { links, device_id } = self {
            links.invalidate(device_id);
        }
    }

    /// Failed dials no longer hold back the next one (up to a minute): they
    /// were on another network, or before the app went away.
    fn forgive(&self) {
        if let EngineLink::Relay { links, device_id } = self {
            links.reset_cooldown(device_id);
        }
    }
}

impl std::fmt::Display for EngineLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EngineLink::Ipc { port, .. } => write!(f, "local engine on 127.0.0.1:{port}"),
            EngineLink::Relay { device_id, .. } => write!(f, "engine {device_id} (relay)"),
        }
    }
}

pub(crate) struct LocalHost {
    client: Weak<ClientInner>,
    link: EngineLink,
    rpc: watch::Sender<Option<Arc<RpcClient>>>,
    device_id: Mutex<Option<String>>,
    outbox: mpsc::UnboundedSender<Out>,
    outbox_rx: Mutex<Option<mpsc::UnboundedReceiver<Out>>>,
    /// Doc commands / queue rows already handed to the outbox.
    forwarded: Mutex<HashSet<String>>,
    /// Per chat: the queue row ids the engine last reported.
    engine_queue: Mutex<HashMap<String, HashSet<String>>>,
    /// Chat ids the engine last listed (only those are pruned when gone).
    engine_chats: Mutex<HashSet<String>>,
    /// Pin writes the engine hasn't answered yet, and its newest pin list
    /// held back meanwhile so it can't undo the optimistic replica.
    pins: Mutex<EnginePins>,
    /// The last direct link didn't pair in time: reconnect over the relay at
    /// once and move later, instead of waiting each time.
    direct_slow: AtomicBool,
    /// The host doesn't serve RPC over direct links (an older engine).
    direct_refused: AtomicBool,
    /// [`Self::recheck`]'s call to the connect loop.
    recheck: Notify,
    /// A recheck is under way: the connection may be dead.
    checking: AtomicBool,
    /// The engine has listed its chats on the current connection.
    listed: AtomicBool,
    cancel: CancellationToken,
}

#[derive(Default)]
struct EnginePins {
    in_flight: usize,
    latest: Option<SidebarPreferencesState>,
}

/// Default unary deadline; long ones below.
const CALL_TIMEOUT: Duration = Duration::from_secs(30);
/// Raw bytes per UploadChunk slice (≈680k base64 chars: under a 1 MiB
/// WebSocket message with headroom; a multiple of 3 so slices encode alone).
const UPLOAD_SLICE_BYTES: usize = 510_000;

/// Make the replica's pins the engine's list (`target`, in order). A pin
/// whose chat the replica doesn't have yet is left for the next frame.
fn mirror_pins(
    doc: &mut commutator_doc::RegistryDoc,
    target: &[String],
) -> std::result::Result<(), commutator_doc::DocError> {
    doc.initialize_sidebar_pins();
    let current = doc.sidebar_preferences().unwrap_or_default().pinned_session_ids;
    if current == target {
        return Ok(());
    }
    for id in current.iter().filter(|id| !target.contains(id)) {
        doc.change_sidebar_pin(&SidebarPinChange::Unpin { session_id: id.clone() })?;
    }
    let mut after = None;
    for id in target {
        let pin = SidebarPinChange::Pin { session_id: id.clone(), after: after.clone(), before: None };
        match doc.change_sidebar_pin(&pin) {
            Ok(()) => after = Some(id.clone()),
            Err(commutator_doc::DocError::Schema(_)) => {}
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

fn deadline(method: &str) -> Duration {
    match method {
        methods::CREATE_WORKTREE => Duration::from_secs(120),
        methods::LIST_MODELS => Duration::from_secs(100),
        methods::UPLOAD_COMMIT => Duration::from_secs(150),
        _ => CALL_TIMEOUT,
    }
}

fn rpc_err(method: &str, err: RpcError) -> ClientError {
    match err {
        RpcError::UnknownMethod(m) => ClientError::Unsupported(format!("{m} on the engine")),
        RpcError::BadParams(m) | RpcError::Failed(m) | RpcError::Capability(m) => {
            ClientError::HostError(format!("{method}: {m}"))
        }
        RpcError::Transport(m) => ClientError::HostUnavailable(format!("engine: {m}")),
        RpcError::Closed => ClientError::HostUnavailable("engine: connection closed".into()),
    }
}

impl LocalHost {
    pub(crate) fn new(client: &Arc<ClientInner>, link: EngineLink) -> Arc<Self> {
        let (outbox, outbox_rx) = mpsc::unbounded_channel();
        Arc::new(Self {
            client: Arc::downgrade(client),
            link,
            rpc: watch::Sender::new(None),
            device_id: Mutex::new(None),
            outbox,
            outbox_rx: Mutex::new(Some(outbox_rx)),
            forwarded: Mutex::new(HashSet::new()),
            engine_queue: Mutex::new(HashMap::new()),
            // Chats a cached replica brought along count as the engine's:
            // its first listing then drops the ones it no longer has.
            engine_chats: Mutex::new(
                client.workspace.state().0.chats.iter().map(|c| c.id.clone()).collect(),
            ),
            pins: Mutex::new(EnginePins::default()),
            direct_slow: AtomicBool::new(false),
            direct_refused: AtomicBool::new(false),
            recheck: Notify::new(),
            checking: AtomicBool::new(false),
            listed: AtomicBool::new(false),
            cancel: client.cancel.child_token(),
        })
    }

    pub(crate) fn start(self: &Arc<Self>) {
        let rt = crate::runtime::shared();
        rt.spawn(self.clone().connect_loop());
        if let Some(rx) = lock(&self.outbox_rx).take() {
            rt.spawn(self.clone().drain_outbox(rx));
        }
        for method in [
            methods::WATCH_DEVICES,
            methods::WATCH_SPACES,
            methods::WATCH_CHATS,
            methods::WATCH_SESSIONS,
            methods::WATCH_SIDEBAR_PREFERENCES,
        ] {
            let host = Arc::downgrade(self);
            let mut list = ListWatch::new(method);
            let params = list.params(json!({}));
            self.spawn_watch(self.cancel.clone(), method, move || params.clone(), Arc::default(), move |item| {
                if let Some(host) = host.upgrade() {
                    host.registry_frame(method, list.take(item));
                }
                true
            });
        }
        self.watch_phone_widgets();
    }

    /// The host's phone widgets into [`crate::Client::phone_widgets_json`].
    /// Checked, unlike `spawn_watch`: an engine without the method answers
    /// once per connection instead of every retry.
    fn watch_phone_widgets(self: &Arc<Self>) {
        let host = Arc::downgrade(self);
        let mut connected = self.rpc.subscribe();
        let cancel = self.cancel.clone();
        crate::runtime::shared().spawn(async move {
            loop {
                let rpc = connected.borrow_and_update().clone();
                let next_connection = match rpc {
                    None => true,
                    Some(rpc) => match rpc.subscribe_checked(methods::WATCH_PHONE_WIDGETS, json!({})).await {
                        Ok(mut stream) => {
                            while let Some(item) = tokio::select! {
                                _ = cancel.cancelled() => return,
                                item = stream.recv() => item,
                            } {
                                let Some(host) = host.upgrade() else { return };
                                let Some(client) = host.client.upgrade() else { return };
                                *lock(&client.phone_widgets) = item.to_string();
                                client.events.ordered(crate::ClientEvent::PhoneWidgetsChanged);
                            }
                            false
                        }
                        Err(RpcError::UnknownMethod(_)) => true,
                        Err(_) => false,
                    },
                };
                tokio::select! {
                    _ = cancel.cancelled() => return,
                    changed = connected.changed(), if next_connection => if changed.is_err() { return },
                    _ = tokio::time::sleep(RETRY_BASE), if !next_connection => {}
                }
            }
        });
    }

    pub(crate) fn stop(&self) {
        self.cancel.cancel();
    }

    /// Whether the engine's connection is up.
    pub(crate) fn connected(&self) -> bool {
        self.rpc.borrow().is_some()
    }

    /// Whether the replica may be behind the engine, and why.
    pub(crate) fn sync_phase(&self) -> SyncPhase {
        if !self.connected() {
            SyncPhase::Connecting
        } else if self.checking.load(Ordering::Acquire) || !self.listed.load(Ordering::Acquire) {
            SyncPhase::Updating
        } else {
            SyncPhase::Current
        }
    }

    /// The app is back in front, or the network changed: what's connected may
    /// be dead without saying so. The engine must answer on it within
    /// [`ANSWER_WITHIN`] or it's dropped; a dial or backoff under way starts
    /// over at once.
    pub(crate) fn recheck(&self) {
        self.link.forgive();
        self.checking.store(true, Ordering::Release);
        self.recheck.notify_one();
    }

    /// The engine's device (the host of every chat it runs), once known.
    pub(crate) fn device_id(&self) -> Option<String> {
        lock(&self.device_id).clone()
    }

    /// The current connection, waiting for one (bounded) if it's down.
    async fn rpc(&self) -> Result<Arc<RpcClient>> {
        let mut rx = self.rpc.subscribe();
        let wait = rx.wait_for(Option::is_some);
        match tokio::time::timeout(RETRY_CAP * 2, wait).await {
            Ok(Ok(rpc)) => Ok(rpc.clone().expect("checked")),
            _ => Err(ClientError::HostUnavailable(format!("no {}", self.link))),
        }
    }

    /// Any host call, straight to the engine.
    pub(crate) async fn call(&self, method: &str, params: Value) -> Result<Value> {
        let rpc = self.rpc().await?;
        match tokio::time::timeout(deadline(method), rpc.call(method, params)).await {
            Ok(reply) => reply.map_err(|e| rpc_err(method, e)),
            Err(_) => Err(ClientError::HostUnavailable(format!("{method} timed out"))),
        }
    }

    /// Chunked upload (`UploadChunk` ×N with `seq`, then `UploadCommit`);
    /// returns the durable path on the engine. Idempotent per `upload_id`.
    // ponytail: one slice at a time; a few in parallel if large uploads drag.
    pub(crate) async fn upload(
        &self,
        upload_id: &str,
        file_name: &str,
        data: &[u8],
        progress: Option<crate::rpc::ProgressFn>,
    ) -> Result<String> {
        let slices: Vec<&[u8]> = if data.is_empty() {
            vec![&[][..]]
        } else {
            data.chunks(UPLOAD_SLICE_BYTES).collect()
        };
        for (seq, slice) in slices.iter().enumerate() {
            if let Some(progress) = &progress {
                progress((seq as f64 / slices.len() as f64).min(0.99));
            }
            self.call(
                methods::UPLOAD_CHUNK,
                json!({ "uploadId": upload_id, "seq": seq, "data": crate::b64::encode(slice) }),
            )
            .await?;
        }
        let reply = self
            .call(
                methods::UPLOAD_COMMIT,
                json!({ "uploadId": upload_id, "fileName": file_name }),
            )
            .await?;
        if let Some(progress) = &progress {
            progress(1.0);
        }
        reply["path"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| ClientError::HostError("UploadCommit returned no path".into()))
    }

    pub(crate) async fn subscribe(
        &self,
        method: &str,
        params: Value,
    ) -> Result<crate::host_stream::HostStream> {
        self.rpc()
            .await?
            .subscribe_scoped(method, params)
            .await
            .map(crate::host_stream::HostStream::Live)
            .map_err(|e| rpc_err(method, e))
    }

    // ── connection ─────────────────────────────────────────────────────────

    /// The engine directly when it can be ([`Self::direct_rpc`]), else
    /// whatever the link dials; `true` for direct.
    async fn dial(&self) -> std::result::Result<(Arc<RpcClient>, bool), RpcError> {
        let wait = if self.direct_slow.load(Ordering::Relaxed) {
            Duration::ZERO
        } else {
            DIRECT_PAIR_WAIT
        };
        if let Some(rpc) = self.direct_rpc(wait).await {
            return Ok((rpc, true));
        }
        self.link.dial().await.map(|rpc| (rpc, false))
    }

    /// The engine over a direct link to its device (Relay links only): one
    /// up now, or one that pairs within `wait`. A host that's online but
    /// unreachable directly (both behind symmetric NAT, no TURN) stays on
    /// the relay.
    async fn direct_rpc(&self, wait: Duration) -> Option<Arc<RpcClient>> {
        let EngineLink::Relay { device_id, .. } = &self.link else {
            return None;
        };
        if self.direct_refused.load(Ordering::Relaxed) {
            return None;
        }
        let peers = crate::direct::peers(&self.client.upgrade()?).await.ok().flatten()?;
        if !peers.ready(device_id).await {
            peers.warm(device_id);
            let deadline = tokio::time::Instant::now() + wait;
            loop {
                if tokio::time::Instant::now() >= deadline {
                    if !wait.is_zero() {
                        self.direct_slow.store(true, Ordering::Relaxed);
                    }
                    return None;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
                if peers.ready(device_id).await {
                    break;
                }
            }
        }
        let service = commutator_preview::mux::windowed(
            commutator_rpc::stream::SERVICE,
            commutator_rpc::stream::WINDOW,
        );
        match peers.open(device_id, &service).await {
            Ok(stream) => {
                self.direct_slow.store(false, Ordering::Relaxed);
                tracing::info!(engine = %self.link, "engine connected directly");
                Some(Arc::new(commutator_rpc::stream::client(stream)))
            }
            Err(error) => {
                // ponytail: the link is up yet the stream refused — a host
                // from before direct RPC. Relay until this client restarts.
                if peers.ready(device_id).await {
                    self.direct_refused.store(true, Ordering::Relaxed);
                }
                tracing::debug!(engine = %self.link, %error, "direct engine stream failed");
                None
            }
        }
    }

    /// Whether the engine answers on `rpc` in time (an error is an answer),
    /// learning its device on the way.
    async fn answers(&self, rpc: &RpcClient) -> bool {
        let call = rpc.call(methods::LOCAL_DEVICE, json!({}));
        let Ok(reply) = tokio::time::timeout(ANSWER_WITHIN, call).await else {
            return false;
        };
        if let Ok(reply) = &reply
            && let Some(id) = reply["deviceId"].as_str()
        {
            *lock(&self.device_id) = Some(id.to_owned());
        }
        !matches!(reply, Err(RpcError::Closed))
    }

    /// Let go of a connection the engine doesn't answer on.
    fn drop_silent(&self, direct: bool) {
        tracing::info!(engine = %self.link, direct, "engine silent; dialing again");
        if direct
            && let Some(client) = self.client.upgrade()
            && let Some(peers) = lock(&client.direct).as_ref()
        {
            // Its path is gone: every direct connection pairs again, and the
            // relay carries the engine's meanwhile.
            peers.network_changed();
            self.direct_slow.store(true, Ordering::Relaxed);
        }
        self.link.closed();
    }

    /// [`Self::dial`], and the engine answering on what it gave.
    async fn dial_answering(&self) -> std::result::Result<(Arc<RpcClient>, bool), RpcError> {
        let (rpc, direct) = self.dial().await?;
        if !self.answers(&rpc).await {
            self.drop_silent(direct);
            return Err(RpcError::Closed);
        }
        Ok((rpc, direct))
    }

    /// The connection or how current the replica is changed: tell the app now
    /// rather than at the next tick.
    fn connection_changed(&self) {
        if let Some(client) = self.client.upgrade() {
            client.recompute_connectivity();
        }
    }

    async fn connect_loop(self: Arc<Self>) {
        let mut wait = RETRY_BASE;
        loop {
            let rpc = tokio::select! {
                _ = self.cancel.cancelled() => return,
                // This dial may hang on a path that's gone.
                _ = self.recheck.notified() => {
                    self.checking.store(false, Ordering::Release);
                    self.link.closed();
                    wait = RETRY_BASE;
                    continue;
                }
                rpc = self.dial_answering() => rpc,
            };
            let (mut rpc, mut direct) = match rpc {
                Ok(rpc) => rpc,
                Err(err) => {
                    tracing::debug!(engine = %self.link, error = %err, "engine dial failed");
                    tokio::select! {
                        _ = self.cancel.cancelled() => return,
                        _ = tokio::time::sleep(wait) => wait = (wait * 2).min(RETRY_CAP),
                        _ = self.recheck.notified() => {
                            self.checking.store(false, Ordering::Release);
                            wait = RETRY_BASE;
                        }
                    }
                    continue;
                }
            };
            wait = RETRY_BASE;
            self.listed.store(false, Ordering::Release);
            self.rpc.send_replace(Some(rpc.clone()));
            self.connection_changed();
            let mut beat = tokio::time::interval(PRESENCE_BEAT);
            let mut upgrade = tokio::time::interval_at(
                tokio::time::Instant::now() + DIRECT_RETRY,
                DIRECT_RETRY,
            );
            loop {
                tokio::select! {
                    _ = self.cancel.cancelled() => return,
                    _ = rpc.closed() => break,
                    _ = beat.tick() => self.beat(),
                    _ = self.recheck.notified() => {
                        let answers = tokio::select! {
                            _ = self.cancel.cancelled() => return,
                            answers = self.answers(&rpc) => answers,
                        };
                        self.checking.store(false, Ordering::Release);
                        if !answers {
                            self.drop_silent(direct);
                            break;
                        }
                        // Everything the engine sent before this answer is in.
                        self.connection_changed();
                    }
                    _ = upgrade.tick(), if !direct => {
                        let link = tokio::select! {
                            link = self.direct_rpc(Duration::ZERO) => link,
                            _ = rpc.closed() => break,
                            // The connection in use comes first.
                            _ = self.recheck.notified() => {
                                self.recheck.notify_one();
                                None
                            }
                        };
                        let Some(link) = link else { continue };
                        // New calls go direct at once. The relay closes once its
                        // in-flight calls have had time to land, and its watches
                        // resubscribe over the direct link.
                        self.rpc.send_replace(Some(link.clone()));
                        tokio::select! {
                            _ = self.cancel.cancelled() => return,
                            _ = tokio::time::sleep(RELAY_RETIRE) => {}
                        }
                        self.link.closed();
                        (rpc, direct) = (link, true);
                    }
                }
            }
            tracing::debug!(engine = %self.link, "engine connection closed");
            self.link.closed();
            self.rpc.send_replace(None);
            self.connection_changed();
        }
    }

    fn beat(&self) {
        let (Some(client), Some(device)) = (self.client.upgrade(), self.device_id()) else {
            return;
        };
        client.workspace.set_presence(&device, now_ms());
        client.recompute_workspace();
    }

    /// Run `method` for as long as `cancel` lives, resubscribing on every
    /// reconnect, with `params` as they are then. `on_item` returning `false`
    /// resubscribes now (a desync), as does `again`.
    fn spawn_watch(
        self: &Arc<Self>,
        cancel: CancellationToken,
        method: &'static str,
        params: impl Fn() -> Value + Send + 'static,
        again: Arc<tokio::sync::Notify>,
        mut on_item: impl FnMut(Value) -> bool + Send + 'static,
    ) {
        let host = Arc::downgrade(self);
        crate::runtime::shared().spawn(async move {
            loop {
                let Some(this) = host.upgrade() else { return };
                let mut connected = this.rpc.subscribe();
                drop(this);
                let rpc = tokio::select! {
                    _ = cancel.cancelled() => return,
                    rpc = connected.wait_for(Option::is_some) => match rpc {
                        Ok(rpc) => rpc.clone().expect("checked"),
                        Err(_) => return,
                    },
                };
                let mut stream = match rpc.subscribe_scoped(method, params()).await {
                    Ok(stream) => stream,
                    Err(err) => {
                        tracing::debug!(method, error = %err, "local watch failed");
                        tokio::select! {
                            _ = cancel.cancelled() => return,
                            _ = tokio::time::sleep(RETRY_BASE) => continue,
                        }
                    }
                };
                loop {
                    let item = tokio::select! {
                        _ = cancel.cancelled() => return,
                        _ = again.notified() => break,
                        item = stream.recv() => item,
                    };
                    match item {
                        Some(item) => {
                            if !on_item(item) {
                                break;
                            }
                        }
                        // Ended (connection gone): wait for the next one.
                        None => {
                            tokio::select! {
                                _ = cancel.cancelled() => return,
                                _ = tokio::time::sleep(RETRY_BASE) => break,
                            }
                        }
                    }
                }
            }
        });
    }

    // ── registry ───────────────────────────────────────────────────────────

    fn registry_frame(&self, method: &str, item: &Value) {
        let Some(client) = self.client.upgrade() else {
            return;
        };
        let written = match method {
            methods::WATCH_CHATS => {
                let Ok(chats) = Vec::<Chat>::deserialize(item) else {
                    return;
                };
                let listed: HashSet<String> = chats.iter().map(|c| c.id.clone()).collect();
                let gone: Vec<String> = {
                    let mut known = lock(&self.engine_chats);
                    let gone = known.difference(&listed).cloned().collect();
                    *known = listed;
                    gone
                };
                let written = client.registry_write(|doc| {
                    for chat in &chats {
                        doc.upsert_chat(chat)?;
                        // Not part of an upsert: without this the replica
                        // never sees a sleep set or woken elsewhere.
                        doc.mirror_chat_sleep(&chat.id, chat.sleep.as_ref())?;
                    }
                    for id in &gone {
                        doc.delete_chat(id)?;
                    }
                    Ok(())
                });
                client.set_synced();
                self.listed.store(true, Ordering::Release);
                client.recompute_connectivity();
                written
            }
            methods::WATCH_DEVICES => {
                let Ok(devices) = Vec::<Device>::deserialize(item) else {
                    return;
                };
                client.registry_write(|doc| devices.iter().try_for_each(|d| doc.upsert_device(d)))
            }
            methods::WATCH_SPACES => {
                let Ok(spaces) = Vec::<Space>::deserialize(item) else {
                    return;
                };
                client.registry_write(|doc| spaces.iter().try_for_each(|s| doc.upsert_space(s)))
            }
            methods::WATCH_SESSIONS => {
                let Ok(sessions) = Vec::<Session>::deserialize(item) else {
                    return;
                };
                client.registry_write(|doc| sessions.iter().try_for_each(|s| doc.upsert_session(s)))
            }
            methods::WATCH_SIDEBAR_PREFERENCES => {
                let Ok(state) = SidebarPreferencesState::deserialize(item) else {
                    return;
                };
                self.engine_pins(Some(state), false);
                return;
            }
            _ => return,
        };
        if let Err(err) = written {
            tracing::warn!(method, error = %err, "local registry frame not applied");
        }
        self.beat();
    }

    /// A chat the client just minted: the engine creates it too.
    pub(crate) fn chat_created(&self, chat: &Chat) {
        let mut params = json!({
            "op": "createChat",
            "chatId": chat.id,
            "deviceId": chat.device_id,
            "spaceId": chat.space_id,
            "config": chat.config,
            "branch": chat.branch,
            "cwd": chat.cwd,
        });
        if let Some(parent) = &chat.parent_chat_id {
            params["parentChatId"] = json!(parent);
        }
        self.mutate(params);
        if let Some(title) = &chat.title {
            self.mutate(json!({ "op": "renameChat", "chatId": chat.id, "title": title }));
        }
    }

    /// The engine's pin list, from its watch or a pin write's reply
    /// (`answered`: one fewer write in flight). Kept if newest; mirrored into
    /// the replica only once no pin write is in flight.
    fn engine_pins(&self, state: Option<SidebarPreferencesState>, answered: bool) {
        let apply = {
            let mut pins = lock(&self.pins);
            if answered {
                pins.in_flight = pins.in_flight.saturating_sub(1);
            }
            if let Some(state) = state
                && pins.latest.as_ref().is_none_or(|l| state.revision >= l.revision)
            {
                pins.latest = Some(state);
            }
            match &pins.latest {
                // Not `initialized`: an engine without a sync room never
                // flags it, yet its list is the only one there is.
                Some(latest) if pins.in_flight == 0 => {
                    Some(latest.pinned_session_ids.clone())
                }
                _ => None,
            }
        };
        let (Some(target), Some(client)) = (apply, self.client.upgrade()) else {
            return;
        };
        if let Err(err) = client.registry_write(|doc| mirror_pins(doc, &target)) {
            tracing::warn!(error = %err, "engine pins not mirrored");
        }
    }

    /// A workspace write (`Mutate {op, …}`) the replica already holds.
    pub(crate) fn mutate(&self, params: Value) {
        if params["op"] == "changeSidebarPin" {
            lock(&self.pins).in_flight += 1;
        }
        let _ = self.outbox.send(Out {
            method: methods::MUTATE,
            params,
            command: None,
        });
    }

    // ── sessions ───────────────────────────────────────────────────────────

    pub(crate) fn session_doc(&self, chat_id: &str) -> Result<SessionDoc> {
        SessionDoc::init(chat_id).map_err(Into::into)
    }

    /// Mirror the chat's transcript and queue into its doc while it's open.
    pub(crate) fn session_opened(self: &Arc<Self>, core: &Arc<SessionCore>) {
        let cancel = core.cancel_token();
        let chat = core.chat_id.clone();

        let weak = Arc::downgrade(core);
        let transcript = Arc::new(Mutex::new(Transcript::default()));
        let held = transcript.clone();
        let asking = weak.clone();
        let chat_id = chat.clone();
        self.spawn_watch(
            cancel.clone(),
            methods::WATCH_DOC_MESSAGES,
            move || {
                let earlier = asking.upgrade().is_some_and(|core| core.loading_earlier());
                lock(&held).params(&chat_id, earlier)
            },
            core.load_earlier_wake(),
            move |item| {
                let Some(core) = weak.upgrade() else {
                    return true;
                };
                let mut transcript = lock(&transcript);
                let Some(taken) = transcript.take(item) else {
                    return false;
                };
                if let Some(earlier) = taken.earlier {
                    core.set_earlier(earlier);
                }
                let written = core.write(|doc| {
                    write_entries(doc, &taken.before, &transcript.entries)?;
                    match &taken.context_usage {
                        Some(usage) => doc.update_context_usage(usage.tokens, usage.window),
                        None => Ok(()),
                    }
                });
                if let Err(err) = written {
                    tracing::warn!(chat = %core.chat_id, error = %err, "transcript not mirrored");
                }
                // Its newest entries alone don't say whether it's empty.
                if !taken.history_pending {
                    core.set_hydrated();
                }
                if taken.loaded_earlier {
                    core.loaded_earlier();
                }
                core.schedule_refresh();
                true
            },
        );

        let weak = Arc::downgrade(core);
        let host = Arc::downgrade(self);
        self.spawn_watch(
            cancel,
            methods::WATCH_QUEUE,
            move || json!({ "chatId": chat }),
            Arc::default(),
            move |item| {
                let (Some(core), Some(host)) = (weak.upgrade(), host.upgrade()) else {
                    return true;
                };
                let Ok(items) = serde_json::from_value::<Vec<QueuedMessage>>(item["items"].clone())
                else {
                    return true;
                };
                lock(&host.engine_queue).insert(
                    core.chat_id.clone(),
                    items.iter().map(|q| q.id.clone()).collect(),
                );
                let written = core.write(|doc| {
                    for row in doc.read_queue()? {
                        doc.remove_queued(&row.id)?;
                    }
                    items.iter().try_for_each(|q| doc.push_queued(q))
                });
                if let Err(err) = written {
                    tracing::warn!(chat = %core.chat_id, error = %err, "queue not mirrored");
                }
                true
            },
        );
    }

    /// The session wrote a command or queue row into its doc: hand the new
    /// ones to the engine.
    pub(crate) fn on_command(&self, core: &Arc<SessionCore>) {
        let chat = core.chat_id.clone();
        let commands = core.doc().read_commands().unwrap_or_default();
        for command in commands {
            if command.status != SessionCommandStatus::Pending
                || !lock(&self.forwarded).insert(command.id.clone())
            {
                continue;
            }
            let _ = core.write(|doc| {
                doc.set_command_status(&command.id, SessionCommandStatus::Applied, None)
            });
            let _ = self.outbox.send(Out {
                method: methods::QUEUE_COMMAND,
                params: json!({ "chatId": chat, "command": command.payload }),
                command: Some((chat.clone(), command.id.clone())),
            });
        }
        // ponytail: new rows only; a local reorder isn't forwarded (the next
        // `WatchQueue` frame puts the engine's order back). Moving goes
        // through `MoveQueuedMessage` when that's needed.
        let known = lock(&self.engine_queue)
            .get(&chat)
            .cloned()
            .unwrap_or_default();
        for row in core.doc().read_queue().unwrap_or_default() {
            if known.contains(&row.id) || !lock(&self.forwarded).insert(row.id.clone()) {
                continue;
            }
            let _ = self.outbox.send(Out {
                method: methods::QUEUE_MESSAGE,
                params: json!({
                    "chatId": chat,
                    "text": row.text,
                    "attachments": row.attachments,
                    "holdForTurnEnd": row.hold_for_turn_end,
                }),
                command: None,
            });
        }
    }

    async fn drain_outbox(self: Arc<Self>, mut rx: mpsc::UnboundedReceiver<Out>) {
        loop {
            let out = tokio::select! {
                _ = self.cancel.cancelled() => return,
                out = rx.recv() => match out { Some(out) => out, None => return },
            };
            // Kept in order across a reconnect: retried until the engine answers.
            let reply = loop {
                let rpc = match self.rpc().await {
                    Ok(rpc) => rpc,
                    Err(_) if self.cancel.is_cancelled() => return,
                    Err(_) => continue,
                };
                match rpc.call(out.method, out.params.clone()).await {
                    Err(commutator_rpc::RpcError::Closed | commutator_rpc::RpcError::Transport(_)) => {
                        tokio::time::sleep(RETRY_BASE).await;
                    }
                    reply => break reply,
                }
            };
            if out.method == methods::MUTATE && out.params["op"] == "changeSidebarPin" {
                // Refused or not, the engine's list is the truth again.
                let state = reply.as_ref().ok().and_then(|r| {
                    serde_json::from_value(r["sidebarPreferences"].clone()).ok()
                });
                self.engine_pins(state, true);
            }
            let Err(err) = reply else { continue };
            tracing::warn!(method = out.method, error = %err, "local engine refused a write");
            if let Some((chat, command)) = out.command
                && let Some(core) = self.client.upgrade().and_then(|c| c.session_core(&chat))
            {
                let reason = err.to_string();
                let _ = core.write(|doc| {
                    doc.set_command_status(&command, SessionCommandStatus::Rejected, Some(&reason))
                });
            }
        }
    }

    /// Attachment bytes: off disk when the engine is on this machine, else
    /// `ReadAttachmentChunk` until done.
    pub(crate) async fn read_attachment(&self, path: &str) -> Result<Arc<Vec<u8>>> {
        if let EngineLink::Ipc { .. } = self.link {
            return tokio::fs::read(path)
                .await
                .map(Arc::new)
                .map_err(|e| ClientError::NotFound(format!("{path}: {e}")));
        }
        let mut out = Vec::new();
        let mut offset: u64 = 0;
        // ponytail: 1000 chunks cap, as the relay read always had.
        for _ in 0..1000 {
            let reply = self
                .call(
                    methods::READ_ATTACHMENT_CHUNK,
                    json!({ "path": path, "offset": offset }),
                )
                .await?;
            let data = reply["data"].as_str().unwrap_or_default();
            out.extend(
                crate::b64::decode(data)
                    .ok_or_else(|| ClientError::HostError("bad attachment chunk".into()))?,
            );
            if reply["done"].as_bool().unwrap_or(true) {
                return Ok(Arc::new(out));
            }
            let next = reply["nextOffset"].as_u64().unwrap_or(offset);
            if next <= offset {
                return Err(ClientError::HostError(
                    "attachment read made no progress".into(),
                ));
            }
            offset = next;
        }
        Err(ClientError::HostError("attachment too large".into()))
    }
}

/// A chat's transcript as the engine sent it, kept across subscriptions so a
/// reconnect asks only for what changed.
#[derive(Default)]
struct Transcript {
    entries: Vec<SessionMessageEntry>,
    /// A frame didn't apply: ask for it anew next.
    desynced: bool,
    /// The last [`Self::params`] asked for a page before the held ones.
    asked_earlier: bool,
}

/// About how many parts of a chat a phone asks for at a time (an opening
/// tail's worth: a few screens).
const PAGE_PARTS: usize = 128;

/// What [`Transcript::take`] took in.
struct Taken {
    before: Vec<SessionMessageEntry>,
    context_usage: Option<commutator_proto::ContextUsage>,
    /// Only the newest entries so far; the rest follows.
    history_pending: bool,
    /// Whether the chat has entries before the held ones, when the frame
    /// says.
    earlier: Option<bool>,
    /// The page asked for came.
    loaded_earlier: bool,
}

impl Transcript {
    /// `WatchDocMessages` params for what's held now: the chat's newest page,
    /// or from the first held entry on; with `earlier`, a page before that
    /// too. An engine that doesn't know an option sends the whole transcript,
    /// which works the same.
    fn params(&mut self, chat: &str, earlier: bool) -> Value {
        self.asked_earlier = earlier;
        let mut params = json!({ "chatId": chat, "partPatches": true, "page": PAGE_PARTS });
        if earlier {
            params["earlier"] = json!(true);
        }
        if self.desynced {
            // The page whole, in one frame.
        } else if self.entries.is_empty() {
            params["openingTail"] = json!(true);
        } else {
            let known: Vec<_> = self.entries.iter().map(|e| (&e.id, entry_sum_of(e))).collect();
            params["known"] = json!(known);
        }
        params
    }

    /// Take one frame in. `None`: it didn't fit, nothing changed, and the next
    /// [`Self::params`] ask for it whole.
    fn take(&mut self, item: Value) -> Option<Taken> {
        let taken = self.apply(item);
        self.desynced = taken.is_none();
        taken
    }

    fn apply(&mut self, item: Value) -> Option<Taken> {
        let history_pending = item["historyPending"] == true;
        let order = item["orderSum"].as_u64();
        // (An engine that knows no pages sends all there is.)
        let earlier = (item["since"] == true).then(|| item["earlier"].as_u64().unwrap_or(0) > 0);
        let update = serde_json::from_value::<TranscriptUpdate>(item).ok()?;
        let mut next = self.entries.clone();
        match update.frame {
            // Newest entries ahead of the rest: each held one replaced where
            // it is, new ones after them all.
            TranscriptFrame::Reset { reset } if history_pending => {
                for entry in reset {
                    match next.iter_mut().find(|e| e.id == entry.id) {
                        Some(held) => *held = entry,
                        None => next.push(entry),
                    }
                }
            }
            frame => apply_transcript_frame(&mut next, frame).ok()?,
        }
        if order.is_some_and(|order| order != order_sum(next.iter().map(|e| e.id.as_str()))) {
            return None;
        }
        Some(Taken {
            before: std::mem::replace(&mut self.entries, next),
            context_usage: update.context_usage,
            history_pending,
            earlier,
            loaded_earlier: earlier.is_some() && std::mem::take(&mut self.asked_earlier),
        })
    }
}

/// Rewrite the doc's `messages` between the entries both ends share (a
/// streamed reply touches only the last; history lands before the newest).
// ponytail: whole entries, not the changed parts alone, if a long streamed
// reply's rewrites ever show up in a profile.
fn write_entries(
    doc: &SessionDoc,
    before: &[SessionMessageEntry],
    next: &[SessionMessageEntry],
) -> std::result::Result<(), commutator_doc::DocError> {
    let list = doc.doc().get_list("messages");
    // A write that failed halfway: all of it again.
    let before = if list.len() == before.len() { before } else { &[] };
    let same = before.iter().zip(next).take_while(|(a, b)| a == b).count();
    let tail = before[same..]
        .iter()
        .rev()
        .zip(next[same..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let stale = list.len() - same - tail;
    if stale > 0 {
        list.delete(same, stale)?;
        doc.commit();
    }
    next[same..next.len() - tail]
        .iter()
        .try_for_each(|entry| doc.insert_message_before_last(tail, entry))
}

#[cfg(test)]
mod tests {
    use super::*;
    use commutator_doc::{MessagePart, MessageRole};

    fn entry(id: &str, text: &str) -> SessionMessageEntry {
        SessionMessageEntry {
            id: id.into(),
            role: MessageRole::User,
            parts: vec![MessagePart::Text {
                id: format!("{id}-t"),
                text: text.into(),
            }],
            created_at: 1,
            device_id: "d".into(),
            status: None,
            continuation_of: None,
            duration_ms: None,
        }
    }

    #[test]
    fn engine_pins_mirror_into_the_replica() {
        let mut doc = commutator_doc::RegistryDoc::new("phone");
        for id in ["a", "b", "c"] {
            let chat: Chat = serde_json::from_value(json!({
                "id": id, "deviceId": "mac", "archived": false,
                "createdAt": "2026-11-27T00:00:00Z", "updatedAt": "2026-11-27T00:00:00Z",
            }))
            .unwrap();
            doc.upsert_chat(&chat).unwrap();
        }
        let pins = |doc: &commutator_doc::RegistryDoc| {
            doc.sidebar_preferences().unwrap().pinned_session_ids
        };
        let ids = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        mirror_pins(&mut doc, &[]).unwrap();
        assert!(pins(&doc).is_empty(), "an empty list still marks pins ready");
        mirror_pins(&mut doc, &ids(&["b", "a", "gone"])).unwrap();
        assert_eq!(pins(&doc), ids(&["b", "a"]));
        mirror_pins(&mut doc, &ids(&["c", "b"])).unwrap();
        assert_eq!(pins(&doc), ids(&["c", "b"]));
    }

    #[test]
    fn entries_rewrite_from_the_first_change() {
        let doc = SessionDoc::init("c").unwrap();
        let a = vec![entry("1", "a"), entry("2", "b")];
        write_entries(&doc, &[], &a).unwrap();
        let b = vec![entry("1", "a"), entry("2", "bb"), entry("3", "c")];
        write_entries(&doc, &a, &b).unwrap();
        assert_eq!(doc.read_entries().unwrap(), b);
        write_entries(&doc, &b, &b[..1]).unwrap();
        assert_eq!(doc.read_entries().unwrap(), b[..1].to_vec());
    }

    #[test]
    fn history_lands_before_the_newest_entries_without_rewriting_them() {
        use loro::ContainerTrait;
        let doc = SessionDoc::init("c").unwrap();
        let whole: Vec<_> = (0..6).map(|i| entry(&i.to_string(), "text")).collect();
        write_entries(&doc, &[], &whole[4..]).unwrap();
        let ids = || -> Vec<_> {
            let list = doc.doc().get_list("messages");
            (0..list.len())
                .map(|i| list.get(i).unwrap().into_container().unwrap().id())
                .collect()
        };
        let newest = ids();
        write_entries(&doc, &whole[4..], &whole).unwrap();
        assert_eq!(doc.read_entries().unwrap(), whole);
        assert_eq!(ids()[4..], newest);
        // The doc holds something else than thought: written whole.
        write_entries(&doc, &whole[..2], &whole[..3]).unwrap();
        assert_eq!(doc.read_entries().unwrap(), whole[..3]);
    }

    #[test]
    fn a_reconnect_asks_only_for_what_changed() {
        use commutator_doc::transcript_delta::{delta_from_known, tail_since_known};
        let known = |params: &Value| -> Vec<(String, u64)> {
            serde_json::from_value(params["known"].clone()).unwrap()
        };
        let mut held = Transcript::default();
        assert_eq!(held.params("c", false)["openingTail"], true);

        // A chat opens: its newest entries, then all of it.
        let mut whole: Vec<_> = (0..20).map(|i| entry(&i.to_string(), "text")).collect();
        let tail = held
            .take(json!({ "reset": whole[15..], "historyPending": true }))
            .unwrap();
        assert!(tail.history_pending);
        assert_eq!(held.entries, whole[15..]);
        assert!(!held.take(json!({ "reset": whole })).unwrap().history_pending);

        // Away, an old entry and the newest changed, and two came.
        let params = held.params("c", false);
        assert!(params.get("openingTail").is_none());
        whole[3] = entry("3", "edited");
        whole[19] = entry("19", "grown");
        whole.extend([entry("20", "new"), entry("21", "new")]);
        let (newest, holds) = tail_since_known(&known(&params), &whole[16..]);
        held.take(json!({ "reset": newest, "historyPending": true })).unwrap();
        let mut since = serde_json::to_value(delta_from_known(&holds, &whole)).unwrap();
        assert_eq!(since["upsert"].as_array().unwrap().len(), 1);
        since["orderSum"] = json!(order_sum(whole.iter().map(|e| e.id.as_str())));
        held.take(since.clone()).unwrap();
        assert_eq!(held.entries, whole);
        assert_eq!(known(&held.params("c", false)).len(), 22);

        // Rows in another order than the engine's: the whole transcript next,
        // then changes again.
        since["orderSum"] = json!(1);
        assert!(held.take(since).is_none());
        assert_eq!(held.entries, whole, "nothing taken");
        assert_eq!(held.params("c", false), json!({ "chatId": "c", "partPatches": true, "page": PAGE_PARTS }));
        held.take(json!({ "reset": whole })).unwrap();
        assert!(held.params("c", false).get("known").is_some());
    }

    #[test]
    fn a_page_before_the_held_one_is_loaded_once_it_came() {
        let whole: Vec<_> = (0..9).map(|i| entry(&i.to_string(), "text")).collect();
        let mut held = Transcript::default();
        held.params("c", false);
        let first = held.take(json!({ "reset": whole[6..], "since": true, "earlier": 6 })).unwrap();
        assert_eq!((first.earlier, first.loaded_earlier), (Some(true), false));
        assert_eq!(held.params("c", true)["earlier"], true);
        // What changed among the newest may come ahead of it.
        let tail = held.take(json!({ "reset": [whole[8]], "historyPending": true })).unwrap();
        assert_eq!((tail.earlier, tail.loaded_earlier), (None, false));
        let page = json!({
            "upsert": [
                { "after": null, "entry": whole[3] },
                { "after": "3", "entry": whole[4] },
                { "after": "4", "entry": whole[5] },
            ],
            "count": 6, "since": true, "earlier": 3,
            "orderSum": order_sum(whole[3..].iter().map(|e| e.id.as_str())),
        });
        let page = held.take(page).unwrap();
        assert_eq!((page.earlier, page.loaded_earlier), (Some(true), true));
        assert_eq!(held.entries, whole[3..]);
        // A live frame says nothing of it; an engine without pages has none.
        assert_eq!(held.take(json!({ "reset": whole[3..] })).unwrap().earlier, None);
        assert_eq!(held.take(json!({ "reset": whole, "since": true })).unwrap().earlier, Some(false));
    }
}
