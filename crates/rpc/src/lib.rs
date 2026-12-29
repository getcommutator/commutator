//! commutator-rpc — the typed control plane (UiRpc / ControlRpc) over WebSocket + in-memory
//! transports, plus the device-room relay transport ({s,k,to,from} frames — [`device_room`]).
//!
//! Framing: ndjson envelopes, one JSON object per WebSocket text message (or per line on
//! byte transports), matching the shape of commutator's Effect RPC without the Effect runtime:
//!
//! - client → server: `{id, method, params}` to invoke, `{id, cancel: true}` to stop a stream;
//! - server → client: `{id, ok}` / `{id, err}` for unary calls,
//!   `{id, item}`* then `{id, done: true}` (or `{id, err}`) for streams.
//!
//! The server dispatches into an [`RpcService`]; the [`RpcClient`] offers `call` and
//! `subscribe`. Both ends run over any pair of string channels, so the in-memory transport
//! ([`memory_client`]) exercises the exact same code path as the WebSocket one.

use std::sync::Arc;

use async_trait::async_trait;
use futures::stream::BoxStream;
use serde::{Deserialize, Serialize};

pub mod binary;
mod caller;
mod client;
pub mod device_room;
pub mod ipc_auth;
mod list_watch;
pub mod secret_box;
mod server;
pub mod stream;
mod ws;

pub use caller::{Caller, caller, with_caller};
pub use client::{RpcClient, RpcSubscription, connect_ipc, connect_ipc_as_agent, connect_ws};
pub use device_room::{
    CallerProof, CallerProofFn, DeviceFrameHeader, DeviceLink, HostRelay, HostRelayConfig,
    LinkCache, LinkCacheConfig, caller_proof_message,
    NudgeHandler, PeerLiveness, PeerLivenessProbe, StaticToken, TokenError, TokenSource,
    decode_device_frame, device_room_ws_url, encode_device_frame, is_liveness_probe, peer_service,
};
pub use list_watch::ListWatch;
pub use server::{agent_service, serve_connection, serve_ws_listener, serve_ws_listener_scoped};

/// RPC method names — single source of truth for both ends.
/// Full surface: docs/research/feature-inventory.md §2.
pub mod methods {
    pub const VOICE_CAPABILITIES_V2: &str = "VoiceCapabilitiesV2";
    pub const PREPARE_VOICE_V2: &str = "PrepareVoiceV2";
    pub const OWN_VOICE_V2: &str = "OwnVoiceV2";
    pub const NEGOTIATE_VOICE_V2: &str = "NegotiateVoiceV2";
    pub const CONFIRM_VOICE_MEDIA_V2: &str = "ConfirmVoiceMediaV2";
    pub const REPORT_VOICE_MEDIA_V2: &str = "ReportVoiceMediaV2";
    pub const STOP_VOICE_V2: &str = "StopVoiceV2";
    pub const CANCEL_VOICE_ATTEMPT_V2: &str = "CancelVoiceAttemptV2";
    pub const WATCH_PREVIEWS: &str = "WatchPreviews";
    pub const LIST_HARNESSES: &str = "ListHarnesses";
    pub const CANCEL_INSTALL: &str = "CancelInstall";
    pub const INSTALL_HARNESS: &str = "InstallHarness";
    /// The ACP registry's agents as the target device sees them (`{refresh?}`
    /// → `{agents, fetchedAt, offline, platform}`), and adding (or
    /// updating) and removing one there (`{id}`).
    pub const LIST_ACP_REGISTRY: &str = "ListAcpRegistry";
    pub const ADD_ACP_AGENT: &str = "AddAcpAgent";
    pub const REMOVE_ACP_AGENT: &str = "RemoveAcpAgent";
    /// An added agent's own environment on the target device (`{id}` →
    /// `{env}`, `KEY=VALUE` a line; set with `{id, env}`): kept there,
    /// owner-only, never synced.
    pub const GET_ACP_AGENT_ENV: &str = "GetAcpAgentEnv";
    pub const SET_ACP_AGENT_ENV: &str = "SetAcpAgentEnv";
    /// An added agent's sign-in on the target device, asked of it without
    /// signing in (`{id, refresh?}` → `{signedIn, account?, canSignOut,
    /// methods}`), and signing it out there (`{id}`, ACP's `logout`).
    pub const GET_ACP_AGENT_SIGN_IN: &str = "GetAcpAgentSignIn";
    pub const SIGN_OUT_ACP_AGENT: &str = "SignOutAcpAgent";
    /// One variable of an added agent's own environment on the target device
    /// (`{id, var, value}`; an empty value forgets it): the key a sign-in
    /// method reads from there. Replies `{ok}`; the value never comes back.
    pub const SET_ACP_AGENT_KEY: &str = "SetAcpAgentKey";
    /// An agent of your own on the target device (`{name, command, env}`),
    /// run through the same generic ACP harness as the registry's.
    pub const ADD_OWN_AGENT: &str = "AddOwnAgent";
    /// Flip a harness's enablement on the target device (Settings → Providers);
    /// replies with the device's fresh `ListHarnesses` catalog.
    pub const GET_TITLE_SETTINGS: &str = "GetTitleSettings";
    pub const SET_TITLE_SETTINGS: &str = "SetTitleSettings";
    /// Which providers on this device run without their own subagents
    /// (`{switchable, off}`; set with `{harness, enabled}`).
    pub const GET_NATIVE_SUBAGENTS: &str = "GetNativeSubagents";
    pub const SET_NATIVE_SUBAGENTS: &str = "SetNativeSubagents";
    /// Which providers on this device have Code Mode enabled
    /// (`{supported, enabled}`; set with `{harness, enabled}`).
    pub const GET_CODE_MODE: &str = "GetCodeMode";
    pub const SET_CODE_MODE: &str = "SetCodeMode";
    /// Settings → Providers: which agents run with only Commutator's MCP servers
    /// (their own hidden), and the choice per agent.
    pub const GET_COMMUTATOR_MCP_ONLY: &str = "GetCommutatorMcpOnly";
    pub const SET_COMMUTATOR_MCP_ONLY: &str = "SetCommutatorMcpOnly";
    pub const SET_HARNESS_ENABLED: &str = "SetHarnessEnabled";
    pub const LIST_MODELS: &str = "ListModels";
    pub const LIST_SKILLS: &str = "ListSkills";
    pub const LIST_COMMANDS: &str = "ListCommands";
    pub const QUEUE_COMMAND: &str = "QueueCommand";
    /// `WarmStart {chatId, request, typed}` → `{outcome}`: start (or renew) a
    /// new chat's agent before its first message, for the id the chat will
    /// be created with (engine `warm_start`).
    pub const WARM_START: &str = "WarmStart";
    /// `WarmStop {chatId}`: stop that warm start.
    pub const WARM_STOP: &str = "WarmStop";
    pub const TAKE_PROJECT_ACTION_SETUP: &str = "TakeProjectActionSetup";
    /// Peer-to-peer delivery fallback: the SENDER's engine forwards a queued
    /// command entry (client-minted id and all) straight over the device-room
    /// link when its chat2 rows can't reach the edge but the host's peer link
    /// is alive. The host claims the id in its processed ledger before
    /// executing, so the doc row arriving later dedupes to a no-op —
    /// exactly-once by construction. Params `{chatId, entry}`.
    pub const RELAY_COMMAND: &str = "RelayCommand";
    /// User-driven delivery retry for a chat with unadopted queued sends:
    /// fresh chat2 socket, host nudge, drain pass, and a new delivery escort
    /// per pending command. Params `{chatId}`; IPC-only.
    pub const RETRY_DELIVERY: &str = "RetryDelivery";
    pub const FORK_SIDE_CHAT: &str = "ForkSideChat";
    pub const WATCH_DOC_MESSAGES: &str = "WatchDocMessages";
    /// Explicit user navigation, `{chatId}`. Prioritizes this device's sync
    /// connection; automatic subscriptions and retries must not call it.
    pub const FOCUS_CHAT: &str = "FocusChat";
    /// `{viewportId, focused}`: an app window gained or lost focus (desktop
    /// banners hold back while one is focused). Focused viewports repeat it;
    /// a report goes stale after 45 s.
    pub const SET_VIEWPORT_FOCUS: &str = "SetViewportFocus";
    /// Messages typed while the agent was busy, held on the chat doc so every
    /// device sees the same queue. `{ chatId }` → `{ items: QueuedMessage[] }`.
    pub const WATCH_QUEUE: &str = "WatchQueue";
    /// Append to the queue. `{ chatId, text, attachments?, holdForTurnEnd? }` → `{ id }`.
    pub const QUEUE_MESSAGE: &str = "QueueMessage";
    /// Retype a queued message; empty text deletes it.
    /// `{ chatId, id, text }` → `{ changed }`.
    pub const UPDATE_QUEUED_MESSAGE: &str = "UpdateQueuedMessage";
    /// Acquire a host-authoritative edit lease for one queued row.
    pub const BEGIN_QUEUED_MESSAGE_EDIT: &str = "BeginQueuedMessageEdit";
    /// Renew an acquired queue edit lease.
    pub const RENEW_QUEUED_MESSAGE_EDIT: &str = "RenewQueuedMessageEdit";
    /// Commit, cancel, discard, or explicitly release an acquired edit.
    pub const FINISH_QUEUED_MESSAGE_EDIT: &str = "FinishQueuedMessageEdit";
    /// Reorder. `{ chatId, id, toIndex }` → `{ changed }`.
    pub const MOVE_QUEUED_MESSAGE: &str = "MoveQueuedMessage";
    pub const REMOVE_QUEUED_MESSAGE: &str = "RemoveQueuedMessage";
    /// Interrupt whatever is running and send this one. `{ chatId, id }` → `{ sent }`.
    pub const SEND_QUEUED_MESSAGE_NOW: &str = "SendQueuedMessageNow";
    /// Steer this row into the live turn without interrupting it.
    /// `{ chatId, id }` → `{ sent }`.
    pub const STEER_QUEUED_MESSAGE_NOW: &str = "SteerQueuedMessageNow";
    /// Nudge every open room client to verify liveness NOW (window focus,
    /// app foregrounded). No params; IPC-only. Each room ignores the hint
    /// unless it has been broadcast-quiet ≥30s, so this is cheap to spam.
    pub const PROBE_SYNC: &str = "ProbeSync";
    /// Live sync introspection (`commutator sync` / debug surfaces): per-room
    /// connection state, last pushed-frame/ack ages, rejoin/probe/resync
    /// counters for the workspace room and every open chat doc. No params;
    /// IPC-only.
    pub const SYNC_STATUS: &str = "SyncStatus";
    /// Pushed edge-connectivity posture (`commutator_proto::Connectivity`):
    /// current value first, then every change — the connection pill /
    /// composer-honesty / queued-badge feed. No params; IPC-only.
    pub const WATCH_CONNECTIVITY: &str = "WatchConnectivity";
    /// In-flight queued-attachment transfers (`commutator_proto::TransferProgress`
    /// list): current set first, then a fresh snapshot per landed chunk —
    /// the sending thumbnail's percent-ring feed. No params; IPC-only.
    pub const WATCH_TRANSFERS: &str = "WatchTransfers";
    /// Sends waiting for their attachment bytes to reach the edge's store
    /// (`commutator_proto::HeldSendStatus` list): current set first, then every
    /// change. No params; IPC-only.
    pub const WATCH_HELD_SENDS: &str = "WatchHeldSends";
    /// One chat's messages not yet taken by its agent
    /// (`commutator_proto::WaitingMessage` list), `{chatId}`: current set first, then
    /// every change. IPC-only.
    pub const WATCH_WAITING_MESSAGES: &str = "WatchWaitingMessages";
    /// Remove a send from this device's outbox, failed or still uploading:
    /// `{chatId, id}` (the id `WatchHeldSends` / `WatchWaitingMessages` give)
    /// → `{removed}`. `false`: it already went out, or was already removed.
    pub const REMOVE_HELD_SEND: &str = "RemoveHeldSend";
    pub const WATCH_CHATS: &str = "WatchChats";
    pub const WATCH_SIDEBAR_PREFERENCES: &str = "WatchSidebarPreferences";
    /// The account's starred models (`commutator_proto::ModelFavorite` list,
    /// oldest star first). `Mutate {op: setModelFavorite, harness, model,
    /// favorite}` changes one and answers with the new list.
    pub const LIST_MODEL_FAVORITES: &str = "ListModelFavorites";
    pub const WATCH_DEVICES: &str = "WatchDevices";
    pub const WATCH_SESSIONS: &str = "WatchSessions";
    /// Spaces registry (device+folder pairs) from the workspace doc.
    pub const WATCH_SPACES: &str = "WatchSpaces";
    /// Entity mutations against the workspace doc (feature-inventory §2 DataRpc).
    /// Params are tagged `{op: createChat|createSpace|renameSpace|setSpaceIcon|
    /// deleteSpace|renameChat|setChatArchived|deleteChat|renameDevice|removeDevice|
    /// markChatSeen, …}`.
    pub const MUTATE: &str = "Mutate";
    /// This engine's identity → `{deviceId}` (IPC-only; never relay-forwarded —
    /// the answer is about whichever engine you are directly connected to).
    pub const LOCAL_DEVICE: &str = "LocalDevice";
    /// This engine runtime's fixed device and workspace identity.
    pub const ENGINE_INFO: &str = "EngineInfo";
    /// What a device's machine can say about itself (OS, CPU, memory,
    /// storage, GPU, load, battery, Commutator's version): `{targetDeviceId?}` →
    /// `DeviceStats`. Another of the account's devices answers through its
    /// relay within a few seconds, or the call says it's offline or too old.
    pub const DEVICE_STATS: &str = "DeviceStats";
    /// Readiness barrier for the engine runtime. The call completes once stores
    /// and journals are assembled, or fails with the assembly error.
    pub const ENGINE_READY: &str = "EngineReady";
    /// Ask a headless IPC owner to drain its runtime and exit successfully.
    /// Headed IPC owners do not implement this method: closing another app's
    /// engine behind its windows would leave that process unusable.
    pub const STOP_ENGINE: &str = "StopEngine";
    /// "Keep Commutator running after you quit": `{ keepRunningAfterQuit }`
    /// (the background engine's; this device's app only).
    pub const GET_BACKGROUND_SETTINGS: &str = "GetBackgroundSettings";
    pub const SET_BACKGROUND_SETTINGS: &str = "SetBackgroundSettings";
    /// A quitting app asks what's still working: `{ keepRunning, working }`.
    pub const QUIT_CHECK: &str = "QuitCheck";
    /// Whether the background engine runs an older binary than the one now
    /// installed at its path (an update or a rebuild it couldn't restart
    /// into while chats worked): `{ stale, working }`. `StopEngine` reloads.
    pub const ENGINE_RESTART_CHECK: &str = "EngineRestartCheck";
    /// The app quits with the setting off: the engine stops once nothing is
    /// pending; `{ stopWork: true }` stops the chats still working first.
    pub const APP_QUITTING: &str = "AppQuitting";
    pub const AUTH_STATUS: &str = "AuthStatus";
    // AuthRpc mutations (feature-inventory §2 AuthRpc; IPC-only).
    pub const SIGN_IN: &str = "SignIn";
    pub const SIGN_OUT: &str = "SignOut";
    /// Mint a one-time pair code for another of the account's machines to
    /// sign in with, no browser (`{code, expiresIn, server}`): the desktop's
    /// Add a server (the server's `POST /devices/pair`).
    pub const MINT_PAIR_CODE: &str = "MintPairCode";
    /// The account's devices as its server lists them (`GET /devices`,
    /// `{devices: [{id, name, kind, online, lastSeen, current}]}`): the
    /// desktop's Other devices, the servers Add a server paired among them.
    pub const LIST_ACCOUNT_DEVICES: &str = "ListAccountDevices";
    // Repos / worktrees / folders (ControlRpc, relay-forwardable).
    pub const LIST_REPOS: &str = "ListRepos";
    pub const ADD_REPO: &str = "AddRepo";
    pub const CLONE_REPO: &str = "CloneRepo";
    pub const CREATE_REPO: &str = "CreateRepo";
    pub const LIST_BRANCHES: &str = "ListBranches";
    pub const LIST_REFS: &str = "ListRefs";
    pub const LIST_GIT_HISTORY: &str = "ListGitHistory";
    /// Fuzzy commit-subject / SHA search over the complete public history.
    pub const SEARCH_GIT_HISTORY: &str = "SearchGitHistory";
    /// Resolve hosted profile images for a page of Git commit authors.
    pub const RESOLVE_GIT_AVATARS: &str = "ResolveGitAvatars";
    /// Update remote-tracking refs without changing HEAD, the index, or files.
    pub const FETCH_ALL: &str = "FetchAll";
    pub const SWITCH_REF: &str = "SwitchRef";
    pub const LIST_FOLDERS: &str = "ListFolders";
    pub const GET_WORKTREE_SETTINGS: &str = "GetWorktreeSettings";
    pub const SET_WORKTREE_SETTINGS: &str = "SetWorktreeSettings";
    /// Settings → Labs on a device ([`commutator_proto::LabsSettings`]); never an agent's.
    pub const GET_LABS_SETTINGS: &str = "GetLabsSettings";
    pub const SET_LABS_SETTINGS: &str = "SetLabsSettings";
    /// Guest links (Labs), on the chat's host: `{chatId}` →
    /// `{url, expiresAt, guestId}`, a link for one more person (one browser),
    /// alongside the chat's other guests'.
    pub const SHARE_CHAT_WITH_GUEST: &str = "ShareChatWithGuest";
    /// `{chatId}` → `{stopped}`: end every link of the chat now.
    pub const STOP_GUEST_SHARE: &str = "StopGuestShare";
    /// `{chatId, guestId}` → `{removed}`: end one person's link.
    pub const REMOVE_GUEST: &str = "RemoveGuest";
    /// `{chatId}`: the chat's share (`{shareId, guests, guestName, expiresAt,
    /// requests}`) or `null`, first as it stands, then on every change.
    pub const WATCH_GUEST_SHARE: &str = "WatchGuestShare";
    /// `{chatId, id, send}` → `{sent}`: send a guest's message as a queued
    /// message of the chat, or (`send: false`) dismiss it.
    pub const RESOLVE_GUEST_REQUEST: &str = "ResolveGuestRequest";
    /// `{chatId, on}` → `{autoSend, sent}`: the guest's messages go to the
    /// agent without Send; turning it on sends what was waiting.
    pub const SET_GUEST_AUTO_SEND: &str = "SetGuestAutoSend";
    /// `{}` → `{chatIds}`: this device's chats with a guest link now.
    pub const LIST_GUEST_SHARES: &str = "ListGuestShares";
    /// The device's browse roots: home plus mounted drives/volumes.
    pub const LIST_DRIVES: &str = "ListDrives";
    /// Folders under the host's home by name (new-project picker).
    pub const SEARCH_HOME_FOLDERS: &str = "SearchHomeFolders";
    /// The new-project picker closed: drop the host's home index if unpinned.
    pub const RELEASE_HOME_FOLDER_SEARCH: &str = "ReleaseHomeFolderSearch";
    /// Fuzzy relative-path search rooted in a known chat or space checkout.
    pub const SEARCH_FILES: &str = "SearchFiles";
    // Device-local workspace filesystem operations. All are relay-forwardable;
    // WatchWorkspaceFiles is the only streaming method in this group.
    pub const LIST_WORKSPACE_DIRECTORY: &str = "ListWorkspaceDirectory";
    pub const SEARCH_WORKSPACE_FILES: &str = "SearchWorkspaceFiles";
    /// Start or keep alive a workspace's search index (fire-and-forget warm).
    pub const WARM_WORKSPACE_SEARCH: &str = "WarmWorkspaceSearch";
    /// Plain-text search over a workspace's file contents.
    pub const SEARCH_WORKSPACE_CONTENT: &str = "SearchWorkspaceContent";
    pub const READ_WORKSPACE_IMAGE: &str = "ReadWorkspaceImage";
    pub const READ_WORKSPACE_FILE: &str = "ReadWorkspaceFile";
    pub const MOVE_WORKSPACE_ENTRY: &str = "MoveWorkspaceEntry";
    pub const DELETE_WORKSPACE_ENTRY: &str = "DeleteWorkspaceEntry";
    /// An empty file or folder at a new path (never replacing one).
    pub const CREATE_WORKSPACE_ENTRY: &str = "CreateWorkspaceEntry";
    pub const WRITE_WORKSPACE_FILE: &str = "WriteWorkspaceFile";
    pub const WATCH_WORKSPACE_FILES: &str = "WatchWorkspaceFiles";
    pub const CREATE_WORKTREE: &str = "CreateWorktree";
    pub const DELETE_WORKTREE: &str = "DeleteWorktree";
    // Project Actions are private state on the device that owns the project.
    pub const LIST_PROJECT_ACTIONS: &str = "ListProjectActions";
    pub const UPSERT_PROJECT_ACTION: &str = "UpsertProjectAction";
    pub const DELETE_PROJECT_ACTION: &str = "DeleteProjectAction";
    pub const RUN_PROJECT_ACTION: &str = "RunProjectAction";
    // Automations are private state of the engine that runs them (Settings →
    // Automations): each answers that device's `AutomationsSnapshot`.
    /// `{}` → `AutomationsSnapshot`.
    pub const LIST_AUTOMATIONS: &str = "ListAutomations";
    /// `{id?, automation: AutomationDraft}` → `AutomationsSnapshot`.
    pub const SAVE_AUTOMATION: &str = "SaveAutomation";
    /// `{id}` → `AutomationsSnapshot`.
    pub const DELETE_AUTOMATION: &str = "DeleteAutomation";
    /// `{id}` → `AutomationsSnapshot`: run it now (no precheck).
    pub const RUN_AUTOMATION: &str = "RunAutomation";
    // A chat's background processes (`Session::background_tasks`) live in
    // its host's runtime: `{chatId, taskId}`, relay-forwardable.
    pub const STOP_BACKGROUND_TASK: &str = "StopBackgroundTask";
    pub const READ_BACKGROUND_TASK_OUTPUT: &str = "ReadBackgroundTaskOutput";
    /// `{chatId, taskIds, waiting?}` → `{matched, unmatched}`: the agent says
    /// it waits on these of its background processes (or, `waiting` false,
    /// no longer), so its turn's end reads as a wait (Commutator's MCP
    /// `wait_on_background`). An agent's always names its own chat. Refused
    /// where the runtime doesn't wake its agent when the work ends. Local:
    /// an agent's MCP server dials its chat's host.
    pub const AWAIT_BACKGROUND: &str = "AwaitBackground";
    /// `{chatId}` → `{stopped}`: the person's Stop waiting: the processes the
    /// agent said it waits on no longer hold the chat (its background agents
    /// still do). Relay-forwardable, to the chat's host.
    pub const STOP_WAITING: &str = "StopWaiting";
    /// `{chatId, toolId, offset}` → `ToolOutputChunk`: one command's whole
    /// output, from the run journal of the device that ran it, redacted;
    /// relay-forwardable (target the chat's host).
    pub const READ_TOOL_OUTPUT: &str = "ReadToolOutput";
    // Terminals (ControlRpc, relay-forwardable; SubscribeTerminal streams).
    pub const OPEN_TERMINAL: &str = "OpenTerminal";
    pub const SUBSCRIBE_TERMINAL: &str = "SubscribeTerminal";
    pub const WRITE_TERMINAL: &str = "WriteTerminal";
    pub const RESIZE_TERMINAL: &str = "ResizeTerminal";
    pub const CLOSE_TERMINAL: &str = "CloseTerminal";
    /// Whether closing a terminal would end a program running in it.
    pub const TERMINAL_STATUS: &str = "TerminalStatus";
    /// `{command, cwd?, chatId?, timeoutMs?, background?}` → `RunOutcome`:
    /// one shell command run to its end on the target device (no PTY, no
    /// session), its output capped and its process group killed at the
    /// timeout; with `background`, → `CommandStatus` of one left running.
    /// Relay-forwardable, as are the three below (Commutator MCP's `run_command`,
    /// `command_output`, `stop_command`, `list_commands`).
    pub const RUN_COMMAND: &str = "RunCommand";
    /// `{id}` → `CommandStatus`: a background command's output since it was
    /// last read, and whether it still runs.
    pub const READ_COMMAND_OUTPUT: &str = "ReadCommandOutput";
    /// `{id}` → `CommandStatus`: stop a background command and all it started.
    pub const STOP_COMMAND: &str = "StopCommand";
    /// `{chatId?}` → `[CommandStatus]`: the background commands a chat started.
    pub const LIST_BACKGROUND_COMMANDS: &str = "ListBackgroundCommands";
    /// `{chatId}` → stream of `[CommandStatus]`: [`LIST_BACKGROUND_COMMANDS`]
    /// now and each time one starts or ends. The chat's host follows its
    /// agent's commands on other devices with it (its background band).
    pub const WATCH_BACKGROUND_COMMANDS: &str = "WatchBackgroundCommands";
    /// Checkout-diff stream for the target device's chats (DataRpc,
    /// relay-forwardable — diffs are produced where the checkout lives).
    pub const WATCH_CHECKOUT_DIFFS: &str = "WatchCheckoutDiffs";
    pub const WATCH_WORKSPACE_GIT_STATUS: &str = "WatchWorkspaceGitStatus";
    /// Current pull request for one checkout, resolved on the checkout's host device.
    pub const WATCH_CHECKOUT_CHANGE_REQUEST: &str = "WatchCheckoutChangeRequest";
    /// One page of a repository's pull requests (`filter`, `state`: open
    /// unless given, `after` cursor), with the total count.
    pub const LIST_CHANGE_REQUEST_PAGE: &str = "ListChangeRequestPage";
    /// Resolve a selected checkout through local Git metadata only.
    pub const GET_CHANGE_REQUEST_REPOSITORY: &str = "GetChangeRequestRepository";
    pub const GET_CHANGE_REQUEST: &str = "GetChangeRequest";
    pub const POST_CHANGE_REQUEST_COMMENT: &str = "PostChangeRequestComment";
    /// `{url, path, line, side: "LEFT" | "RIGHT", commitId, body}` → the
    /// comment: a new review thread on one line of the changes.
    pub const POST_CHANGE_REQUEST_REVIEW_COMMENT: &str = "PostChangeRequestReviewComment";
    /// `{url, thread, body}` → the comment: a reply in a review thread.
    pub const REPLY_CHANGE_REQUEST_THREAD: &str = "ReplyChangeRequestThread";
    /// `{url, thread, resolved}` → `{resolved}`: a review thread resolved or
    /// opened again.
    pub const RESOLVE_CHANGE_REQUEST_THREAD: &str = "ResolveChangeRequestThread";
    pub const GET_CHANGE_REQUEST_DIFF: &str = "GetChangeRequestDiff";
    /// One file of a pull request at a revision, base64 (`{url, path, ref}`):
    /// an image's preview in the diff.
    pub const GET_CHANGE_REQUEST_FILE: &str = "GetChangeRequestFile";
    /// `{url, action: "approve" | "merge" | "disableAutoMerge" | "ready" |
    /// "close" | "reopen", method?: "squash" | "merge" | "rebase", auto?}` →
    /// `{}`. A refusal is `Failed` with GitHub's reason.
    pub const ACT_ON_CHANGE_REQUEST: &str = "ActOnChangeRequest";
    /// `{chatId, url, watch}` → `{watching: [url]}`: wake that chat on this
    /// engine when the PR needs it (`watch: true`), or stop.
    pub const SET_CHANGE_REQUEST_WATCH: &str = "SetChangeRequestWatch";
    pub const GET_CHECKOUT_DIFF: &str = "GetCheckoutDiff";
    /// Permanently restore one chat-owned checkout to its current HEAD and
    /// remove only its untracked, non-ignored paths.
    pub const DISCARD_WORKING_TREE: &str = "DiscardWorkingTree";
    pub const GET_CHECKOUT_FILE_DIFF_TEXT: &str = "GetCheckoutFileDiffText";
    /// `{chatId}` → `{checkpoints}`: a chat's per-turn git checkpoints
    /// (`commutator_proto::checkpoints`), oldest first.
    pub const LIST_CHECKPOINTS: &str = "ListCheckpoints";
    /// `{chatId, from, to?}` → `CheckoutDiff`: checkpoint to checkpoint, or
    /// to the current working tree.
    pub const GET_CHECKPOINT_DIFF: &str = "GetCheckpointDiff";
    /// `{chatId, checkpointId}` → `{restored, before, filesRestored,
    /// filesDeleted}`: the chat's working tree set back to a checkpoint.
    /// Refused while an agent is active in that working tree.
    pub const ROLLBACK_TO_CHECKPOINT: &str = "RollbackToCheckpoint";
    // Agent accounts (ControlRpc, relay-forwardable — CLI logins are per-device).
    pub const LIST_AGENT_ACCOUNTS: &str = "ListAgentAccounts";
    pub const ACTIVATE_AGENT_ACCOUNT: &str = "ActivateAgentAccount";
    pub const FORGET_AGENT_ACCOUNT: &str = "ForgetAgentAccount";
    /// `{harness, provider, key}`: an API key for one model provider of an
    /// agent that keeps a login per provider (Pi, OpenCode, Hermes), checked
    /// with the provider and stored as the agent's own CLI stores it. This
    /// device's own IPC only ([`local_only`]): never forwarded to, or
    /// accepted from, another device — the key goes nowhere but its agent's
    /// store and its provider. Answers the snapshot (keys shown by their
    /// last four characters).
    pub const ADD_AGENT_API_KEY: &str = "AddAgentApiKey";
    /// `{harness, accountId, name}`: an API key's name (no secret: it
    /// travels to the device that holds the key like any account action).
    /// An empty name restores its default ("OpenRouter ···a1b2").
    pub const RENAME_AGENT_ACCOUNT: &str = "RenameAgentAccount";
    pub const START_AGENT_LOGIN: &str = "StartAgentLogin";
    /// `{loginId, requesterDeviceId, path}`: replay a sign-in's browser
    /// callback the requesting device caught on its own loopback (a phone
    /// signing a computer's agent in). Answers `{status, location?}`.
    pub const RELAY_AGENT_LOGIN_CALLBACK: &str = "RelayAgentLoginCallback";
    pub const COMPLETE_AGENT_LOGIN: &str = "CompleteAgentLogin";
    pub const POLL_AGENT_LOGIN: &str = "PollAgentLogin";
    pub const CANCEL_AGENT_LOGIN: &str = "CancelAgentLogin";
    pub const CONSUME_CODEX_RESET_CREDIT: &str = "ConsumeCodexResetCredit";
    // Uploads / attachments (ControlRpc, relay-forwardable — target the chat's host device).
    pub const UPLOAD_CHUNK: &str = "UploadChunk";
    pub const UPLOAD_COMMIT: &str = "UploadCommit";
    pub const READ_ATTACHMENT_CHUNK: &str = "ReadAttachmentChunk";
    /// One chunk of an image an agent's reply names in Markdown
    /// (`![alt](path)`), read only from inside that chat's working folder.
    pub const READ_CHAT_IMAGE_CHUNK: &str = "ReadChatImageChunk";
    /// Store an agent's HTML page and show it inline in that chat's live
    /// turn (`show_visual`). Local only: the calling agent runs on this device.
    pub const PUBLISH_VISUAL: &str = "PublishVisual";
    /// Store an image file an agent shows and fold it into that chat's live
    /// turn as an image part (`show_image`). Local only, like `PublishVisual`.
    pub const PUBLISH_IMAGE: &str = "PublishImage";
    /// Phone Home Screen widgets (Labs), kept by the engine of the device
    /// the agent runs on. `{chatId, id?, title, elements}` → the saved
    /// `PhoneWidget`, shown in that chat's live turn: a new one without
    /// `id`, else that one's content replaced.
    pub const SET_PHONE_WIDGET: &str = "SetPhoneWidget";
    /// `{id}` → `{id}`.
    pub const DELETE_PHONE_WIDGET: &str = "DeletePhoneWidget";
    /// `{}` → this device's `[PhoneWidget]`.
    pub const LIST_PHONE_WIDGETS: &str = "ListPhoneWidgets";
    /// `{ownOnly?}` → a stream of `[PhoneWidget]`: this device's and (unless
    /// `ownOnly`) the account's other machines' it mirrors.
    pub const WATCH_PHONE_WIDGETS: &str = "WatchPhoneWidgets";
    /// The person's checks and counts on a phone: `PhoneWidgetEdits`
    /// (`targetDeviceId`: the widget's device) → `{applied}`. Never an
    /// agent's.
    pub const APPLY_PHONE_WIDGET_EDITS: &str = "ApplyPhoneWidgetEdits";
    /// The person tapped a prompt or task button: `PhoneWidgetTap`
    /// (`targetDeviceId`: the widget's device) → `{chatId?}`, the chat a
    /// prompt went to. The engine reads the action off the widget it keeps.
    /// Never an agent's.
    pub const TAP_PHONE_WIDGET: &str = "TapPhoneWidget";
    /// An agent asks the person for a credential in its chat's live turn
    /// (`request_secret`): `{chatId, label, reason, url?, fields?,
    /// timeoutSecs?}` → `{id}`. The answer, sealed to this device, comes
    /// through the chat's command ledger (`answerSecret`).
    pub const REQUEST_SECRET: &str = "RequestSecret";
    /// `{chatId, id}` → `{status, files?, values?}`: what the agent polls.
    pub const GET_SECRET_REQUEST: &str = "GetSecretRequest";
    /// An agent's call on its chat's browser tabs (`{chatId, request}` →
    /// the app's answer): the engine hands it to the app watching
    /// [`WATCH_BROWSER_REQUESTS`] and waits for its [`BROWSER_REPLY`].
    pub const BROWSER_CALL: &str = "BrowserCall";
    /// The app's side: a stream of `{id, chatId, request}` to carry out.
    pub const WATCH_BROWSER_REQUESTS: &str = "WatchBrowserRequests";
    /// `{id, ok}` or `{id, error}`: the app's answer to a request.
    pub const BROWSER_REPLY: &str = "BrowserReply";
    /// Lazy full-tool-output fetch from the R2 sidecar by doc-resident ref
    /// (chat2-sync A3). Edge-direct from any device — never relay-forwarded.
    pub const FETCH_TOOL_BLOB: &str = "FetchToolBlob";
    // Updates (ControlRpc, relay-forwardable — a device reports/applies its own
    // binary's update). Stream: current UpdateStatus, then every change.
    pub const UPDATE_STATUS: &str = "UpdateStatus";
    /// Download + apply the newest release on the target device (symlink-managed
    /// installs; the service restart is scheduled after the reply flushes).
    pub const APPLY_UPDATE: &str = "ApplyUpdate";
    /// Device-local agent CLI update lifecycle. The stream emits the complete
    /// ordered status list initially and after every transition.
    pub const WATCH_HARNESS_UPDATES: &str = "WatchHarnessUpdates";
    pub const CHECK_HARNESS_UPDATES: &str = "CheckHarnessUpdates";
    pub const APPLY_HARNESS_UPDATE: &str = "ApplyHarnessUpdate";
    pub const CANCEL_HARNESS_UPDATE: &str = "CancelHarnessUpdate";
    pub const DISMISS_HARNESS_UPDATE: &str = "DismissHarnessUpdate";
    pub const SET_HARNESS_UPDATE_POLICY: &str = "SetHarnessUpdatePolicy";
    /// `{source, title, body, session?}` → `{outcome: "posted" | "off" |
    /// "held" | "paced" | "unavailable"}`: a banner asked for,
    /// shown as the engine's own are, under the same Settings, at most a few
    /// a minute for each `source`; clicking it opens `session`.
    pub const POST_NOTIFICATION: &str = "PostNotification";

    // ── Managed MCP servers ──────────────────────────────────────────────────
    pub const WATCH_MCP_SERVERS: &str = "WatchMcpServers";
    pub const LIST_MCP_SERVERS: &str = "ListMcpServers";
    pub const UPSERT_MCP_SERVER: &str = "UpsertMcpServer";
    pub const SET_MCP_SERVER_ENABLED: &str = "SetMcpServerEnabled";
    pub const DELETE_MCP_SERVER: &str = "DeleteMcpServer";
    pub const START_MCP_AUTH: &str = "StartMcpAuth";
    /// An agent asks for a change to the MCP servers; it waits for the
    /// person (`ResolveMcpRequest`, this device's app alone).
    pub const REQUEST_MCP_CHANGE: &str = "RequestMcpChange";
    pub const GET_MCP_REQUEST: &str = "GetMcpRequest";
    pub const RESOLVE_MCP_REQUEST: &str = "ResolveMcpRequest";
    pub const POLL_MCP_AUTH: &str = "PollMcpAuth";
    pub const CANCEL_MCP_AUTH: &str = "CancelMcpAuth";
    pub const DISCONNECT_MCP_AUTH: &str = "DisconnectMcpAuth";
    pub const REFRESH_MCP_SERVERS: &str = "RefreshMcpServers";
}

/// Methods answered only over this device's own local IPC, never to a peer
/// device through the device-room relay ([`HostRelay`] refuses them): they
/// hand the caller this device's credentials.
pub fn local_only(method: &str) -> bool {
    matches!(
        method,
        // This device's background engine: whether it outlives its app.
        methods::GET_BACKGROUND_SETTINGS
            | methods::SET_BACKGROUND_SETTINGS
            | methods::QUIT_CHECK
            | methods::ENGINE_RESTART_CHECK
            | methods::APP_QUITTING
            // An API key typed into this device's app: stored here alone.
            | methods::ADD_AGENT_API_KEY
            | methods::POST_NOTIFICATION
            // This device's own app window holds the browser tabs.
            | methods::BROWSER_CALL
            | methods::WATCH_BROWSER_REQUESTS
            | methods::BROWSER_REPLY
            // Which server and account this machine signs in to.
            | methods::SIGN_IN
            // Managed MCP server mutations and OAuth flows carry secrets or
            // drive loopback auth callbacks: never cross the peer relay.
            | methods::UPSERT_MCP_SERVER
            | methods::SET_MCP_SERVER_ENABLED
            | methods::DELETE_MCP_SERVER
            | methods::START_MCP_AUTH
            | methods::POLL_MCP_AUTH
            | methods::CANCEL_MCP_AUTH
            | methods::DISCONNECT_MCP_AUTH
            // A secret request's answer is opened, and its files read, on
            // the chat's host alone.
            | methods::REQUEST_SECRET
            | methods::GET_SECRET_REQUEST
            // What an agent asks for is this device's to answer, here.
            | methods::REQUEST_MCP_CHANGE
            | methods::GET_MCP_REQUEST
            | methods::RESOLVE_MCP_REQUEST
            // A pair code signs a new machine into this account.
            | methods::MINT_PAIR_CODE
            | methods::LIST_ACCOUNT_DEVICES
    )
}

/// Methods a peer device may not have answered here even though they're
/// relay-forwardable.
pub fn peer_refused(method: &str, _params: &serde_json::Value) -> bool {
    local_only(method)
}

/// The methods an agent's `commutator mcp` server may call with the
/// agent-scoped IPC token: what its tools need and nothing that grants
/// power. An allow-list, so a method added later stays the app's until
/// it's listed here. Never here: updating (the engine's and harnesses'),
/// credentials (`AccessToken`, sign-in, `StepUp`, `DeleteAccount`),
/// terminals, files, vault and agent logins, and a command's whole output
/// (`ReadToolOutput`: an agent reads a chat as its doc keeps it).
/// Running a command (`RunCommand`, on any of the person's devices) is
/// here, and the engine allows it only to an agent whose chat runs with
/// full access (its agent gate).
pub fn agent_allowed(method: &str) -> bool {
    matches!(
        method,
        // Discovery.
        methods::ENGINE_INFO
            | methods::LOCAL_DEVICE
            | methods::WATCH_DEVICES
            | methods::DEVICE_STATS
            | methods::WATCH_SPACES
            | methods::WATCH_CHATS
            | methods::WATCH_SESSIONS
            | methods::WATCH_DOC_MESSAGES
            | methods::LIST_HARNESSES
            | methods::LIST_MODELS
            | methods::LIST_AGENT_ACCOUNTS
            // Chats: create, message, steer, archive (`Mutate`).
            | methods::MUTATE
            | methods::QUEUE_MESSAGE
            | methods::QUEUE_COMMAND
            // Showing the person something in the calling chat.
            | methods::PUBLISH_VISUAL
            | methods::PUBLISH_IMAGE
            // Phone Home Screen widgets (Labs): set from the calling chat.
            | methods::SET_PHONE_WIDGET
            | methods::DELETE_PHONE_WIDGET
            | methods::LIST_PHONE_WIDGETS
            // Driving the calling chat's browser tabs in the app.
            | methods::BROWSER_CALL
            // Saying what the calling chat's agent waits on.
            | methods::AWAIT_BACKGROUND
            // Commands on any of the person's devices (Commutator MCP's
            // run_command & co.): full access only (the engine's agent gate).
            | methods::RUN_COMMAND
            | methods::READ_COMMAND_OUTPUT
            | methods::STOP_COMMAND
            | methods::LIST_BACKGROUND_COMMANDS
            // Project Actions (Commutator MCP's *_project_action); changing
            // one is full access only, as a saved command runs as the person.
            | methods::LIST_PROJECT_ACTIONS
            | methods::UPSERT_PROJECT_ACTION
            | methods::DELETE_PROJECT_ACTION
            // A worktree for a new chat (Commutator MCP's create_chat
            // worktree): full access only, as it runs the project's setup
            // Action as the person.
            | methods::CREATE_WORKTREE
            // MCP servers: reading them (no secret is in the list), and
            // asking for a change, which waits for the person (only this
            // device's app answers it: `ResolveMcpRequest` isn't here).
            | methods::LIST_MCP_SERVERS
            | methods::REQUEST_MCP_CHANGE
            | methods::GET_MCP_REQUEST
            // Asking the person for a credential in the calling chat, and
            // reading how it went (the person answers: `answerSecret` is
            // refused to agents by the engine's agent gate).
            | methods::REQUEST_SECRET
            | methods::GET_SECRET_REQUEST
    )
}

/// Stable capability error codes transported without provider stderr.
pub mod capability_errors {
    pub const PULL_REQUESTS_CLI_UNAVAILABLE: &str = "pull_requests.cli_unavailable";
    pub const PULL_REQUESTS_AUTHENTICATION: &str = "pull_requests.authentication";
    pub const PULL_REQUESTS_RATE_LIMITED: &str = "pull_requests.rate_limited";
    pub const PULL_REQUESTS_TIMEOUT: &str = "pull_requests.timeout";
    pub const PULL_REQUESTS_DECODE: &str = "pull_requests.decode";
    pub const PULL_REQUESTS_COMMAND_FAILED: &str = "pull_requests.command_failed";
    /// The checkout's remote is neither GitHub nor GitLab.
    pub const PULL_REQUESTS_UNSUPPORTED: &str = "pull_requests.unsupported";
    /// `ReadToolOutput`: the host's journal doesn't hold that command (an
    /// old chat, or one whose journal is gone).
    pub const TOOL_OUTPUT_UNAVAILABLE: &str = "tool_output.unavailable";
    /// `ReadToolOutput`: the command has no result yet.
    pub const TOOL_OUTPUT_NOT_FINISHED: &str = "tool_output.not_finished";
    /// `GetSecretRequest`: the engine holds no such request (it restarted).
    pub const SECRET_REQUEST_UNKNOWN: &str = "secret_request.unknown";
}

#[derive(Debug, thiserror::Error)]
pub enum RpcError {
    #[error("unknown method: {0}")]
    UnknownMethod(String),
    #[error("bad params: {0}")]
    BadParams(String),
    /// Stable machine-readable capability failure preserved across transports.
    #[error("capability error: {0}")]
    Capability(String),
    #[error("{0}")]
    Failed(String),
    #[error("transport: {0}")]
    Transport(String),
    #[error("connection closed")]
    Closed,
}

/// A client-originated frame.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClientFrame {
    pub id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    #[serde(default, skip_serializing_if = "serde_json::Value::is_null")]
    pub params: serde_json::Value,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cancel: bool,
}

/// A server-originated frame. Exactly one of `ok` / `err` / `item` / `done` is meaningful.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ServerFrame {
    pub id: u64,
    /// `"ok": null` is a reply whose value is `null` (for example an absent
    /// `Option`), distinct from a frame without `ok`.
    #[serde(
        default,
        deserialize_with = "present_value",
        skip_serializing_if = "Option::is_none"
    )]
    pub ok: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub err: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub done: bool,
}

fn present_value<'de, D>(deserializer: D) -> Result<Option<serde_json::Value>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    serde_json::Value::deserialize(deserializer).map(Some)
}

/// What a service returns for one invocation.
pub enum RpcReply {
    /// Unary response — sent as `{id, ok}`.
    Value(serde_json::Value),
    /// Stream — each item sent as `{id, item}`, then `{id, done: true}` when it ends.
    Stream(BoxStream<'static, serde_json::Value>),
}

impl RpcReply {
    /// Serialize a value into a unary reply.
    pub fn value<T: Serialize>(value: &T) -> Result<Self, RpcError> {
        serde_json::to_value(value)
            .map(RpcReply::Value)
            .map_err(|e| RpcError::Failed(format!("serialize response: {e}")))
    }
}

/// Server-side dispatch: one implementation serves every transport.
#[async_trait]
pub trait RpcService: Send + Sync + 'static {
    async fn handle(&self, method: &str, params: serde_json::Value) -> Result<RpcReply, RpcError>;
}

/// Deserialize typed params out of the envelope's `params` value.
pub fn parse_params<T: serde::de::DeserializeOwned>(
    params: serde_json::Value,
) -> Result<T, RpcError> {
    serde_json::from_value(params).map_err(|e| RpcError::BadParams(e.to_string()))
}

/// Spawn an in-memory server for `service` and return a connected client.
/// Same envelopes, same dispatch loop as the WebSocket path — the in-process UI
/// transport (ARCHITECTURE §1 "zero serialization shortcuts").
pub fn memory_client(service: Arc<dyn RpcService>) -> RpcClient {
    let (client_out, server_in) = tokio::sync::mpsc::channel::<String>(256);
    let (server_out, client_in) = tokio::sync::mpsc::channel::<String>(256);
    tokio::spawn(serve_connection(service, server_out, server_in));
    RpcClient::new(client_out, client_in)
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::StreamExt;
    use std::sync::Mutex;

    struct TestService;

    struct CancelAwareService {
        dropped: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    }

    struct DropSignal(Option<tokio::sync::oneshot::Sender<()>>);

    impl Drop for DropSignal {
        fn drop(&mut self) {
            if let Some(dropped) = self.0.take() {
                let _ = dropped.send(());
            }
        }
    }

    #[async_trait]
    impl RpcService for CancelAwareService {
        async fn handle(
            &self,
            method: &str,
            _params: serde_json::Value,
        ) -> Result<RpcReply, RpcError> {
            if !matches!(
                method,
                methods::WATCH_CHECKOUT_CHANGE_REQUEST | methods::WATCH_HARNESS_UPDATES | "Silent"
            ) {
                return Err(RpcError::UnknownMethod(method.into()));
            }
            let guard = DropSignal(self.dropped.lock().unwrap().take());
            let stream = futures::stream::unfold(guard, |guard| async move {
                let item = std::future::pending::<Option<(serde_json::Value, DropSignal)>>().await;
                drop(guard);
                item
            });
            if method == methods::WATCH_HARNESS_UPDATES {
                // Update watches send an initial status snapshot, then may stay
                // quiet indefinitely. Legacy peers do not send a readiness frame.
                return Ok(RpcReply::Stream(
                    futures::stream::once(async { serde_json::json!([]) })
                        .chain(stream)
                        .boxed(),
                ));
            }
            Ok(RpcReply::Stream(stream.boxed()))
        }
    }

    #[async_trait]
    impl RpcService for TestService {
        async fn handle(
            &self,
            method: &str,
            params: serde_json::Value,
        ) -> Result<RpcReply, RpcError> {
            match method {
                "Echo" => Ok(RpcReply::Value(params)),
                "Count" => {
                    let n = params.get("n").and_then(|v| v.as_u64()).unwrap_or(0);
                    Ok(RpcReply::Stream(
                        futures::stream::iter((0..n).map(|i| serde_json::json!(i))).boxed(),
                    ))
                }
                "Never" => Ok(RpcReply::Stream(futures::stream::pending().boxed())),
                "Boom" => Err(RpcError::Failed("boom".into())),
                "Capability" => Err(RpcError::Capability(
                    capability_errors::PULL_REQUESTS_AUTHENTICATION.into(),
                )),
                other => Err(RpcError::UnknownMethod(other.into())),
            }
        }
    }

    #[tokio::test]
    async fn memory_call_stream_and_error() {
        let client = memory_client(Arc::new(TestService));

        let echoed = client
            .call("Echo", serde_json::json!({"x": 1}))
            .await
            .unwrap();
        assert_eq!(echoed, serde_json::json!({"x": 1}));

        let mut items = client
            .subscribe("Count", serde_json::json!({"n": 3}))
            .await
            .unwrap();
        let mut seen = Vec::new();
        while let Some(v) = items.recv().await {
            seen.push(v);
        }
        assert_eq!(
            seen,
            vec![
                serde_json::json!(0),
                serde_json::json!(1),
                serde_json::json!(2)
            ]
        );

        let err = client
            .call("Boom", serde_json::Value::Null)
            .await
            .unwrap_err();
        assert!(matches!(err, RpcError::Failed(m) if m == "boom"));

        let err = client
            .call("Capability", serde_json::Value::Null)
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            RpcError::Capability(code)
                if code == capability_errors::PULL_REQUESTS_AUTHENTICATION
        ));
    }

    #[tokio::test]
    async fn checked_stream_acknowledges_support_and_preserves_unknown_method() {
        let client = memory_client(Arc::new(TestService));

        let mut items = client
            .subscribe_checked("Count", serde_json::json!({"n": 1}))
            .await
            .unwrap();
        assert_eq!(items.recv().await, Some(serde_json::json!(0)));
        assert_eq!(items.recv().await, None);

        let error = match client
            .subscribe_checked("FutureStream", serde_json::Value::Null)
            .await
        {
            Ok(_) => panic!("old service must reject unknown stream"),
            Err(error) => error,
        };
        assert!(matches!(error, RpcError::UnknownMethod(method) if method == "FutureStream"));
    }

    #[tokio::test]
    async fn dropping_checked_subscription_cancels_pending_server_stream() {
        let (dropped_tx, dropped_rx) = tokio::sync::oneshot::channel();
        let client = memory_client(Arc::new(CancelAwareService {
            dropped: Mutex::new(Some(dropped_tx)),
        }));
        let stream = client
            .subscribe_checked(
                methods::WATCH_CHECKOUT_CHANGE_REQUEST,
                serde_json::Value::Null,
            )
            .await
            .unwrap();

        drop(stream);

        tokio::time::timeout(std::time::Duration::from_secs(1), dropped_rx)
            .await
            .expect("server stream cancelled")
            .expect("drop signal");
    }

    #[tokio::test]
    async fn scoped_subscription_returns_before_first_item_and_cancels_silence() {
        let (dropped_tx, dropped_rx) = tokio::sync::oneshot::channel();
        let service = Arc::new(CancelAwareService {
            dropped: Mutex::new(Some(dropped_tx)),
        });
        let client = memory_client(service.clone());
        let stream = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            client.subscribe_scoped("Silent", serde_json::Value::Null),
        )
        .await
        .unwrap()
        .unwrap();
        while service.dropped.lock().unwrap().is_some() {
            tokio::task::yield_now().await;
        }
        drop(stream);
        tokio::time::timeout(std::time::Duration::from_secs(1), dropped_rx)
            .await
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn dropping_one_device_update_watch_preserves_the_other() {
        let (first_tx, first_rx) = tokio::sync::oneshot::channel();
        let (second_tx, mut second_rx) = tokio::sync::oneshot::channel();
        let first = memory_client(Arc::new(CancelAwareService {
            dropped: Mutex::new(Some(first_tx)),
        }));
        let second = memory_client(Arc::new(CancelAwareService {
            dropped: Mutex::new(Some(second_tx)),
        }));
        let first_watch = first
            .subscribe_checked(methods::WATCH_HARNESS_UPDATES, serde_json::Value::Null)
            .await
            .unwrap();
        let second_watch = second
            .subscribe_checked(methods::WATCH_HARNESS_UPDATES, serde_json::Value::Null)
            .await
            .unwrap();

        drop(first_watch);
        tokio::time::timeout(std::time::Duration::from_secs(1), first_rx)
            .await
            .expect("first device's quiet stream cancelled")
            .expect("first drop signal");
        assert!(matches!(
            second_rx.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Empty)
        ));

        drop(second_watch);
        tokio::time::timeout(std::time::Duration::from_secs(1), second_rx)
            .await
            .expect("second device's quiet stream cancelled")
            .expect("second drop signal");
    }

    #[tokio::test]
    async fn unary_null_reply_resolves_the_call() {
        let client = memory_client(Arc::new(TestService));
        let reply = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            client.call("Echo", serde_json::Value::Null),
        )
        .await
        .expect("a null reply is a reply")
        .unwrap();
        assert_eq!(reply, serde_json::Value::Null);
        let frame: ServerFrame = serde_json::from_str(r#"{"id":1,"ok":null}"#).unwrap();
        assert_eq!(frame.ok, Some(serde_json::Value::Null));
        let frame: ServerFrame = serde_json::from_str(r#"{"id":1,"done":true}"#).unwrap();
        assert_eq!(frame.ok, None);
    }

    /// Serve `TestService` on an ephemeral port behind `token`.
    async fn serve_test(token: &str) -> u16 {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(serve_ws_listener(
            listener,
            Arc::new(TestService),
            token.to_string(),
        ));
        port
    }

    #[tokio::test]
    async fn websocket_round_trip() {
        let token = ipc_auth::generate_token().unwrap();
        let port = serve_test(&token).await;

        let client = connect_ws(&format!("ws://127.0.0.1:{port}"), Some(&token))
            .await
            .unwrap();
        let echoed = client
            .call("Echo", serde_json::json!("hello"))
            .await
            .unwrap();
        assert_eq!(echoed, serde_json::json!("hello"));

        let mut items = client
            .subscribe("Count", serde_json::json!({"n": 2}))
            .await
            .unwrap();
        assert_eq!(items.recv().await, Some(serde_json::json!(0)));
        assert_eq!(items.recv().await, Some(serde_json::json!(1)));
        assert_eq!(items.recv().await, None);
    }

    /// A reply past tungstenite's default 16 MiB frame cap (a long chat's
    /// transcript watch) must arrive, not drop the connection.
    #[tokio::test]
    async fn websocket_carries_messages_past_the_default_frame_cap() {
        let token = ipc_auth::generate_token().unwrap();
        let port = serve_test(&token).await;
        // Multi-byte chars so fragment boundaries land mid-codepoint.
        let big = "é".repeat(9_500_000);

        let client = connect_ws(&format!("ws://127.0.0.1:{port}"), Some(&token))
            .await
            .unwrap();
        let echoed = client.call("Echo", serde_json::json!(big)).await.unwrap();
        assert_eq!(echoed.as_str().map(str::len), Some(big.len()));
        assert_eq!(client.close_reason(), None);

        // A peer still on tungstenite's default limits (an older app build)
        // reassembles the fragmented reply too.
        use futures::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};
        let mut req = format!("ws://127.0.0.1:{port}")
            .into_client_request()
            .unwrap();
        req.headers_mut()
            .insert("authorization", format!("Bearer {token}").parse().unwrap());
        let (mut legacy, _) = tokio_tungstenite::connect_async(req).await.unwrap();
        let request = serde_json::to_string(&ClientFrame {
            id: 1,
            method: Some("Echo".into()),
            params: serde_json::json!(big),
            cancel: false,
        })
        .unwrap();
        // It sends one unfragmented frame past 16 MiB: the raised cap takes it.
        assert!(request.len() > 16 << 20);
        legacy.send(Message::Text(request)).await.unwrap();
        let reply = loop {
            match legacy.next().await.unwrap().unwrap() {
                Message::Text(text) => break text,
                _ => continue,
            }
        };
        let frame: ServerFrame = serde_json::from_str(&reply).unwrap();
        assert_eq!(
            frame.ok.and_then(|v| v.as_str().map(str::len)),
            Some(big.len())
        );
    }

    /// Raw handshake status for a dial with the given headers (`None` = served).
    async fn handshake_status(port: u16, headers: &[(&str, &str)]) -> Option<u16> {
        use tokio_tungstenite::tungstenite::client::IntoClientRequest;
        let mut req = format!("ws://127.0.0.1:{port}")
            .into_client_request()
            .unwrap();
        for (name, value) in headers {
            req.headers_mut().insert(
                tokio_tungstenite::tungstenite::http::HeaderName::from_bytes(name.as_bytes())
                    .unwrap(),
                value.parse().unwrap(),
            );
        }
        match tokio_tungstenite::connect_async(req).await {
            Ok(_) => None,
            Err(tokio_tungstenite::tungstenite::Error::Http(response)) => {
                Some(response.status().as_u16())
            }
            Err(other) => panic!("unexpected handshake failure: {other}"),
        }
    }

    #[tokio::test]
    async fn handshake_with_origin_header_is_rejected() {
        let token = ipc_auth::generate_token().unwrap();
        let port = serve_test(&token).await;
        let bearer = format!("Bearer {token}");

        // A browser page opening ws://127.0.0.1:{port} always sends Origin;
        // the server must refuse the handshake before serving any RPC — even
        // when the bearer is right.
        assert_eq!(
            handshake_status(
                port,
                &[
                    ("origin", "https://evil.example"),
                    ("authorization", &bearer)
                ]
            )
            .await,
            Some(403),
            "handshake carrying an Origin header must be rejected"
        );

        // A native viewport (no Origin) still connects and can call RPC — the
        // reject must not be a blanket denial.
        let client = connect_ws(&format!("ws://127.0.0.1:{port}"), Some(&token))
            .await
            .unwrap();
        let echoed = client.call("Echo", serde_json::json!("ok")).await.unwrap();
        assert_eq!(echoed, serde_json::json!("ok"));
    }

    /// Answers every method with the caller it ran as.
    struct WhoAsked;
    #[async_trait]
    impl RpcService for WhoAsked {
        async fn handle(&self, _method: &str, _params: serde_json::Value) -> Result<RpcReply, RpcError> {
            Ok(RpcReply::Value(serde_json::json!(format!("{:?}", crate::caller()))))
        }
    }

    /// R6/R16: the agent-scoped token (what `commutator mcp` holds) reaches its
    /// tools' methods as an agent, and nothing that decides, signs, updates
    /// or hands out credentials; the full token still reaches everything.
    #[tokio::test]
    async fn the_agent_token_refuses_everything_that_grants_power() {
        let tokens = ipc_auth::IpcTokens::generate().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(serve_ws_listener_scoped(listener, Arc::new(WhoAsked), tokens.clone()));
        let url = format!("ws://127.0.0.1:{port}");

        let agent = connect_ws(&url, Some(&tokens.agent)).await.unwrap();
        for method in [
            methods::APPLY_UPDATE,
            methods::SIGN_IN,
            methods::SIGN_OUT,
            methods::OPEN_TERMINAL,
            methods::WRITE_TERMINAL,
            methods::WRITE_WORKSPACE_FILE,
            methods::READ_TOOL_OUTPUT,
        ] {
            assert!(!agent_allowed(method), "{method}");
            match agent.call(method, serde_json::json!({})).await {
                Err(RpcError::Failed(message)) => assert!(message.contains("isn't open to agents"), "{method}: {message}"),
                other => panic!("an agent reached {method}: {other:?}"),
            }
        }
        // A command reaches the engine as the agent's, which runs it only
        // for a chat with full access.
        let asked = agent
            .call(methods::RUN_COMMAND, serde_json::json!({}))
            .await
            .unwrap();
        assert!(asked.as_str().unwrap().starts_with("Agent"), "{asked}");

        let app = connect_ws(&url, Some(&tokens.full)).await.unwrap();
        for method in [methods::SIGN_IN] {
            let asked = app.call(method, serde_json::json!({})).await.unwrap();
            assert_eq!(asked, serde_json::json!("Local"), "{method}");
        }
    }

    /// Credentials stay this device's.
    #[test]
    fn managed_mcp_server_mutations_and_auth_are_local_only_and_never_agent_allowed() {
        for method in [
            methods::UPSERT_MCP_SERVER,
            methods::SET_MCP_SERVER_ENABLED,
            methods::DELETE_MCP_SERVER,
            methods::START_MCP_AUTH,
            methods::POLL_MCP_AUTH,
            methods::CANCEL_MCP_AUTH,
            methods::DISCONNECT_MCP_AUTH,
        ] {
            assert!(local_only(method), "{method}");
            assert!(peer_refused(method, &serde_json::Value::Null), "{method}");
            assert!(!agent_allowed(method), "{method}");
        }
        for method in [methods::WATCH_MCP_SERVERS, methods::REFRESH_MCP_SERVERS] {
            assert!(!local_only(method), "{method}");
            assert!(!agent_allowed(method), "{method}");
        }
        // An agent reads the (secret-free) list, and asks; the person answers,
        // in this device's app alone.
        assert!(!local_only(methods::LIST_MCP_SERVERS));
        assert!(agent_allowed(methods::LIST_MCP_SERVERS));
        for method in [methods::REQUEST_MCP_CHANGE, methods::GET_MCP_REQUEST] {
            assert!(local_only(method), "{method}");
            assert!(agent_allowed(method), "{method}");
        }
        assert!(local_only(methods::RESOLVE_MCP_REQUEST));
        assert!(peer_refused(methods::RESOLVE_MCP_REQUEST, &serde_json::Value::Null));
        assert!(!agent_allowed(methods::RESOLVE_MCP_REQUEST));
    }

    /// An agent asks for a secret and reads how it went, on the device its
    /// chat runs on; the person answers through the chat's command ledger.
    #[test]
    fn secret_requests_are_an_agents_to_make_here_alone() {
        for method in [methods::REQUEST_SECRET, methods::GET_SECRET_REQUEST] {
            assert!(agent_allowed(method), "{method}");
            assert!(local_only(method), "{method}");
            assert!(peer_refused(method, &serde_json::Value::Null), "{method}");
        }
    }

    /// What a widget's taps do is the person's: an agent setting a widget
    /// can't press its own buttons or check its own lists.
    #[test]
    fn phone_widget_taps_are_never_an_agents() {
        for method in [methods::APPLY_PHONE_WIDGET_EDITS, methods::TAP_PHONE_WIDGET] {
            assert!(!agent_allowed(method), "{method}");
            assert!(!peer_refused(method, &serde_json::Value::Null), "{method}");
        }
    }

    #[test]
    fn peers_may_not_reach_credentials() {
        assert!(peer_refused(methods::SIGN_IN, &serde_json::json!({})));
    }

    #[tokio::test]
    async fn handshake_requires_the_engine_bearer() {
        let token = ipc_auth::generate_token().unwrap();
        let port = serve_test(&token).await;

        // Any local process can reach the port; without the token it gets 401.
        assert_eq!(handshake_status(port, &[]).await, Some(401));
        let wrong = format!("Bearer {}", ipc_auth::generate_token().unwrap());
        assert_eq!(
            handshake_status(port, &[("authorization", &wrong)]).await,
            Some(401)
        );
        assert_eq!(
            handshake_status(port, &[("authorization", &token)]).await,
            Some(401),
            "the Bearer scheme is required"
        );
        let url = format!("ws://127.0.0.1:{port}");
        assert!(connect_ws(&url, None).await.is_err());
        let error = match connect_ws(&url, Some("not-the-token")).await {
            Ok(_) => panic!("a wrong token must not be served"),
            Err(error) => error.to_string(),
        };
        assert!(error.contains("401"), "{error}");

        // The right token is served.
        let right = format!("Bearer {token}");
        assert_eq!(
            handshake_status(port, &[("authorization", &right)]).await,
            None
        );
        let client = connect_ws(&url, Some(&token)).await.unwrap();
        assert_eq!(
            client.call("Echo", serde_json::json!(7)).await.unwrap(),
            serde_json::json!(7)
        );
    }

    #[tokio::test]
    async fn connect_ipc_reads_the_published_token_at_dial_time() {
        let dir = tempfile::tempdir().unwrap();
        // Engine start #1.
        let first = ipc_auth::issue_token(dir.path()).unwrap();
        let first_port = serve_test(&first).await;
        let client = connect_ipc(first_port, Some(dir.path())).await.unwrap();
        assert_eq!(
            client.call("Echo", serde_json::json!(1)).await.unwrap(),
            serde_json::json!(1)
        );

        // Engine restart: a new token replaces the file. The next dial picks
        // it up without any client-side configuration.
        let second = ipc_auth::issue_token(dir.path()).unwrap();
        let second_port = serve_test(&second).await;
        let client = connect_ipc(second_port, Some(dir.path())).await.unwrap();
        assert_eq!(
            client.call("Echo", serde_json::json!(2)).await.unwrap(),
            serde_json::json!(2)
        );

        // A client holding only the stale file is refused with a clear reason.
        let stale = tempfile::tempdir().unwrap();
        ipc_auth::write_token(&ipc_auth::token_path(stale.path()), &first).unwrap();
        let error = match connect_ipc(second_port, Some(stale.path())).await {
            Ok(_) => panic!("a rotated token must not be served"),
            Err(error) => error.to_string(),
        };
        assert!(error.contains("rejected"), "{error}");
    }

    #[tokio::test]
    async fn dropping_stream_receiver_cancels_server_side() {
        let client = memory_client(Arc::new(TestService));
        let items = client
            .subscribe("Never", serde_json::Value::Null)
            .await
            .unwrap();
        drop(items);
        // The next unary call still works — the dead stream didn't wedge the connection.
        let echoed = client.call("Echo", serde_json::json!(2)).await.unwrap();
        assert_eq!(echoed, serde_json::json!(2));
    }
}
