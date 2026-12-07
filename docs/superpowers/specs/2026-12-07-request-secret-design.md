# Agents ask for secrets: `request_secret`

## Intent

An agent that needs a credential (an API token, a password for `sudo`, a
PIN) today gets it pasted into the chat, where it stays in the transcript,
the synced chat doc, the run journal and the model's context. `request_secret`
lets the agent ask instead: a card in the chat takes the value in masked
fields, on any of the person's devices, and the agent gets only the path of
an owner-only file its commands read (`cmd "$(cat <file>)"`). The value
never enters the chat, the model, or the relay in the clear.

Modelled on T3 Code's `request_secret` (file delivery, card, 24-hour files).

## Goals

- An agent in a chat asks for one or more values with a label, a reason and
  an optional link to where to get them.
- The person answers from the desktop or a phone, on the host or any other
  device: Save or Decline.
- The value travels encrypted from the device it was typed on to the chat's
  host; the relay and the chat doc see only ciphertext and status.
- The host writes each value to its own `0600` file and hands the agent the
  paths; files are deleted after 24 hours.

## Non-goals (this iteration)

- 1Password (`op://` references): second iteration.
- `secretRef` (a token Commutator's own tools spend): no tool takes one yet;
  a later `request_mcp_change` for servers with API keys would be the first.
- `value` (re-filing a secret already pasted into the chat): it has leaked
  already.
- Scanning transcripts or command output for the value.

## Anti-goals

- The value in the chat doc, the command ledger, the run journal, a log
  line, an RPC error message, or anything the agent reads back
  (`read_chat`, the tool result).
- An agent answering a secret request (its own or another chat's).

## Approaches considered

How a value typed on a phone reaches the host:

- **A. Answer only on the chat's host** (local RPC, like agent API keys
  today). Safest, cheapest (no secure inputs on phones), but no answering
  from a phone.
- **B. Any device, value over the relay in the clear** (as the ACP agent
  key is today). Simple; the relay operator can read secrets.
- **C. Any device, value encrypted to the host.** Chosen by the person.

Within C:

- **C1. A one-time key per request (chosen).** The host makes an X25519
  key pair for each request and publishes the public half in the card; the
  answering device seals the value to it. No key infrastructure. Protects
  against a passive relay (logs, storage, an operator reading traffic).
  **Limit:** an active relay that rewrote the card's public key in the
  synced chat doc could read the answer. Stated, not solved here.
- **C2. Device identity keys pinned at pairing.** Closes the active-relay
  gap; needs key generation, exchange and pinning for every device and
  pairing flow. A separate project; C1's envelope carries over unchanged.

## Design

### Crypto (`crates/rpc/src/secret_box.rs`, `ring` 0.17, already built for every target)

- Host: `ring::agreement::EphemeralPrivateKey` (X25519) per request; its
  public key (32 bytes, base64) goes in the request.
- Sealing device: its own ephemeral X25519 key; shared secret → HKDF-SHA256
  (salt: the request id, info: `"commutator secret v1"`) → ChaCha20-Poly1305
  key; random 12-byte nonce; the plaintext is the JSON object
  `{fieldName: value}`; the AAD is `chatId + requestId`.
- Envelope: `{clientKey, nonce, ciphertext}` (base64).
- One implementation in Rust, used by desktop, the mobile core (exposed to
  Swift/Kotlin through FFI as "answer secret request"), and the host.

### Engine (the chat's host)

- `SecretRequests` (in memory): id → label, fields, private key, deadline,
  status, file paths. Nothing persisted except the files.
- `RequestSecret {chatId, label, reason, url?, fields, timeoutSecs}` →
  `{id}`. Only while the chat has a live run (as `PublishVisual`). Injects
  `AgentEvent::SecretRequested` into the run.
- `GetSecretRequest {chatId, id}` → `{status, files?}`; `status` is
  `pending | saved | declined | cancelled | timedOut | failed`. The deadline is the
  engine's: a request past it becomes `timedOut`.
- The answer is a session command, `answerSecret {requestId, sealed?}`
  (no `sealed` = decline), sent the way an answer to a question is
  (`QueueCommand`, which already reaches the host from desktop and phones).
  The host decrypts it, writes each secret field to
  `<data>/secrets/<random>` (dir `0700`, file `0600`, written exclusively
  then renamed), drops the private key, sets `saved`, injects
  `AgentEvent::SecretResolved`. One answer per request; a second is refused.
  `agent_gate` refuses an `answerSecret` command from an agent. Errors never
  quote params. Only ciphertext reaches the command ledger.
- A run that ends (done, stopped, terminated) cancels its pending requests.
- Sweep at engine start and hourly: delete secret files older than 24 hours.

### Events and the chat doc

- `AgentEvent::SecretRequested { id, label, reason, url, fields: [{name,
  label, secret}], host_key }` and `AgentEvent::SecretResolved { id, status
  }`, folded into a new `MessagePart::Secret` holding the same metadata and
  the status, never a value. Clients that don't know the part skip it.
- `read_chat` / transcript text: "Asked the person for <label>: saved".

### MCP tool (`crates/mcp/src/tools/secrets.rs`, chat agents only)

`request_secret { label, reason, url?, fields?: [{name, label, secret =
true}] (1–8; default one field named "value"), timeout_secs? (default 600,
max 3600) }`. Starts the request, polls every second until it settles, and
returns `{status, file}` (one secret field) or `{status, files: {name:
path}, values: {name: value}}` (`values` only for `secret = false` fields).
Description: use the file inside the command (`"$(cat <file>)"`), never
print it or put the value in a message, a file in the repo, or a delegated
chat's task; ask when the person would otherwise paste a credential.

### Waiting state (builder's call)

A pending request puts the chat in the same "waiting on your input" state
a question does: the sidebar status, the phone's push, and `pendingInput`
for a parent agent waiting on the chat (`wait_for_turn`, `get_chat`), which
names it as a secret request. `respond_to_input` refuses it: only
`AnswerSecretRequest` settles one.

### Where it's answered (builder's call)

In the panel the composer gives a question today, on every platform, not
inside a transcript row: desktop's `render_wizard` place, iOS's and
Android's `QuestionPanel`, which already rise with the keyboard. The
transcript shows a one-line chip: "Asked for <label>: waiting / saved /
declined / cancelled / timed out / failed".

The panel: label, reason, an "Open <host>" button for `url`, one masked
input per secret field, a plain input per `secret = false` field, **Save
securely** and **Decline**, and the note "Sent encrypted to the device
this chat runs on, where commands can read it from a private file for 24
hours. The agent never sees it."

- **Desktop**: inputs are `ComposerInput::with_masked` (copy blocked), not
  the composer's editor (no completions see the value).
- **iOS**: `UITextField` with `isSecureTextEntry`.
- **Android**: `OutlinedTextField` with `PasswordVisualTransformation` and
  the password keyboard.
- The mobile core exposes the request through the session (beside
  `InputRequest`) and seals the answer in Rust.

### Failures (builder's call)

`ring`'s one-time host key is spent by the first agreement, so an answer
that doesn't decrypt is final: status `failed`, the key gone, the agent
told to ask again. A second answer to a settled request is refused.

### Fields that aren't secret (builder's call)

A `secret = false` field (a login, a region) comes back to the agent as a
value in the result; only secret fields go to files. Both travel sealed.

### Trust boundary (stated, not changed)

Every chat's agent on a host runs as the same OS user and shares one agent
token, so this protects the value from the model, the transcript, the
chat doc, logs and the relay; it does not protect it from an agent on that
host that sets out to read another chat's file or the engine's local
token. An agent can't settle a request through its token (`agent_gate`
refuses its `answerSecret` command), and a pinned agent reaches only its
own chat's requests (`CALLING_CHAT_METHODS`).

## Left to the builder

- Exact event/part field names, the widget kind's name, the card's spacing
  (follow the transcript's existing cards).
- Where the hourly sweep lives (a task beside the PR watch loop is fine).
- Whether polling or a stream serves `GetSecretRequest` (polling, as
  `request_mcp_change` does, is the default).
