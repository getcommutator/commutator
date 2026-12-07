# request_secret Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** An agent in a chat asks the person for a credential. The person answers from any device, and the value reaches the chat's host sealed. The agent gets only paths to owner-only files.

**Architecture:**
- The host mints a one-time X25519 key per request and publishes the public half in a new `MessagePart::Secret`.
- The answering device seals `{field: value}` to that key. The sealed envelope travels as a new session command `answerSecret`, the same path phones and desktop already use to answer a question (`QueueCommand`, peer-routed to the host).
- The host decrypts it, writes `0600` files, and settles the part.
- The MCP tool polls `GetSecretRequest` until the request settles.

**Tech Stack:** Rust (`ring` 0.17: X25519, HKDF-SHA256, ChaCha20-Poly1305; `base64` 0.22), zui desktop, UniFFI mobile core, UIKit (iOS), Jetpack Compose (Android).

**Spec:** `docs/superpowers/specs/2026-12-07-request-secret-design.md`

## Global Constraints

- The value never appears in:
  - the chat doc, the command ledger (only ciphertext), the run journal, a log line, or an RPC error;
  - `read_chat`, `get_chat`, `wait_for_turn`, or the tool result. The exception is `secret = false` fields, which come back in the tool result.
- Secret files live at `<device data dir>/secrets/<random>`. The directory is `0700`. Each file is `0600`, written with `create_new`, then renamed. Files are deleted 24 h after they were written. The sweep runs at engine start and then hourly.
- HKDF: the salt is the request id and the info is `"commutator secret v1"`. The AAD is `chatId` followed by `requestId`, concatenated with no separator. The nonce is 12 random bytes. The envelope is `{clientKey, nonce, ciphertext}`, each base64 (standard, padded).
- Statuses (camelCase): `pending | saved | declined | cancelled | timedOut | failed`.
- Tool limits:
  - `fields` takes 1–8 entries. Each `name` matches `[A-Za-z0-9_-]{1,40}` and must be unique. With no `fields`, there is one field named `value`, labeled with the request's label, with `secret: true`.
  - `timeout_secs` defaults to 600, and is clamped to 1..=3600.
  - `label` is 1–80 chars, `reason` is 1–500 chars, and `url` is `https://` only.
- One answer per request. Once a request is no longer `pending`, every later answer is refused.
- Chip copy: `Asked for <label>: waiting` / `saved` / `declined` / `cancelled` / `timed out` / `failed`.
- Panel copy:
  - Buttons: **Save securely**, **Decline**.
  - Note: "Sent encrypted to the device this chat runs on, where commands can read it from a private file for 24 hours. The agent never sees it."
- Agents never settle a request. `agent_gate` refuses an `answerSecret` command from any `Caller::Agent`.
- Stage only your own files, listing explicit paths. Never run `cargo fmt` on a whole crate.

## Review Focus

1. **An agent answers or declines through `QueueCommand`.** Expected: refused. The test goes in Task 3 (`agent_gate`).
2. **A pinned agent reads another chat's request with `GetSecretRequest {chatId: other}`.** Expected: refused. The test goes in Task 3 (`CALLING_CHAT_METHODS`).
3. **The person answers after the turn was stopped, or after the engine restarted.** Expected: status `cancelled`, no file written, and the doc part settled so no panel lingers. Tests go in Task 3 (store) and Task 3 (`doc.settle_secret`).
4. **A garbled or replayed envelope.** Expected: `failed`, no file, and an error that quotes nothing from params. A second answer is refused. The test goes in Task 3.
5. **An old build reads a doc with a `secret` part.** Expected: it shows nothing; nothing leaks into `text`. The test goes in Task 2.

---

### Task 1: Sealed envelope

**Files:**
- Modify: `crates/proto/src/agent.rs`: add `SealedSecret` next to `UserInputAnswer`, and re-export it wherever `UserInputAnswer` is re-exported.
- Modify: `crates/rpc/Cargo.toml`: add `ring = "0.17"` (it is already in `Cargo.lock` at 0.17.14).
- Create: `crates/rpc/src/secret_box.rs`, plus `pub mod secret_box;` in `crates/rpc/src/lib.rs`.

**Interfaces:**
- Produces:
  ```rust
  // proto
  #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
  #[serde(rename_all = "camelCase")]
  pub struct SealedSecret { pub client_key: String, pub nonce: String, pub ciphertext: String }

  // rpc::secret_box
  pub struct HostKey { /* EphemeralPrivateKey */ }   // no Debug of the key; Debug prints "HostKey(..)"
  impl HostKey { pub fn new() -> Result<Self, SealError>; pub fn public(&self) -> &str /* base64 */ }
  pub fn seal(host_public: &str, chat_id: &str, request_id: &str,
              values: &BTreeMap<String, String>) -> Result<SealedSecret, SealError>;
  pub fn open(key: HostKey, chat_id: &str, request_id: &str,
              sealed: &SealedSecret) -> Result<BTreeMap<String, String>, SealError>;   // consumes the key
  #[derive(Debug, thiserror::Error)] pub enum SealError { #[error("bad key")] Key, #[error("could not seal")] Seal, #[error("could not open")] Open }
  ```
  Implement `thiserror` by hand if the crate doesn't depend on it. `SealError` messages carry no input.

- [ ] **Step 1: Write the failing tests in `secret_box.rs`**
  - `round_trip`: `HostKey::new()`, then `seal(key.public(), "c", "r", {"value":"hunter2"})`, then `open(key, "c", "r", &sealed)`. The result equals the input map.
  - `another_chat_or_request_cannot_open`: opening with `("c2","r")` and with `("c","r2")` each returns `Err(SealError::Open)`.
  - `tampered_ciphertext_fails`: flip one byte of the decoded ciphertext and re-encode. `open` returns `Err(Open)`.
  - `garbage_is_an_error_not_a_panic`: a `SealedSecret` with `client_key: "x"`, `nonce: ""`, `ciphertext: "!!"` gives `Err(_)`.
  - `sealed_json_never_holds_the_value`: `serde_json::to_string(&sealed)` does not contain `"hunter2"`.
- [ ] **Step 2: Run `cargo test -p commutator-rpc secret_box`.** Expected: it fails to compile.
- [ ] **Step 3: Implement.**
  - Use `ring::agreement::{EphemeralPrivateKey, X25519, UnparsedPublicKey, agree_ephemeral}`.
  - Derive with `ring::hkdf::Salt::new(HKDF_SHA256, request_id).extract(&shared).expand(&[b"commutator secret v1"], &CHACHA20_POLY1305)`, then build a `LessSafeKey`.
  - Get the nonce from `ring::rand::SystemRandom`.
  - The plaintext is `serde_json::to_vec(values)`.
- [ ] **Step 4: Run the tests again.** Expected: PASS.
- [ ] **Step 5: Commit.** Stage `crates/proto/src/agent.rs`, `crates/rpc/Cargo.toml`, `crates/rpc/src/lib.rs`, `crates/rpc/src/secret_box.rs` and `Cargo.lock`. Message: "Secrets: a sealed envelope (X25519 + ChaCha20-Poly1305) for values typed on one device and opened on the chat's host".

### Task 2: Secret request in the data model

**Files:**
- Modify: `crates/proto/src/agent.rs`: `SecretField`, `SecretStatus`, and two `AgentEvent` variants.
- Modify: `crates/proto/src/view.rs`: `secret_outcome`.
- Modify: `crates/doc/src/parts.rs`: `MessagePart::Secret`, `id()`, size accounting, and fold arms in `fold_event_into_parts` (around line 488).
- Modify: `crates/doc/src/schema.rs`: `to_doc_part`, `from_doc_part`, and `DocPartJson`; add `pub fn settle_secret(&self, request_id: &str, status: SecretStatus) -> Result<bool, DocError>` beside `resolve_input` (line 1440).
- Modify: `crates/doc/src/commands.rs`: `SessionCommandPayload::AnswerSecret`.
- Modify: `crates/doc/src/transcript_delta.rs`: `PendingInput.secret`, and `pending_input()` (line 187).
- Modify: `crates/mcp/src/transcript.rs`: `render_one` (around line 137) gets a `tools.push(secret_outcome(..))` line and, while pending, `pending_input = {"requestId", "secret": label}`.
- Modify the remaining exhaustive `MessagePart` and `AgentEvent` matches so they compile, using no-op arms. The real rendering is added in Tasks 5–6. The known sites are:
  - `crates/ui/src/transcript.rs:1683`
  - `crates/ui/src/composer.rs:676`
  - `crates/mobile/src/layout/rows.rs:~480`
  - `crates/engine/src/doc_host.rs:560,799,840,4425`
  - `crates/engine/src/rpc.rs:3476`
  - `crates/engine/src/sessions.rs:3768`
  - `crates/client/src/session/mod.rs:706`
  - `crates/client/src/demo/transcripts.rs:629`

**Interfaces:**
- Produces:
  ```rust
  #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
  pub struct SecretField { pub name: String, pub label: String, #[serde(default = "yes")] pub secret: bool }
  #[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
  pub enum SecretStatus { #[default] Pending, Saved, Declined, Cancelled, TimedOut, Failed }

  AgentEvent::SecretRequested { request_id: String, label: String, reason: String,
      #[serde(default, skip_serializing_if = "Option::is_none")] url: Option<String>,
      fields: Vec<SecretField>, host_key: String }
  AgentEvent::SecretResolved { request_id: String, status: SecretStatus }

  MessagePart::Secret { id: String /* "sec-{request_id}" */, request_id: String, label: String,
      reason: String, url: Option<String>, fields: Vec<SecretField>, host_key: String, status: SecretStatus }

  SessionCommandPayload::AnswerSecret { request_id: String,
      #[serde(default, skip_serializing_if = "Option::is_none")] sealed: Option<SealedSecret> } // None = decline

  pub struct PendingInput { request_id, questions, #[serde(default, skip_serializing_if = "Option::is_none")] pub secret: Option<String> /* label */ }

  pub fn secret_outcome(label: &str, status: SecretStatus) -> String   // view.rs; copy per Global Constraints
  ```
  The doc stores the part as kind `"secret"`, with its metadata in a new optional `DocPartJson` field. The `text` field stays `None`.

- [ ] **Step 1: Write the failing tests.**
  - In `parts.rs`: `secret_request_folds_then_settles`. Fold `SecretRequested`, then `SecretResolved{Saved}`. Expect one `Secret` part with `status: Saved` and `host_key` kept.
  - In `schema.rs`: `secret_part_round_trips_and_hides_from_old_builds`.
    - `from_doc_part(to_doc_part(&part)) == part`.
    - `to_doc_part(&part).text.is_none()`. Review Focus 5.
  - In `schema.rs`: `settle_secret_stamps_the_part_in_place`, mirroring `resolve_input_stamps_the_part_in_place` (line 3243).
  - In `transcript_delta.rs`: `a_pending_secret_is_pending_input`. The `pending_input()` result has `secret == Some(label)` and empty `questions`. A part with `status: Saved` gives `None`.
  - In `view.rs`: `secret_outcome("GitHub token", TimedOut) == "Asked for GitHub token: timed out"`.
- [ ] **Step 2: Run `cargo test -p commutator-proto -p commutator-doc secret`.** Expected: FAIL.
- [ ] **Step 3: Implement the types, the fold arms, the doc schema, `settle_secret`, `pending_input`, the MCP transcript line, and the no-op arms.**
- [ ] **Step 4: Run `cargo test -p commutator-proto -p commutator-doc -p commutator-mcp`, then `cargo check --workspace`.** Expected: PASS and clean.
- [ ] **Step 5: Commit** each file touched, staged by explicit path.

### Task 3: Engine host side

**Files:**
- Create: `crates/engine/src/secrets.rs` (`pub mod secrets;` in `lib.rs`).
- Modify: `crates/engine/src/sessions.rs`.
  - Add a `secrets: SecretRequests` field on the shared `Inner`, plus `SessionsEngine::with_secrets(self, SecretRequests) -> Self` and `secrets(&self) -> &SecretRequests`. The default is `SecretRequests::disabled()`, which refuses every request with "Secret requests aren't available on this device".
  - In the status match (around line 6188), `SecretRequested` sets `AwaitingInput` and `SecretResolved` sets `Working`.
  - In the `Done` arm (around line 6214), call `inner.secrets.cancel_chat(&chat_id)` and set pending `Secret` parts in `folded` to `Cancelled`. Do the same in `stop_turn` (line 2032) and `terminate` (line 2063).
  - In `turn_tail` (line 3935), the new events change nothing (no `awaiting_input`).
- Modify: `crates/engine/src/doc_host.rs:4405`, beside `RespondInput`. Add an `AnswerSecret` arm that calls `sessions.secrets().answer(...)`.
  - On `Ok(status)`, call `sessions.inject_event(chat, SecretResolved{..})`.
  - On `Err(Unknown | NotPending)`, call `handle.doc.settle_secret(request_id, Cancelled)`, but only if the part is still pending.
- Modify: `crates/engine/src/rpc.rs`: handlers for `REQUEST_SECRET` and `GET_SECRET_REQUEST` beside `PUBLISH_VISUAL` (line 5860).
- Modify: `crates/rpc/src/lib.rs`: add the constants `REQUEST_SECRET = "RequestSecret"` and `GET_SECRET_REQUEST = "GetSecretRequest"`, and add both to `agent_allowed` (line 524).
- Modify: `crates/rpc/src/server.rs:244`: add both to `CALLING_CHAT_METHODS`, so the array is `[&str; 5]`.
- Modify: `crates/engine/src/rpc/agent_gate.rs`: refuse `QUEUE_COMMAND` whose `params["command"]["kind"] == "answerSecret"` with "Only the person answers a secret request".
- Modify: `crates/engine/src/lib.rs`: add `.with_secrets(SecretRequests::new(data_dir.join("secrets")))` on the `SessionsEngine::new` result (line 265), and spawn `secrets.spawn_sweep()` next to `pr_watches.spawn`.

**Interfaces:**
- Consumes: `secret_box::{HostKey, open}` and `SealedSecret` (Task 1); `SecretField`, `SecretStatus`, the events and `settle_secret` (Task 2).
- Produces:
  ```rust
  #[derive(Clone)] pub struct SecretRequests { /* Arc<Mutex<HashMap<String, Request>>>, dir: Option<PathBuf> */ }
  impl SecretRequests {
      pub fn new(dir: PathBuf) -> Self; pub fn disabled() -> Self;
      pub fn start(&self, chat_id: &str, ask: SecretAsk) -> Result<AgentEvent /* SecretRequested */, SecretError>;
      pub fn answer(&self, chat_id: &str, request_id: &str, sealed: Option<&SealedSecret>) -> Result<SecretStatus, SecretError>;
      pub fn get(&self, chat_id: &str, request_id: &str) -> Result<SecretReport, SecretError>; // flips past-deadline to TimedOut
      pub fn cancel_chat(&self, chat_id: &str) -> Vec<String /* request ids cancelled */>;
      pub fn sweep(&self, older_than: Duration) -> std::io::Result<usize>;
      pub fn spawn_sweep(&self);  // now, then hourly, 24 h
  }
  pub struct SecretAsk { pub label: String, pub reason: String, pub url: Option<String>, pub fields: Vec<SecretField>, pub timeout: Duration }
  #[derive(Serialize)] #[serde(rename_all = "camelCase")]
  pub struct SecretReport { pub status: SecretStatus,
      #[serde(skip_serializing_if = "BTreeMap::is_empty")] pub files: BTreeMap<String, String>,
      #[serde(skip_serializing_if = "BTreeMap::is_empty")] pub values: BTreeMap<String, String> }
  pub enum SecretError { Unknown, NotPending(SecretStatus), Invalid(&'static str), Unavailable, Io }
  ```
  - `start` validates against the Global Constraints. It mints the id `new_id()` and builds a `HostKey`.
  - `answer` with `None` gives `Declined`. If `open` fails, the result is `Failed` and the key is dropped. On success it writes a file for each secret field and keeps the `secret = false` fields in `values`. A field name the request didn't ask for gives `Failed`.
  - RPC `RequestSecret {chatId, label, reason, url?, fields?, timeoutSecs?}` returns `{id}`. It requires `sessions.turn_in_flight(chat)`, otherwise `no_turn_for("request_secret")`. It injects the event; if that fails, it cancels the request.
  - RPC `GetSecretRequest {chatId, id}` returns a `SecretReport`. If the report is pending and no turn is in flight, it cancels, injects nothing, and reports `cancelled`. When a deadline passes, it injects `SecretResolved{TimedOut}`.
  - Settled entries are forgotten 30 min after they settle.

- [ ] **Step 1: Write the failing tests in `secrets.rs`**, using a `tempdir` for `dir`:
  - `saved_values_land_in_owner_only_files`. Seal `{"token":"hunter2","user":"me"}` with `user.secret=false`.
    - `answer` returns `Saved`.
    - `get().files["token"]` is a file containing `hunter2` with mode `0o600`, and its directory has mode `0o700`.
    - `values == {"user":"me"}`.
    - The event's `serde_json` doesn't contain `hunter2`.
  - `declined_writes_nothing`.
  - `a_second_answer_is_refused`: `Err(NotPending(Saved))`. Review Focus 4.
  - `garbled_envelope_fails_and_writes_nothing`: the status is `Failed`, the dir is empty, and `format!("{err:?}")` holds no envelope bytes. Review Focus 4.
  - `past_the_deadline_is_timed_out`: `timeout = Duration::ZERO`, so `get` returns `TimedOut` and a later `answer` returns `NotPending(TimedOut)`.
  - `cancel_chat_cancels_only_that_chat`. Review Focus 3.
  - `sweep_deletes_files_older_than_the_cutoff`: use `sweep(Duration::ZERO)` on a written file.
  - `invalid_asks_are_refused`: 9 fields, duplicate names, a name with a space, an `http://` url, an empty label.
- [ ] **Step 2: Write the failing gate tests.**
  - In `agent_gate.rs`: `an_agent_cannot_answer_a_secret_request`. `with_caller(agent(..))` plus `QUEUE_COMMAND` with `{"command":{"kind":"answerSecret","requestId":"r"}}` gives `Err`. Review Focus 1.
  - In `crates/rpc/src/server.rs`, next to the existing pinned-agent tests: `a_pinned_agent_reads_only_its_own_secret_requests`. A `GET_SECRET_REQUEST` for another `chatId` is refused. Review Focus 2.
  - Update the membership tests at `crates/rpc/src/lib.rs:1138` and `crates/engine/src/rpc.rs:6660` for the two new methods.
- [ ] **Step 3: Run `cargo test -p commutator-engine secrets agent_gate`, then `cargo test -p commutator-rpc`.** Expected: FAIL.
- [ ] **Step 4: Implement `secrets.rs`, the sessions/doc_host wiring, the RPC handlers, the routing lists, the gate, and the `lib.rs` wiring.**
  - Write files the way `crates/rpc/src/ipc_auth.rs:112` `write_exclusive` does, and create the dir the way `agent_accounts.rs:324` `private_dir` does.
  - File names are 16 random bytes, hex.
  - Nothing in this module logs a value or a path's contents.
- [ ] **Step 5: Run the tests again, then `cargo check --workspace`.** Expected: PASS.
- [ ] **Step 6: Commit.** Stage by explicit path only. `rpc.rs` and `sessions.rs` may carry other sessions' hunks; stage only yours with `git apply --cached`.

### Task 4: MCP tool `request_secret`

**Files:**
- Create: `crates/mcp/src/tools/secrets.rs`. Model it on `schedules.rs`: `pub(super) const REQUEST_SECRET`, `NAMES: [&str; 1]`, `catalog()`, `secrets_boxed`.
- Modify: `crates/mcp/src/tools.rs`.
  - Add `mod secrets;`, extend the catalog, and add the in-chat filter arm (`name if secrets::NAMES.contains(&name) => in_chat`) and the dispatch arm.
  - `respond_to_input` (line 1867) refuses when the chat's `pendingInput.secret` is set: "That's a secret request: only the person answers it, in Commutator."

**Interfaces:**
- Consumes: `REQUEST_SECRET`, `GET_SECRET_REQUEST` and `SecretReport` JSON (Task 3); `self.commutator.origin().chat_id`; `call_rpc`.
- Produces: the tool `request_secret {label, reason, url?, fields?: [{name, label, secret?}], timeout_secs?}`. It returns:
  - `{status, file}` when the request has exactly one secret field and no plain fields;
  - otherwise `{status, files, values?}`;
  - for any status other than `saved`, `{status, note}`. The note for `failed` is "The answer couldn't be opened; ask again". The note for `cancelled` and `timedOut` is "Not answered".
  - Polling runs every 1 s until `timeout_secs + 5` s.
  - The description copy is from the spec's MCP tool section, word for word in substance: use the file inside the command (`"$(cat <file>)"`), never print it or put the value in a message, a repo file, or a delegated chat's task; ask whenever the person would otherwise paste a credential.

- [ ] **Step 1: Write the failing tests.**
  - `catalog_names_match`.
  - `one_secret_field_reads_as_a_file`: a pure `fn shape(report: Value, fields: &[SecretField]) -> Value` turns `{status:"saved", files:{value:"/p"}}` into `{status:"saved", file:"/p"}`.
  - `plain_fields_come_back_as_values`.
- [ ] **Step 2: Run `cargo test -p commutator-mcp secrets`.** Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run `cargo test -p commutator-mcp`.** Expected: PASS, including `catalog_is_well_formed`.
- [ ] **Step 5: Commit.**

### Task 5: Client and mobile core

**Files:**
- Modify: `crates/client/src/session/snapshot.rs`: add `pub struct SecretRequest { entry_id, request_id, label, reason, url: Option<String>, fields: Vec<SecretField>, host_key }` and the field `open_secret: Option<SecretRequest>` beside `open_input` (line 347).
- Modify: `crates/client/src/session/mod.rs`.
  - `fn open_secret(entries) -> Option<SecretRequest>` beside `open_input` (line 703). It returns the newest pending `Secret` part on the last assistant entry.
  - `pub fn answer_secret(&self, request_id: &str, values: Option<BTreeMap<String, String>>) -> Result<()>`. With `Some`, it calls `secret_box::seal(host_key, chat_id, request_id, &values)` and sends `queue_command(AnswerSecret{request_id, sealed: Some(..)})`. With `None`, it sends `sealed: None`. Then it calls `after_command`. It fails if `request_id` isn't the open secret.
- Modify: `crates/client/src/demo/mod.rs:376`. An `AnswerSecret` arm calls `doc.settle_secret(id, Saved | Declined)` and sets the status to `Idle`.
- Modify: `crates/mobile/src/client_ffi/session.rs`.
  - Add a `uniffi::Record` `SecretRequest` with the fields above (plus `SecretField` as a record), `ComposerState.open_secret: Option<SecretRequest>`, and its `From` mapping.
  - Add `pub fn answer_secret(&self, request_id: String, values: Option<HashMap<String, String>>) -> CoreResult<()>` in the exported `impl SessionHandle` beside `respond_input` (line 600).
- Modify: `crates/mobile/src/layout/rows.rs:517`. The `Secret` arm calls `chip_row(ctx, &entry.id, id, "key", ColorRole::Accent, &secret_outcome(label, *status), white_space)`.
- Regenerate the bindings with `scripts/ios/build-core.sh iphonesimulator`. Commit the refreshed files under `apps/ios/Commutator/Core/Generated/` and `apps/ios/CoreFFI/`.

- [ ] **Step 1: Write the failing tests.**
  - In `crates/client/tests/demo.rs`: `a_secret_request_answers_through_answer_secret`. Seed a pending `Secret` part with a real `HostKey::new().public()`. `open_secret` is `Some`. `answer_secret(id, Some({"value":"x"}))` clears it. The doc's command ledger JSON doesn't contain `"x"`.
  - In `crates/mobile/src/layout/tests.rs`: `secret_chip_reads_its_status`, modelled on `question_chip_reads_what_was_answered` (line 363). `copy_text == "Asked for GitHub token: saved"`.
- [ ] **Step 2: Run `cargo test -p commutator-client --test demo secret` and `cargo test -p commutator-mobile secret_chip`.** Expected: FAIL.
- [ ] **Step 3: Implement, then regenerate the bindings.**
- [ ] **Step 4: Run the tests again.** Expected: PASS.
- [ ] **Step 5: Commit.**

### Task 6: Desktop panel and chip

**Files:**
- Modify: `crates/ui/src/composer.rs`.
  - Add `pub fn pending_secret_request(transcript: &[SessionMessageEntry]) -> Option<PendingSecret>` beside `pending_input_request` (line 667). `PendingSecret` holds the request id, label, reason, url, fields and host_key.
  - Add `struct SecretPanel { request: PendingSecret, inputs: Vec<(SecretField, Entity<ComposerInput>)> }` and the field `secret: Option<SecretPanel>` beside `wizard`. Each input is built like `settings/mcp.rs:809` (`with_single_line().with_tab_stop()`, plus `.with_masked()` when `field.secret`).
  - `on_state_changed` (line 8385) opens and releases the panel, using the same rules as the wizard (line 8525).
  - Add `fn render_secret_panel(&mut self, cx) -> AnyElement`, drawn where `render_wizard` is (line 10484). It uses the same frosted card. It shows the `KEY_MINIMALISTIC` header with the label, the reason, an "Open <host of url>" ghost button that calls `cx.open_url`, the inputs, the note, and the footer `btn_ghost("Decline")` / `btn_primary("Save securely")`. "Save securely" stays disabled until every field is non-empty.
  - Add `fn secret_finish(&mut self, values: Option<BTreeMap<String, String>>, cx)`. It seals with `secret_box::seal` (the chat id is the composer's chat), then sends `QUEUE_COMMAND {chatId, command: AnswerSecret}` exactly as `wizard_finish` (line 9722) does, failure handling included. Its inputs are cleared right after sealing.
- Modify: `crates/ui/src/transcript.rs`.
  - Add `RowKind::SecretChip { text: SharedString, settled: bool }`, plus the arm at 1609 and the render arm near 8603.
  - Add `fn secret_chip`, modelled on `input_chip` (line 10445), with the `KEY_MINIMALISTIC` icon and the label "Secret".

- [ ] **Step 1: Write the failing tests** in `composer.rs` next to the `pending_input_request` tests (around line 15725):
  - `a_pending_secret_opens_the_secret_panel`.
  - `a_settled_secret_has_no_panel`.
  - `secret_inputs_are_masked_only_for_secret_fields`: build the panel and assert `masked` per field.
- [ ] **Step 2: Run `cargo test -p commutator-ui secret`.** Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run `cargo test -p commutator-ui secret`.** Expected: PASS. Then run the app (`run` skill) against a chat whose agent calls `request_secret`. Check that the panel shows, Save writes a file, and the chip reads "saved".
- [ ] **Step 5: Commit.**

### Task 7: iOS panel

**Files:**
- Create: `apps/ios/Commutator/Composer/SecretPanel.swift`. It is `final class SecretPanel: UIView, UITextFieldDelegate`, with the same `Glass.surface(radius: 26)` card as `QuestionPanel`.
  - API: `var onAnswer: (([String: String]?) -> Void)?`, `var onHeightChange`, and `func configure(_ request: SessionChrome.SecretPrompt)`.
  - It has one `UITextField` per field. Secret fields get `isSecureTextEntry = true`, `textContentType = .oneTimeCode`, `autocorrectionType = .no` and `autocapitalizationType = .none`.
  - An "Open <host>" button calls `UIApplication.shared.open(url)`. The buttons are **Decline** (calls `onAnswer(nil)`) and **Save securely**. The note sits under them.
- Modify: `apps/ios/Commutator/Session/SessionSource.swift`: add `struct SecretPrompt: Equatable { requestId, label, reason, url: URL?, fields: [(name, label, secret)] }`, `SessionChrome.secret: SecretPrompt?` (include it in the custom `==`), and the protocol requirement `func answerSecret(requestId: String, values: [String: String]?)`. The fixture source gets a no-op.
- Modify: `apps/ios/Commutator/Session/CoreSessionSource.swift:147`. Map `c.openSecret`, and implement `answerSecret` with `try? handle.answerSecret(requestId:values:)`.
- Modify: `apps/ios/Commutator/Session/SessionViewController.swift`.
  - The stack becomes `[pillRow, queue, questions, secretPanel, composer]`.
  - In the chrome update (line 797), the composer is hidden when `asking || secret != nil`, and the questions panel wins if both are set.
  - Glass toggles as at line 817.

- [ ] **Step 1: Build for the simulator** (the project's usual `xcodebuild … -destination 'platform=iOS Simulator,…'`). Expected: it compiles.
- [ ] **Step 2: Run the app in the simulator** against a chat with a pending request: the panel shows, the field is masked, Save settles it, and the chip reads "saved". Capture a screenshot with `axe-preview:preview` or `simctl io screenshot`.
- [ ] **Step 3: Commit.**

### Task 8: Android panel

**Files:**
- Create: `apps/android/app/src/main/java/dev/freethinkel/commutator/android/ui/SecretPanel.kt`, with `@Composable fun SecretPanel(request: SecretRequest, onAnswer: (Map<String, String>?) -> Unit)`.
  - Use the same `Surface(RoundedCornerShape(28.dp), color = composerContainer())` as `QuestionPanel`, and key its state with `remember(request.requestId)`.
  - Each field is an `OutlinedTextField`. Secret fields add `visualTransformation = PasswordVisualTransformation()` and `keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password, autoCorrectEnabled = false)`.
  - The url opens with `LocalUriHandler`. The buttons are `TextButton("Decline")` and `Button("Save securely")`, and the note sits under them.
- Modify: `ui/SessionScreen.kt:388`. When `composer.openSecret` is set (and no `openInput`), show `SecretPanel { values -> runCatching { handle.answerSecret(it.requestId, values) } }`.
- Modify: `transcript/Widgets.kt:253` `AssetIcon`: add `"key" -> ZIcon(ZIcons.Key, …)`.

- [ ] **Step 1: Run `./gradlew :app:assembleDebug`** (which runs `buildCore`). Expected: BUILD SUCCESSFUL.
- [ ] **Step 2: Check on an emulator or device** against a pending request: the field is masked, Save settles it, and the chip has the key icon.
- [ ] **Step 3: Commit, then push the branch.** The phone build runs in CI (`mobile.yml`). Watch it.
