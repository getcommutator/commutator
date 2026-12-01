# ZCode (Z.ai) as a Commutator harness: research notes

Status, 2026-12-01: the account push is implemented. Commutator now acts as
the app-server's host the way the desktop app does
(`crates/harness/src/zcode/account.rs`): the signed-in plan is pushed into
the child's provider registry before every session
(`provider/updateAccountConfig` + `provider/refreshRegistry`) and
`interaction/requestProviderRuntimeHeaders` is answered with a project token
exchanged from the OAuth login (business login → customer info → api_keys →
access_tokens, `packages/shared/src/project-access-token-client.ts`). Live
verified end-to-end: model discovery lists the plan models
(`account:zai-individual-coding-plan/GLM-5.4|GLM-5.3|GLM-5.3-Flash`), and a
run turn reaches `https://api.z.ai/api/anthropic` signed with the exchanged
token — the answer without a paid plan is `429 [1113] Insufficient balance`
(the Start Plan covers only the official app; its quota is neither spent
nor suspended through other clients — a suspension would read `405/3012`).
The engine lists ZCode's login as an account row (`detect_login`:
family, Z.ai account id, `user_info` email/name); nothing is ever written to
ZCode's store. What a paid plan buys, then, is simply the quota.

Earlier state, 2026-11-27: paused. A working driver over `zcode app-server --stdio`
was built and verified live on branch `zcode-harness` (last commit
`0087b8b`, "Match the ZCode driver to its live wire, replay recorded turns";
three commits before it: `9ce22e0`, `40a694c`, `d8f1344`), since merged to
main (`8724fed`).

Sources read: ZCode repo `zai-org/ZCode` at `a4b44451` (2026-11-23, CLI 0.18.0)
and the desktop app 3.14.0 (CLI 0.16.9), download
`https://cdn-zcode.z.ai/zcode/electron/releases/<ver>/macos-arm64/ZCode-<ver>-mac-arm64.dmg`.
Everything below about ZCode's internals is its internal format, checked on
0.16.9 and 0.18.0 only.

## Where the CLI is

- Standalone: no official installer URL is published (the README's
  `ZCODE_DIST_BASE_URL` is a placeholder; `zcode.z.ai/install.sh` is 404). A
  source build (`pnpm build:zcode`) installs `~/.zcode/runtime/releases/<v>`
  and `~/.local/bin/zcode` (`exec node …/bin/zcode.mjs`, needs Node on PATH).
  On macOS that build drops the optional `@napi-rs/keyring-darwin-arm64`
  binding, and `zcode login` fails with "System credential storage is
  unavailable".
- Desktop: `ZCode.app/Contents/Resources/glm/zcode.cjs`, run by the app's own
  Electron: `ELECTRON_RUN_AS_NODE=1 ZCode.app/Contents/MacOS/ZCode zcode.cjs …`.
  It needs `ZCODE_BUILTIN_PROVIDER_CONFIG_FILE=ZCode.app/Contents/Resources/config/provider/zcode-builtin.json`
  (the CLI otherwise looks next to `zcode.cjs`); given only that, it derives the
  rest as the standalone CLI does (`provider-runtime-env.ts`).
- Version: `zcode version` prints the CLI version; `zcode --version` of the
  standalone distribution prints the package version (4.0.0 for 0.18.0).

## app-server wire (`zcode app-server --stdio`)

- Newline JSON, JSON-RPC shaped but with no `jsonrpc` field: the server's zod
  schemas are `.strict()` and refuse it. Our ids are integers; the server's own
  requests use string ids (`"server-1"`). No `initialize`; `runtime/capabilities`
  carries no version.
- Session: `session/create {workspace:{workspacePath, workspaceKey}, mode, model?,
  thoughtLevel?, persistence?, mcpServers?}` → snapshot (`session.sessionId`,
  `settings.model.available`, `slashCommands`); `session/subscribe
  {deliveryKind:"desktop-continuous"}`; `session/send {sessionId, content}`;
  `session/stop`; `session/resume`; `session/setModel {model:{providerId,
  modelId, options:{reasoningLevel}}}`; `session/setMode`; `session/close`.
  `persistence:"deferred"` + close leaves nothing in history (model catalog).
- A send while a turn runs is refused (`-32010` "A prompt is already running"):
  queue mid-turn prompts and send them when the turn ends.
- A selection without a reasoning level fails the turn ("Reasoning level is
  required"); take `reasoning.defaultLevel` from `settings.model.available`.
- Events (`session/event {type, payload, turnId}`): the reply streams as
  `model.streaming` (`text_delta`, `reasoning_delta`, `tool_call` with the full
  input); `part.delta` never came. `tool.updated` `scheduled` has `input:null`;
  `result` is `{success, content, perf:{detail:{command:{exitCode}}}}`; a stop
  ends a running command as `error` (`tool_cancelled`). Turns end with
  `turn.completed {resultType: success|cancelled|error_*}` or `turn.failed`.
- Server → client requests: `session/requestRuntimePreferences` (must be
  answered or create times out after 15 s; strict schema, runtime switches
  only, e.g. `{nativeSearchEnhancementsEnabled:true,
  askUserQuestionAutoResolutionEnabled:false}`), `interaction/requestPermission`
  (answer with the offered option's `response`; options: `allow_once`,
  `allow_always` = rules written to the project, `allow_session` only on the
  v4 path, `deny`; decisions are `allow|deny|escalate|modify`),
  `interaction/requestUserInput` (`{action:"accept", content:{answers:{<question
  text>: answer}, answer_<i>: answer}}`, arrays for multi-select; an empty
  `answers` object means "continue without answers"), and others (provider
  headers, browser, automation, reply language…) where `-32601` makes the
  server fall back as for an older host.
- Modes: `plan`, `build` (asks before risky/side-effecting tools), `edit`,
  `yolo`, `guarded`, `auto` (unimplemented).

## Accounts (now: pushed by Commutator as the host)

- The app-server builds its provider registry without the standalone account
  layer (`zcode-protocol-entrypoint.ts` → `startProcessProviderRegistryRuntime`
  without `standalone`). `-p` and the TUI pass it; there the CLI decrypts its
  credentials, resolves the plan and signs requests itself.
- Over app-server the host must push the plan (`provider/updateAccountConfig`,
  then `provider/refreshRegistry`) and answer
  `interaction/requestProviderRuntimeHeaders`, as the desktop's
  `services/src/zcode-agent/zcodeAgentService.ts` does. **Commutator now does
  both** (`account.rs`): the push covers every `zhipu-account` provider the
  builtin declares (fail-closed `entitled: false`) with the signed-in
  family's `individual-coding-plan` provider entitled and
  `states {availability: "available", entitled: true, current: true}`;
  the headers answer carries `{apiKey, apiKeyId, accountScope}` from the
  exchanged project token (or the manual key, for a key sign-in).
- Entitlement rule (the standalone layer's): a provider is entitled when its
  `account-provider:<id>:identity` credential and the auth credential
  (`oauth:<family>:access_token`, or the manual key) are present. Which plan
  the account actually has is decided server-side at request time (`[1113]`
  without quota).

### If the account layer is ever reimplemented ("option C")

- `~/.zcode/v2/credentials.json`: `{key: "enc:v2:os:<sha256(key)[..24] hex>:<iv>.<tag>.<ct>"}`,
  base64url parts, AES-256-GCM, IV 12, tag 16
  (`packages/shared/src/credential-security/systemCredentialCipher.ts`).
- Key: Keychain generic password, service `ZCode Credential Encryption`,
  account = hex sha256 of the absolute credentials.json path, value = base64url
  of 32 bytes; used when `credential-source` is `os\n`. Otherwise
  `ZCODE_CREDENTIAL_SECRET(_FILE)` or a 0600 `credential-secret` beside it,
  key = sha256(secret). Reading it from another app makes macOS prompt.
- Plan snapshot (`standalone-account-provider-runtime.ts`): built-in providers
  with `access {type:"zhipu-account", mode:"individual-coding-plan"}`; entitled
  when `account-provider:<id>:identity` and the OAuth token
  (`oauth:zai:access_token`, or BigModel's) / manual key are present.
  `providers = {<id>: {access:{type:"zhipu-account", entitled}}}`,
  `states[<id>] = {availability, entitled, current}` (`current` required when
  entitled), `basedOnZCodeBuiltinRevision` must equal the worker's
  (`zcode-builtin:<release.revision>:<sourceKey>`) or the registry ignores it,
  `revision = "account:" + JSON([base, providers, states])`.
- Request auth: the OAuth token is exchanged for a project API key
  (`adapters/src/auth/coding-plan-api-key.ts`); the original caches its
  location in the credential store, which must not be written; token refresh
  not studied.

## How others do it

- Orca (`stablyai/orca`): ZCode as a terminal agent (its TUI in a pane, plus
  hooks, status, resume); the plan works because the TUI owns it. No chat UI.
- T3 Code (`pingdotgg/t3code`): no ZCode.
- zcode-acp (`supermomonga/zcode-acp`, unofficial): runs the desktop's host
  service headless (Electron in node mode) and speaks its private NDJSON
  `zcode-task-v1`, exposing ACP. Plans work with no credential handling, but
  it is pinned to exact desktop builds (3.11.2 / CLI 0.16.5, hash-checked) and
  relies on an undocumented mode. The likely cheaper route to plan support than
  option C: study its docs (`04-zcode-private-protocol.md`) and source.

## Live facts from the paused work

- The test account had no balance: `zcode -p` → `[1113] Insufficient balance
  or no resource package` (HTTP 429), the expected answer once auth works.
- Driver verified live (personal vLLM provider, 0.18.0 and 0.16.9): catalog,
  supervised Bash turn with a permission, resume in a new process, stop mid
  command. Not verified: a prompt sent mid-turn, the Commutator app UI.
- 2026-12-01: the account push verified live against the real CLI 0.18.0,
  quota-free (catalog only): `provider/updateAccountConfig` answered with
  the echoed revision and `provider/refreshRegistry` with `refreshed: true`;
  `session/create` then lists the three plan models. The Start Plan claimed
  in the desktop app (2026-12-01, five days, 3M GLM-5.4 + 5M GLM-5.3-Flash
  tokens/day) was deliberately NOT routed through Commutator: Z.ai suspends
  a Start Plan used from other tools (`405/3012`), so the first full turn
  waits for a paid plan.

## Credential mechanics Commutator relies on

- `~/.zcode/v2/credentials.json`: `{key: "enc:v2:os:<sha256(key)[..24] hex>:<iv>.<tag>.<ct>"}`,
  base64url parts, AES-256-GCM, IV 12, tag 16
  (`packages/shared/src/credential-security/systemCredentialCipher.ts`).
- Key: Keychain generic password, service `ZCode Credential Encryption`,
  account = hex sha256 of the absolute credentials.json path, value =
  base64url of 32 bytes. Reading it from another process (Commutator's
  engine, via `/usr/bin/security find-generic-password -w`) prompts once —
  Always Allow covers the tool. `ZCODE_CREDENTIAL_SECRET(_FILE)` bypasses the
  keychain entirely (sha256 of the secret is the key).
- The builtin revision the push must name:
  `zcode-builtin:<release.revision>:<sha256(active file path)>`; the active
  file is the CLI's CDN cache
  `~/.zcode/v2/runtime/provider/<platform>/<appVersion>/endpoint-<sha256("https://zcode.z.ai")[:32]>/zcode-builtin.json`.
  Commutator picks the newest one and points the child at exactly it with
  `ZCODE_BUILTIN_PROVIDER_CONFIG_FILE` (which requires the companion
  `ZCODE_PERSONAL_PROVIDER_CONFIG_FILE`), so the child's revision and ours
  always match.
- The desktop app re-writing credentials (its own sign-in) breaks the
  standalone CLI's token exchange (`project_token_login_failed` in
  `zcode -p`): the CLI then needs its own `zcode login` again. Commutator's
  read is unaffected — it decrypts whatever is there.
