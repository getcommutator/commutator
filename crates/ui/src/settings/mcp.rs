//! Settings → MCP: the MCP servers every agent gets in every chat, on any
//! provider (the engine's gateway hands them to each harness). Servers and
//! their sign-ins are kept on this computer (`mcp-servers.json` in the
//! engine's data dir, owner-only), so the page always manages this device's.
//!
//! Laid out as Providers is: "Your servers", a card per service with its
//! accounts ("Linear · Work"), each with its status, the name agents see it
//! by and a menu; then "Add a server", the presets a click each and a custom
//! one last; then the agents that can hide their own MCP servers. Everything
//! that asks something happens in a dialog: signing in (waiting on the
//! browser, the OAuth app a server wants first, an API key), another
//! account, a custom server, renaming, removing.
//!
//! The snapshot itself is the app's (`AppState::mcp_servers`, followed for as
//! long as the app runs): agents' requests to change these servers arrive in
//! it and are answered app-wide (`shell/mcp_requests.rs`), not here.

use std::collections::{BTreeMap, HashSet};
use std::time::Duration;

use gpui::{
    AnyElement, Context, Entity, Focusable as _, Hsla, IntoElement, Render, SharedString,
    Subscription, Window, div, prelude::*, px,
};

use commutator_engine::registry::CommutatorMcpOnlySettings;
use commutator_proto::{
    Chat, HarnessId, MCP_CLIENT_REQUIRED, McpAuthFlowStatus, McpAuthKind, McpChange, McpPreset,
    McpRequestStatus, McpRequestView, McpServerStatus, McpServerView, McpServersSnapshot,
    McpTransport, PollMcpAuthResponse, StartMcpAuthResponse, UpsertMcpServerRequest,
};
use commutator_rpc::methods;

use crate::composer::{ComposerInput, ComposerInputEvent};
use crate::popover::{self, Loadable};
use crate::settings::accounts;
use crate::settings::widgets;
use crate::state::AppState;
use crate::theme::Theme;

/// What the engine's redirect for an app of the person's own is, should a
/// snapshot not say (it always does since managed MCP shipped).
const DEFAULT_REDIRECT_URI: &str = "http://localhost:38417/callback";
/// How often a sign-in in the browser is asked after.
const AUTH_POLL_INTERVAL: Duration = Duration::from_secs(1);
/// Left inset of a service's account rows: its head's padding, mark and gap,
/// so accounts start on the service name's edge.
const ACCOUNT_INSET: f32 = 36.0 + 12.0;

// ---------------------------------------------------------------------------
// Pure helpers (tested below)
// ---------------------------------------------------------------------------

/// Whether an engine error means the server can't register a client itself
/// and wants an OAuth app of the person's own.
pub(crate) fn wants_client(error: &str) -> bool {
    error.contains(MCP_CLIENT_REQUIRED)
}

/// What went wrong, in words for the person: the engine's own after them
/// when it's nothing known.
pub(crate) fn friendly(error: &str) -> String {
    let error = error.trim();
    if error.is_empty() {
        return "Something went wrong signing in.".into();
    }
    let lower = error.to_lowercase();
    if wants_client(error) {
        return "This server needs an OAuth app of your own to sign in.".into();
    }
    if lower.contains("timed out") {
        return "Sign-in timed out. Try again when you're ready.".into();
    }
    if lower.contains("could not open browser") {
        return "Couldn't open your browser.".into();
    }
    if lower.contains("in use") && lower.contains("port") {
        return "Another sign-in is still using the redirect port. Finish or cancel it, then try again."
            .into();
    }
    if lower == "connection closed" || lower == "closed" || lower == "offline" {
        return "Lost the connection to Commutator. Try again in a moment.".into();
    }
    let first = error.lines().next().unwrap_or(error).trim();
    let first = if first.chars().count() > 160 {
        format!("{}…", first.chars().take(157).collect::<String>())
    } else {
        first.to_owned()
    };
    format!("Couldn't connect: {first}")
}

/// The host of a URL (`mcp.linear.app`), else the URL as given.
pub(crate) fn host_of(url: &str) -> &str {
    url.split_once("://")
        .map(|(_, rest)| rest.split(['/', '?', '#']).next().unwrap_or(rest))
        .filter(|host| !host.is_empty())
        .unwrap_or(url)
}

/// Arguments as typed back into a field: quoted where they hold a space or
/// a quote, so [`split_args`] reads them back as they are.
pub(crate) fn format_args(args: &[String]) -> String {
    args.iter()
        .map(|arg| {
            if arg.is_empty()
                || arg
                    .chars()
                    .any(|c| c.is_whitespace() || matches!(c, '"' | '\'' | '\\'))
            {
                format!("\"{}\"", arg.replace('\\', "\\\\").replace('"', "\\\""))
            } else {
                arg.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Splits a shell-like argument string, keeping what's quoted together
/// (`"…"` takes `\` escapes, `'…'` takes everything as is).
pub(crate) fn split_args(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = raw.chars().peekable();
    loop {
        while chars.peek().is_some_and(|c| c.is_whitespace()) {
            chars.next();
        }
        if chars.peek().is_none() {
            break;
        }
        let mut token = String::new();
        let mut quoted = false;
        let mut quote: Option<char> = None;
        while let Some(&c) = chars.peek() {
            match quote {
                Some(q) if c == q => {
                    quote = None;
                    chars.next();
                }
                Some('"') if c == '\\' => {
                    chars.next();
                    if let Some(escaped) = chars.next() {
                        token.push(escaped);
                    }
                }
                Some(_) => {
                    token.push(c);
                    chars.next();
                }
                None if c == '"' || c == '\'' => {
                    quote = Some(c);
                    quoted = true;
                    chars.next();
                }
                None if c.is_whitespace() => break,
                None => {
                    token.push(c);
                    chars.next();
                }
            }
        }
        if !token.is_empty() || quoted {
            out.push(token);
        }
    }
    out
}

/// OAuth scopes as typed: split on spaces and commas.
pub(crate) fn split_scopes(raw: &str) -> Vec<String> {
    raw.split(|c: char| c.is_whitespace() || c == ',')
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

/// `Name: value` (headers, `sep` `:`) or `NAME=value` (environment, `sep`
/// `=`) lines, blank ones skipped. The first line that isn't one is the
/// error. A header's value is trimmed; a variable's is kept as typed.
pub(crate) fn parse_lines(raw: &str, sep: char) -> Result<BTreeMap<String, String>, String> {
    let mut out = BTreeMap::new();
    for line in raw.lines() {
        let cleaned = line.trim();
        if cleaned.is_empty() {
            continue;
        }
        let Some((key, value)) = cleaned.split_once(sep) else {
            return Err(cleaned.to_owned());
        };
        let key = key.trim();
        if key.is_empty() || key.chars().any(char::is_whitespace) {
            return Err(cleaned.to_owned());
        }
        let value = if sep == '=' { value } else { value.trim() };
        out.insert(key.to_owned(), value.to_owned());
    }
    Ok(out)
}

/// An `http(s)://` address with something after the scheme and no spaces.
pub(crate) fn valid_http_url(raw: &str) -> bool {
    let lower = raw.to_ascii_lowercase();
    let rest = if lower.starts_with("https://") {
        &raw[8..]
    } else if lower.starts_with("http://") {
        &raw[7..]
    } else {
        return false;
    };
    !rest.is_empty() && !rest.chars().any(char::is_whitespace)
}

/// The service a server is an account of: its preset's, else its name's (two
/// custom servers of one name are two accounts of it), as the engine groups
/// them for agents' names.
pub(crate) fn service_key(server: &McpServerView) -> String {
    match server
        .preset
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
    {
        Some(preset) => format!("preset:{}", preset.to_lowercase()),
        None => format!("name:{}", server.name.trim().to_lowercase()),
    }
}

/// One service's card: its accounts, in the engine's order.
#[derive(Debug)]
pub(crate) struct Service<'a> {
    pub key: String,
    pub servers: Vec<&'a McpServerView>,
}

/// The servers, a service's accounts together, services in the order their
/// first account is listed.
pub(crate) fn services(servers: &[McpServerView]) -> Vec<Service<'_>> {
    let mut out: Vec<Service<'_>> = Vec::new();
    for server in servers {
        let key = service_key(server);
        match out.iter_mut().find(|s| s.key == key) {
            Some(service) => service.servers.push(server),
            None => out.push(Service {
                key,
                servers: vec![server],
            }),
        }
    }
    out
}

/// Whether another account of it can be added: one that signs in itself
/// (a browser sign-in, or a key). A command here or an open server is one.
pub(crate) fn takes_accounts(server: &McpServerView) -> bool {
    server.transport != McpTransport::Stdio
        && matches!(server.auth_kind, McpAuthKind::OAuth | McpAuthKind::Bearer)
}

/// `Linear · Work`, or `Linear` for an account without a name.
pub(crate) fn full_name(server: &McpServerView) -> String {
    match server
        .account_label
        .as_deref()
        .map(str::trim)
        .filter(|l| !l.is_empty())
    {
        Some(label) => format!("{} · {label}", server.name),
        None => server.name.clone(),
    }
}

/// An account's name on its row: the one it was given, else what it is.
pub(crate) fn account_title(server: &McpServerView, accounts: usize) -> String {
    match server
        .account_label
        .as_deref()
        .map(str::trim)
        .filter(|l| !l.is_empty())
    {
        Some(label) => label.to_owned(),
        None if accounts > 1 => "Unnamed account".into(),
        None => "Your account".into(),
    }
}

/// Another account of `server`'s service already called `account`, if one
/// is (two of a service can't share a name).
pub(crate) fn account_taken<'a>(
    servers: &'a [McpServerView],
    server: &McpServerView,
    account: &str,
) -> Option<&'a str> {
    let account = account.trim().to_lowercase();
    if account.is_empty() {
        return None;
    }
    let key = service_key(server);
    servers
        .iter()
        .filter(|s| s.id != server.id && service_key(s) == key)
        .find_map(|s| {
            s.account_label
                .as_deref()
                .filter(|l| l.trim().to_lowercase() == account)
        })
}

/// What agents would see a new account by, as the engine names it (the
/// service's slug and the account's: `linear_work`). A preview only: a saved
/// server shows the engine's own `agent_name`.
pub(crate) fn agent_preview(server: &McpServerView, label: &str) -> String {
    fn slug(input: &str, max: usize) -> String {
        let mut out = String::new();
        let mut gap = false;
        for c in input.to_lowercase().chars() {
            if c.is_ascii_alphanumeric() {
                if gap && !out.is_empty() {
                    out.push('_');
                }
                gap = false;
                out.push(c);
            } else {
                gap = true;
            }
        }
        out.chars()
            .take(max)
            .collect::<String>()
            .trim_end_matches('_')
            .to_owned()
    }
    let seed = server
        .preset
        .as_deref()
        .filter(|p| !p.is_empty())
        .unwrap_or(&server.name);
    let mut service = slug(seed, 20);
    if service.is_empty() {
        service = "mcp".into();
    } else if service == "commutator" {
        service = "commutator_mcp".into();
    }
    let account = slug(label, 32usize.saturating_sub(service.len() + 1));
    if account.is_empty() {
        service
    } else {
        format!("{service}_{account}")
    }
}

/// What a server is doing, for its row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RowState {
    Off,
    /// A sign-in is under way in the browser.
    Waiting,
    /// Signing in takes an OAuth app of the person's own.
    Client,
    /// Signed in (or, for one that takes none, ready).
    Connected,
    /// Never signed in.
    SignIn,
    /// Signed out by the server: sign in again.
    Expired,
    Error(String),
}

pub(crate) fn row_state(server: &McpServerView, waiting: bool) -> RowState {
    if !server.enabled || server.status == McpServerStatus::Disabled {
        return RowState::Off;
    }
    if waiting || server.status == McpServerStatus::Authorizing {
        return RowState::Waiting;
    }
    let error = server.last_error.as_deref().unwrap_or("");
    if server.auth_kind == McpAuthKind::OAuth
        && server.status != McpServerStatus::Connected
        && wants_client(error)
    {
        return RowState::Client;
    }
    match server.status {
        McpServerStatus::Connected => RowState::Connected,
        McpServerStatus::NeedsAuth if server.auth_kind == McpAuthKind::OAuth => RowState::SignIn,
        McpServerStatus::ReauthRequired => RowState::Expired,
        McpServerStatus::Error => RowState::Error(error.to_owned()),
        // A server that takes nothing to sign in is ready once it's on.
        _ => RowState::Connected,
    }
}

/// The status line for a row in that state.
pub(crate) fn describe(server: &McpServerView, state: &RowState) -> String {
    match state {
        RowState::Off => "Off".into(),
        RowState::Waiting => "Waiting for sign-in…".into(),
        RowState::Client => "Needs an OAuth app of your own to sign in".into(),
        RowState::Connected => match (server.transport, server.auth_kind) {
            (McpTransport::Stdio, _) | (_, McpAuthKind::None) => "Ready".into(),
            _ => "Signed in".into(),
        },
        RowState::SignIn => "Needs sign-in".into(),
        RowState::Expired => "Signed out — sign in again to use it".into(),
        RowState::Error(error) => friendly(error),
    }
}

/// Whether a row in that state offers Sign in.
fn offers_sign_in(server: &McpServerView, state: &RowState) -> bool {
    server.auth_kind == McpAuthKind::OAuth
        && server.transport != McpTransport::Stdio
        && matches!(
            state,
            RowState::SignIn | RowState::Expired | RowState::Client | RowState::Error(_)
        )
}

/// Where a service is: its host, or the command it runs.
pub(crate) fn where_of(server: &McpServerView) -> String {
    if server.transport == McpTransport::Stdio {
        return format!("Runs {}", server.command.as_deref().unwrap_or(""));
    }
    host_of(server.url.as_deref().unwrap_or("")).to_owned()
}

/// A service's mark (Simple Icons, tinted at the call site: its brand
/// colour, or `None` for the text colour when the brand's is black or too
/// dark to read on the settings surface).
pub(crate) fn brand_mark(icon: &str) -> Option<(&'static str, Option<Hsla>)> {
    let rgb = |hex: u32| Some(Hsla::from(gpui::rgb(hex)));
    Some(match icon {
        "linear" => (crate::icons::MCP_LINEAR, rgb(0x5E6AD2)),
        "notion" => (crate::icons::MCP_NOTION, None),
        "sentry" => (crate::icons::MCP_SENTRY, None),
        "atlassian" => (crate::icons::MCP_ATLASSIAN, rgb(0x2684FF)),
        "stripe" => (crate::icons::MCP_STRIPE, rgb(0x635BFF)),
        "supabase" => (crate::icons::MCP_SUPABASE, rgb(0x3FCF8E)),
        "vercel" => (crate::icons::MCP_VERCEL, None),
        "cloudflare" => (crate::icons::MCP_CLOUDFLARE, rgb(0xF38020)),
        "posthog" => (crate::icons::MCP_POSTHOG, None),
        _ => return None,
    })
}

/// The hue (degrees / 360) for a service without a mark: its name's.
pub(crate) fn hue_for(name: &str) -> f32 {
    const HUES: [f32; 8] = [265.0, 215.0, 175.0, 40.0, 345.0, 235.0, 150.0, 25.0];
    let sum: u32 = name.bytes().map(u32::from).sum();
    HUES[sum as usize % HUES.len()] / 360.0
}

/// The custom-server dialog's fields, as typed.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct CustomForm {
    /// A command run on this computer (else a remote URL).
    pub local: bool,
    pub name: String,
    pub url: String,
    pub auth: McpAuthKind,
    pub token: String,
    pub headers: String,
    pub client_id: String,
    pub client_secret: String,
    pub scopes: String,
    pub command: String,
    pub args: String,
    pub env: String,
}

/// An OAuth app of the person's own: its client ID and (optional) secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OwnApp {
    pub id: String,
    pub secret: Option<String>,
}

/// What a custom form saves, and whether to sign in to it after.
#[derive(Debug, PartialEq)]
pub(crate) struct BuiltServer {
    pub request: UpsertMcpServerRequest,
    pub sign_in_after: bool,
    pub app: Option<OwnApp>,
}

/// The form as an upsert, or what's wrong with it in words for the person.
/// `editing` is the server it changes (what isn't typed again, its sign-in,
/// its secrets, the engine keeps).
pub(crate) fn build_custom(
    form: &CustomForm,
    editing: Option<&McpServerView>,
) -> Result<BuiltServer, String> {
    let name = form.name.trim();
    if name.is_empty() {
        return Err("Give the server a name.".into());
    }
    let mut request = UpsertMcpServerRequest {
        id: editing.map(|s| s.id.clone()),
        name: name.to_owned(),
        preset: editing.and_then(|s| s.preset.clone()),
        enabled: editing.is_none().then_some(true),
        ..Default::default()
    };
    let mut sign_in_after = false;
    let mut app = None;
    if form.local {
        let command = form.command.trim();
        if command.is_empty() {
            return Err("Enter the command to run.".into());
        }
        let env = parse_lines(&form.env, '=')
            .map_err(|line| format!("“{line}” isn't a variable. Write it as NAME=value."))?;
        request.transport = McpTransport::Stdio;
        request.command = Some(command.to_owned());
        request.args = split_args(&form.args);
        request.env = env;
        request.auth_kind = McpAuthKind::None;
    } else {
        let url = form.url.trim();
        if !valid_http_url(url) {
            return Err("Enter a URL starting with https://.".into());
        }
        request.transport = McpTransport::Http;
        request.url = Some(url.to_owned());
        request.auth_kind = form.auth;
        match form.auth {
            McpAuthKind::Bearer => {
                let token = form.token.trim();
                if !token.is_empty() {
                    request.bearer_token = Some(token.to_owned());
                } else if editing.is_none_or(|s| s.auth_kind != McpAuthKind::Bearer) {
                    return Err("Paste the API key or token.".into());
                }
            }
            McpAuthKind::Headers => {
                request.headers = parse_lines(&form.headers, ':')
                    .map_err(|line| format!("“{line}” isn't a header. Write it as Name: value."))?;
                if request.headers.is_empty()
                    && editing.is_none_or(|s| s.auth_kind != McpAuthKind::Headers)
                {
                    return Err("Add at least one header, as Name: value.".into());
                }
            }
            McpAuthKind::OAuth => {
                let id = form.client_id.trim();
                let secret = form.client_secret.trim();
                if !id.is_empty() {
                    request.oauth_client_id = Some(id.to_owned());
                    app = Some(OwnApp {
                        id: id.to_owned(),
                        secret: (!secret.is_empty()).then(|| secret.to_owned()),
                    });
                }
                if !secret.is_empty() {
                    request.oauth_client_secret = Some(secret.to_owned());
                }
                request.oauth_scopes = split_scopes(&form.scopes);
                sign_in_after = editing.is_none();
            }
            McpAuthKind::None => {}
        }
    }
    Ok(BuiltServer {
        request,
        sign_in_after,
        app,
    })
}

/// The server an upsert made: the one that wasn't there before.
pub(crate) fn new_server<'a>(
    before: &HashSet<String>,
    after: &'a McpServersSnapshot,
) -> Option<&'a McpServerView> {
    after.servers.iter().find(|s| !before.contains(&s.id))
}

fn ids(snapshot: Option<&McpServersSnapshot>) -> HashSet<String> {
    snapshot
        .map(|s| s.servers.iter().map(|s| s.id.clone()).collect())
        .unwrap_or_default()
}

// ---- agents' requests (answered app-wide: shell/mcp_requests.rs) ----

/// The requests waiting for the person, oldest first.
pub(crate) fn pending_requests(snapshot: &McpServersSnapshot) -> Vec<&McpRequestView> {
    let mut out: Vec<&McpRequestView> = snapshot
        .requests
        .iter()
        .filter(|r| r.status == McpRequestStatus::Pending)
        .collect();
    out.sort_by_key(|r| r.created_at);
    out
}

/// The request the app-wide notice shows: the oldest one waiting that no
/// answer is under way for. `None` takes no room.
pub(crate) fn notice_request<'a>(
    snapshot: Option<&'a McpServersSnapshot>,
    answering: &HashSet<String>,
) -> Option<(&'a McpRequestView, usize)> {
    let pending = pending_requests(snapshot?);
    let waiting = pending.len();
    pending
        .into_iter()
        .find(|r| !answering.contains(&r.id))
        .map(|r| (r, waiting))
}

/// "An agent asks to add Linear · Work".
pub(crate) fn request_title(request: &McpRequestView) -> String {
    match &request.change {
        McpChange::Add { .. } => format!("An agent asks to add {}", request.title),
        McpChange::Remove { .. } => format!("An agent asks to remove {}", request.title),
        McpChange::SetEnabled { enabled: true, .. } => {
            format!("An agent asks to turn on {}", request.title)
        }
        McpChange::SetEnabled { enabled: false, .. } => {
            format!("An agent asks to turn off {}", request.title)
        }
    }
}

/// Who asked, and why, in their words: `Codex in “Fix the build”: “…”`.
pub(crate) fn request_who(request: &McpRequestView, chats: &[Chat]) -> String {
    let chat = request
        .chat_id
        .as_deref()
        .and_then(|id| chats.iter().find(|c| c.id == id));
    let who = match chat {
        Some(chat) => {
            let agent = chat
                .config
                .as_ref()
                .map(|c| agent_label(c.harness))
                .unwrap_or("An agent");
            match chat
                .title
                .as_deref()
                .map(str::trim)
                .filter(|t| !t.is_empty())
            {
                Some(title) => format!("{agent} in “{title}”"),
                None => format!("{agent} in a chat"),
            }
        }
        None => "An agent".into(),
    };
    match request
        .reason
        .as_deref()
        .map(str::trim)
        .filter(|r| !r.is_empty())
    {
        Some(reason) => format!("{who}: “{reason}”"),
        None => format!("{who} asked."),
    }
}

/// Exactly what would run or be reached, shown whole before it's allowed.
pub(crate) fn request_detail(request: &McpRequestView) -> Option<String> {
    match &request.change {
        McpChange::Add {
            command: Some(command),
            args,
            ..
        } => {
            let args = format_args(args);
            Some(if args.is_empty() {
                format!("Runs {command} on this computer")
            } else {
                format!("Runs {command} {args} on this computer")
            })
        }
        McpChange::Add { url: Some(url), .. } => Some(url.clone()),
        _ => None,
    }
}

fn agent_label(harness: HarnessId) -> &'static str {
    match accounts::provider_name(harness) {
        "this provider" => "An agent",
        name => name,
    }
}

// ---------------------------------------------------------------------------
// The page
// ---------------------------------------------------------------------------

/// The sign-in dialog's step.
#[derive(Debug, Clone, PartialEq)]
enum Step {
    /// Starting, then waiting on the browser (`flow` once started).
    Waiting {
        flow: Option<String>,
        url: Option<String>,
    },
    /// The OAuth app the server wants first: its client ID and secret.
    Client,
    /// An API key for a server that takes one.
    Key,
    /// Another account of `source`: its name (and key).
    Account,
    /// What went wrong, in words.
    Error(SharedString),
}

struct Connect {
    attempt: u64,
    /// The server signing in, once there is one.
    server: Option<String>,
    /// A preset not added yet (Client or Key first).
    preset: Option<String>,
    /// The account this is another of.
    source: Option<String>,
    /// A further account's sign-in (the browser may be signed in as the first).
    another: bool,
    step: Step,
    busy: bool,
}

struct Form {
    editing: Option<String>,
    local: bool,
    auth: McpAuthKind,
    own_app: bool,
    busy: bool,
    error: Option<SharedString>,
}

enum Dialog {
    Connect(Connect),
    Form(Form),
    Rename {
        id: String,
        busy: bool,
        error: Option<SharedString>,
    },
    Remove {
        ids: Vec<String>,
        name: String,
        busy: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum MenuTarget {
    Service(String),
    Account(String),
}

#[derive(Clone)]
enum MenuAction {
    SignIn(String),
    SignOut(String),
    Rename(String),
    Settings(String),
    RemoveAccount(String),
    RemoveService(Vec<String>, String),
}

/// One-line text fields the dialogs share, cleared as each opens.
struct Inputs {
    client_id: Entity<ComposerInput>,
    client_secret: Entity<ComposerInput>,
    key: Entity<ComposerInput>,
    account: Entity<ComposerInput>,
    rename: Entity<ComposerInput>,
    name: Entity<ComposerInput>,
    url: Entity<ComposerInput>,
    token: Entity<ComposerInput>,
    headers: Entity<ComposerInput>,
    form_client_id: Entity<ComposerInput>,
    form_client_secret: Entity<ComposerInput>,
    scopes: Entity<ComposerInput>,
    command: Entity<ComposerInput>,
    args: Entity<ComposerInput>,
    env: Entity<ComposerInput>,
}

pub struct McpPage {
    state: Entity<AppState>,
    scroll: widgets::PageScroll,
    inputs: Inputs,
    dialog: Option<Dialog>,
    /// Bumped per sign-in: answers to an earlier one are dropped.
    attempts: u64,
    /// The server whose sign-in this page is waiting on (its row spins).
    waiting_on: Option<String>,
    menu: popover::Popup<MenuTarget>,
    /// A switch flipped that the engine hasn't answered yet.
    pending_switch: Option<(String, bool)>,
    mcp_only: Loadable<CommutatorMcpOnlySettings>,
    pending_mcp_only: Option<(HarnessId, bool)>,
    refreshing: bool,
    copied: bool,
    /// Focused on the next frame (a dialog's first field).
    focus_next: Option<Entity<ComposerInput>>,
    error: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl McpPage {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let mut subscriptions = vec![cx.observe(&state, |_, _, cx| cx.notify())];
        // `lines`: a field of one entry a line (Shift-Enter starts the next).
        let mut make = |placeholder: &str, masked: bool, lines: bool, cx: &mut Context<Self>| {
            let placeholder = SharedString::from(placeholder.to_owned());
            let input = cx.new(|cx| {
                let input = ComposerInput::new(placeholder, cx).with_tab_stop();
                let input = if lines {
                    input.with_viewport_height(96.0)
                } else {
                    input.with_single_line()
                };
                if masked { input.with_masked() } else { input }
            });
            subscriptions.push(
                cx.subscribe(&input, |page: &mut Self, _, event, cx| match event {
                    ComposerInputEvent::Submitted => page.confirm(cx),
                    ComposerInputEvent::Edited => cx.notify(),
                    _ => {}
                }),
            );
            input
        };
        let inputs = Inputs {
            client_id: make("1234567890.1234567890", false, false, cx),
            client_secret: make("Client secret", true, false, cx),
            key: make("API key", true, false, cx),
            account: make("Personal, Work…", false, false, cx),
            rename: make("Personal, Work…", false, false, cx),
            name: make("My server", false, false, cx),
            url: make("https://mcp.example.com/mcp", false, false, cx),
            token: make("API key or token", true, false, cx),
            headers: make("X-Api-Key: …", false, true, cx),
            form_client_id: make("Client ID", false, false, cx),
            form_client_secret: make("Client secret", true, false, cx),
            scopes: make("The server's defaults", false, false, cx),
            command: make("npx", false, false, cx),
            args: make(
                "-y @modelcontextprotocol/server-filesystem ~/Documents",
                false,
                false,
                cx,
            ),
            env: make("API_KEY=…", false, true, cx),
        };
        let mut page = Self {
            state,
            scroll: widgets::PageScroll::default(),
            inputs,
            dialog: None,
            attempts: 0,
            waiting_on: None,
            menu: popover::Popup::default(),
            pending_switch: None,
            mcp_only: Loadable::Idle,
            pending_mcp_only: None,
            refreshing: false,
            copied: false,
            focus_next: None,
            error: None,
            _subscriptions: subscriptions,
        };
        page.refresh(cx);
        page.load_mcp_only(cx);
        page
    }

    fn snapshot<'a>(&self, cx: &'a Context<Self>) -> Option<&'a McpServersSnapshot> {
        self.state.read(cx).mcp_servers.as_ref()
    }

    fn server(&self, id: &str, cx: &Context<Self>) -> Option<McpServerView> {
        self.snapshot(cx)?
            .servers
            .iter()
            .find(|s| s.id == id)
            .cloned()
    }

    fn preset(&self, id: &str, cx: &Context<Self>) -> Option<McpPreset> {
        self.snapshot(cx)?
            .presets
            .iter()
            .find(|p| p.id == id)
            .cloned()
    }

    fn redirect_uri(&self, cx: &Context<Self>) -> String {
        self.snapshot(cx)
            .map(|s| s.client_redirect_uri.clone())
            .filter(|u| !u.is_empty())
            .unwrap_or_else(|| DEFAULT_REDIRECT_URI.to_owned())
    }

    // ---- RPC ----

    /// Call `method`; `done` gets the reply (or the error, in the engine's
    /// words) on the page.
    fn rpc(
        &mut self,
        method: &'static str,
        params: serde_json::Value,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, Result<serde_json::Value, String>, &mut Context<Self>) + 'static,
    ) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            done(self, Err("Commutator isn't connected yet.".into()), cx);
            return;
        };
        cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(method, params)
                .await
                .map_err(|e| e.to_string());
            this.update(cx, |page, cx| {
                done(page, result, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// A mutation's reply is the snapshot after it: painted at once, before
    /// the watch brings the same.
    fn apply_reply(
        &mut self,
        value: &serde_json::Value,
        cx: &mut Context<Self>,
    ) -> Option<McpServersSnapshot> {
        let snapshot = serde_json::from_value::<McpServersSnapshot>(value.clone()).ok()?;
        let applied = snapshot.clone();
        self.state.update(cx, |state, cx| {
            if state.apply_mcp_servers(applied) {
                cx.notify();
            }
        });
        Some(snapshot)
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.state.read(cx).engine().is_none() {
            return;
        }
        self.refreshing = true;
        self.rpc(
            methods::REFRESH_MCP_SERVERS,
            serde_json::json!({}),
            cx,
            |page, result, cx| {
                page.refreshing = false;
                match result {
                    Ok(value) => {
                        page.apply_reply(&value, cx);
                    }
                    Err(error) => page.error = Some(format!("Couldn't load MCP servers: {error}")),
                }
            },
        );
        cx.notify();
    }

    fn load_mcp_only(&mut self, cx: &mut Context<Self>) {
        if self.state.read(cx).engine().is_none() {
            return;
        }
        self.mcp_only = Loadable::Loading;
        self.rpc(
            methods::GET_COMMUTATOR_MCP_ONLY,
            serde_json::json!({}),
            cx,
            |page, result, _| {
                page.mcp_only = match result.and_then(|v| {
                    serde_json::from_value::<CommutatorMcpOnlySettings>(v)
                        .map_err(|e| e.to_string())
                }) {
                    Ok(settings) => Loadable::Ready(settings),
                    Err(error) => Loadable::Error(error),
                };
            },
        );
    }

    fn set_mcp_only(&mut self, harness: HarnessId, enabled: bool, cx: &mut Context<Self>) {
        self.pending_mcp_only = Some((harness, enabled));
        let params = serde_json::json!({ "harness": harness, "enabled": enabled });
        self.rpc(
            methods::SET_COMMUTATOR_MCP_ONLY,
            params,
            cx,
            move |page, result, _| {
                if page.pending_mcp_only == Some((harness, enabled)) {
                    page.pending_mcp_only = None;
                }
                match result.and_then(|v| {
                    serde_json::from_value::<CommutatorMcpOnlySettings>(v)
                        .map_err(|e| e.to_string())
                }) {
                    Ok(settings) => page.mcp_only = Loadable::Ready(settings),
                    Err(error) => page.error = Some(error),
                }
            },
        );
        cx.notify();
    }

    fn set_enabled(
        &mut self,
        ids: Vec<String>,
        name: String,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(first) = ids.first() {
            self.pending_switch = Some((first.clone(), enabled));
        }
        for id in ids {
            let params = serde_json::json!({ "id": id, "enabled": enabled });
            let name = name.clone();
            self.rpc(
                methods::SET_MCP_SERVER_ENABLED,
                params,
                cx,
                move |page, result, cx| {
                    if page.pending_switch.as_ref().is_some_and(|(p, _)| *p == id) {
                        page.pending_switch = None;
                    }
                    match result {
                        Ok(value) => {
                            page.apply_reply(&value, cx);
                        }
                        Err(error) => {
                            page.error =
                                Some(format!("Couldn't change {name}: {}", friendly(&error)))
                        }
                    }
                },
            );
        }
        cx.notify();
    }

    fn sign_out(&mut self, id: String, cx: &mut Context<Self>) {
        let name = self
            .server(&id, cx)
            .map(|s| full_name(&s))
            .unwrap_or_default();
        self.rpc(
            methods::DISCONNECT_MCP_AUTH,
            serde_json::json!({ "id": id }),
            cx,
            move |page, result, cx| match result {
                Ok(value) => {
                    page.apply_reply(&value, cx);
                    crate::toast::info(cx, format!("Signed out of {name}"));
                }
                Err(error) => page.error = Some(friendly(&error)),
            },
        );
    }

    // ---- signing in ----

    /// Sign in to server `id` in the browser: the dialog waits on it, then
    /// closes once connected (or says why not). App-wide entry point too
    /// (an agent's request allowed: `shell/mcp_requests.rs`).
    pub(crate) fn sign_in(&mut self, id: String, cx: &mut Context<Self>) {
        let another = self.server(&id, cx).is_some_and(|server| {
            self.snapshot(cx).is_some_and(|snapshot| {
                let key = service_key(&server);
                snapshot
                    .servers
                    .iter()
                    .filter(|s| service_key(s) == key)
                    .count()
                    > 1
            })
        });
        self.start_sign_in(id, None, another, cx);
    }

    fn start_sign_in(
        &mut self,
        id: String,
        app: Option<OwnApp>,
        another: bool,
        cx: &mut Context<Self>,
    ) {
        self.cancel_flow(cx);
        self.attempts += 1;
        let attempt = self.attempts;
        let preset = self.server(&id, cx).and_then(|s| s.preset);
        self.dialog = Some(Dialog::Connect(Connect {
            attempt,
            server: Some(id.clone()),
            preset,
            source: None,
            another,
            step: Step::Waiting {
                flow: None,
                url: None,
            },
            busy: false,
        }));
        self.waiting_on = Some(id.clone());
        let params = serde_json::json!({
            "id": id,
            "clientId": app.as_ref().map(|a| a.id.clone()),
            "clientSecret": app.as_ref().and_then(|a| a.secret.clone()),
        });
        self.rpc(
            methods::START_MCP_AUTH,
            params,
            cx,
            move |page, result, cx| {
                let started = result.and_then(|v| {
                    serde_json::from_value::<StartMcpAuthResponse>(v).map_err(|e| e.to_string())
                });
                let Some(Dialog::Connect(connect)) = page
                    .dialog
                    .as_mut()
                    .filter(|d| matches!(d, Dialog::Connect(c) if c.attempt == attempt))
                else {
                    // Closed (or another started) meanwhile: let this one go.
                    if let Ok(started) = started {
                        page.rpc(
                            methods::CANCEL_MCP_AUTH,
                            serde_json::json!({ "flowId": started.flow_id }),
                            cx,
                            |_, _, _| {},
                        );
                    }
                    return;
                };
                match started {
                    Ok(started) => {
                        if !accounts::is_openable_login_url(&started.auth_url) {
                            connect.step = Step::Error(
                                "Commutator's sign-in page isn't a web address to open.".into(),
                            );
                            page.waiting_on = None;
                            return;
                        }
                        accounts::open_login_url(&started.auth_url, cx);
                        connect.step = Step::Waiting {
                            flow: Some(started.flow_id.clone()),
                            url: Some(started.auth_url),
                        };
                        page.poll(attempt, started.flow_id, cx);
                    }
                    Err(error) => page.settle_error(attempt, &error, cx),
                }
            },
        );
        cx.notify();
    }

    /// Ask after the sign-in every second until it lands or fails.
    fn poll(&mut self, attempt: u64, flow: String, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(AUTH_POLL_INTERVAL).await;
                let result = engine
                    .client()
                    .call(
                        methods::POLL_MCP_AUTH,
                        serde_json::json!({ "flowId": flow }),
                    )
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|v| {
                        serde_json::from_value::<PollMcpAuthResponse>(v).map_err(|e| e.to_string())
                    });
                let over = this.update(cx, |page, cx| page.apply_poll(attempt, result, cx));
                if !matches!(over, Ok(false)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// One poll's answer: `true` once there's nothing more to wait for.
    fn apply_poll(
        &mut self,
        attempt: u64,
        result: Result<PollMcpAuthResponse, String>,
        cx: &mut Context<Self>,
    ) -> bool {
        let current = matches!(
            &self.dialog,
            Some(Dialog::Connect(c)) if c.attempt == attempt && matches!(c.step, Step::Waiting { .. })
        );
        if !current {
            return true;
        }
        match result {
            Ok(poll) => match poll.status {
                McpAuthFlowStatus::Pending => return false,
                McpAuthFlowStatus::Completed => {
                    let name = self.connect_name(cx);
                    self.dialog = None;
                    self.waiting_on = None;
                    crate::toast::success(cx, format!("{name} connected"));
                    self.refresh(cx);
                }
                McpAuthFlowStatus::Cancelled => {
                    self.dialog = None;
                    self.waiting_on = None;
                }
                McpAuthFlowStatus::Failed => {
                    let error = poll.error.unwrap_or_default();
                    self.settle_error(attempt, &error, cx);
                }
            },
            Err(error) => self.settle_error(attempt, &error, cx),
        }
        cx.notify();
        true
    }

    /// A sign-in that didn't start or didn't land: the app it wants, or why.
    fn settle_error(&mut self, attempt: u64, error: &str, cx: &mut Context<Self>) {
        self.waiting_on = None;
        let Some(Dialog::Connect(connect)) = self.dialog.as_mut() else {
            return;
        };
        if connect.attempt != attempt {
            return;
        }
        connect.busy = false;
        if wants_client(error) {
            connect.step = Step::Client;
            self.clear(
                &[
                    self.inputs.client_id.clone(),
                    self.inputs.client_secret.clone(),
                ],
                cx,
            );
            self.focus_next = Some(self.inputs.client_id.clone());
        } else {
            connect.step = Step::Error(friendly(error).into());
        }
        cx.notify();
    }

    /// The flow the dialog waits on, cancelled (closing it, or starting over).
    fn cancel_flow(&mut self, cx: &mut Context<Self>) {
        if let Some(Dialog::Connect(Connect {
            step: Step::Waiting {
                flow: Some(flow), ..
            },
            ..
        })) = &self.dialog
        {
            let params = serde_json::json!({ "flowId": flow });
            self.rpc(methods::CANCEL_MCP_AUTH, params, cx, |_, _, _| {});
        }
        self.waiting_on = None;
    }

    fn connect_name(&self, cx: &Context<Self>) -> String {
        let Some(Dialog::Connect(connect)) = &self.dialog else {
            return String::new();
        };
        if let Some(server) = connect.server.as_deref().and_then(|id| self.server(id, cx)) {
            return full_name(&server);
        }
        if let Some(source) = connect.source.as_deref().and_then(|id| self.server(id, cx)) {
            return source.name;
        }
        connect
            .preset
            .as_deref()
            .and_then(|id| self.preset(id, cx))
            .map(|p| p.name)
            .unwrap_or_default()
    }

    fn clear(&self, inputs: &[Entity<ComposerInput>], cx: &mut Context<Self>) {
        for input in inputs {
            input.update(cx, |input, cx| input.set_text("", cx));
        }
    }

    fn text(&self, input: &Entity<ComposerInput>, cx: &Context<Self>) -> String {
        input.read(cx).text().trim().to_owned()
    }

    /// Connect, from the list of servers to add.
    fn connect_preset(&mut self, preset: McpPreset, cx: &mut Context<Self>) {
        let step = match preset.auth_kind {
            McpAuthKind::Bearer | McpAuthKind::Headers => Some(Step::Key),
            McpAuthKind::OAuth if preset.client_required => Some(Step::Client),
            _ => None,
        };
        if let Some(step) = step {
            self.attempts += 1;
            let first = if step == Step::Key {
                self.clear(&[self.inputs.key.clone()], cx);
                self.inputs.key.clone()
            } else {
                self.clear(
                    &[
                        self.inputs.client_id.clone(),
                        self.inputs.client_secret.clone(),
                    ],
                    cx,
                );
                self.inputs.client_id.clone()
            };
            self.focus_next = Some(first);
            self.dialog = Some(Dialog::Connect(Connect {
                attempt: self.attempts,
                server: None,
                preset: Some(preset.id.clone()),
                source: None,
                another: false,
                step,
                busy: false,
            }));
            cx.notify();
            return;
        }
        let before = ids(self.snapshot(cx));
        let request = preset_request(&preset);
        self.upsert(request, cx, move |page, result, cx| match result {
            Ok(after) => {
                let made = new_server(&before, &after).cloned();
                match made {
                    Some(server) if server.auth_kind == McpAuthKind::OAuth => {
                        page.start_sign_in(server.id, None, false, cx)
                    }
                    _ => crate::toast::success(cx, format!("{} added", preset.name)),
                }
            }
            Err(error) => {
                page.error = Some(format!(
                    "Couldn't add {}: {}",
                    preset.name,
                    friendly(&error)
                ))
            }
        });
    }

    fn upsert(
        &mut self,
        request: UpsertMcpServerRequest,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, Result<McpServersSnapshot, String>, &mut Context<Self>) + 'static,
    ) {
        let params = match serde_json::to_value(&request) {
            Ok(params) => params,
            Err(error) => return done(self, Err(error.to_string()), cx),
        };
        self.rpc(
            methods::UPSERT_MCP_SERVER,
            params,
            cx,
            move |page, result, cx| {
                let result = result.and_then(|value| {
                    page.apply_reply(&value, cx)
                        .ok_or_else(|| "Commutator's answer wasn't a server list.".to_owned())
                });
                done(page, result, cx);
            },
        );
    }

    /// Another account of `source`'s service: a name for it (and a key),
    /// then its sign-in.
    fn add_account(&mut self, source: &McpServerView, cx: &mut Context<Self>) {
        self.attempts += 1;
        self.clear(&[self.inputs.account.clone(), self.inputs.key.clone()], cx);
        self.focus_next = Some(self.inputs.account.clone());
        self.dialog = Some(Dialog::Connect(Connect {
            attempt: self.attempts,
            server: None,
            preset: source.preset.clone(),
            source: Some(source.id.clone()),
            another: true,
            step: Step::Account,
            busy: false,
        }));
        cx.notify();
    }

    /// What's wrong with the account name typed: `Some("")` while there's
    /// nothing to say yet (a key still to paste).
    fn account_problem(&self, cx: &Context<Self>) -> Option<String> {
        let Some(Dialog::Connect(Connect {
            source: Some(source),
            ..
        })) = &self.dialog
        else {
            return Some(String::new());
        };
        let snapshot = self.snapshot(cx)?;
        let source = snapshot.servers.iter().find(|s| s.id == *source)?;
        let typed = self.text(&self.inputs.account, cx);
        if let Some(taken) = account_taken(
            &snapshot.servers,
            &McpServerView {
                id: String::new(),
                ..source.clone()
            },
            &typed,
        ) {
            return Some(format!(
                "You already have a {} account called “{taken}”.",
                source.name
            ));
        }
        if source.auth_kind == McpAuthKind::Bearer && self.text(&self.inputs.key, cx).is_empty() {
            return Some(String::new());
        }
        None
    }

    /// The dialog's way on, by its step (also Enter in one of its fields).
    fn confirm(&mut self, cx: &mut Context<Self>) {
        match &self.dialog {
            Some(Dialog::Connect(_)) => self.confirm_connect(cx),
            Some(Dialog::Form(_)) => self.submit_form(cx),
            Some(Dialog::Rename { .. }) => self.save_rename(cx),
            Some(Dialog::Remove { .. }) => self.confirm_remove(cx),
            None => {}
        }
    }

    fn confirm_connect(&mut self, cx: &mut Context<Self>) {
        let Some(Dialog::Connect(connect)) = &self.dialog else {
            return;
        };
        if connect.busy {
            return;
        }
        let attempt = connect.attempt;
        let (server, preset, source, another) = (
            connect.server.clone(),
            connect.preset.clone(),
            connect.source.clone(),
            connect.another,
        );
        match connect.step.clone() {
            Step::Waiting { .. } => {}
            Step::Error(_) => {
                if let (Some(_), None) = (&source, &server) {
                    if let Some(Dialog::Connect(c)) = self.dialog.as_mut() {
                        c.step = Step::Account;
                    }
                } else if let Some(id) = server {
                    self.start_sign_in(id, None, another, cx);
                } else if let Some(preset) = preset.and_then(|id| self.preset(&id, cx)) {
                    self.dialog = None;
                    self.connect_preset(preset, cx);
                }
            }
            Step::Client => {
                let id = self.text(&self.inputs.client_id, cx);
                if id.is_empty() {
                    return;
                }
                let secret = self.text(&self.inputs.client_secret, cx);
                let app = OwnApp {
                    id,
                    secret: (!secret.is_empty()).then_some(secret),
                };
                if let Some(server) = server {
                    self.start_sign_in(server, Some(app), another, cx);
                    return;
                }
                let Some(preset) = preset.and_then(|id| self.preset(&id, cx)) else {
                    return;
                };
                self.set_busy(attempt, true);
                let before = ids(self.snapshot(cx));
                let mut request = preset_request(&preset);
                request.oauth_client_id = Some(app.id.clone());
                request.oauth_client_secret = app.secret.clone();
                self.upsert(request, cx, move |page, result, cx| {
                    page.set_busy(attempt, false);
                    match result {
                        Ok(after) => {
                            if let Some(made) = new_server(&before, &after) {
                                let id = made.id.clone();
                                page.start_sign_in(id, Some(app), false, cx);
                            }
                        }
                        Err(error) => page.settle_error(attempt, &error, cx),
                    }
                });
            }
            Step::Key => {
                let value = self.text(&self.inputs.key, cx);
                let Some(preset) = preset.and_then(|id| self.preset(&id, cx)) else {
                    return;
                };
                if value.is_empty() {
                    return;
                }
                let mut request = preset_request(&preset);
                if preset.auth_kind == McpAuthKind::Headers {
                    let header = preset
                        .header_name
                        .clone()
                        .unwrap_or_else(|| "Authorization".into());
                    request.headers = [(header, value)].into();
                } else {
                    request.bearer_token = Some(value);
                }
                self.set_busy(attempt, true);
                self.upsert(request, cx, move |page, result, cx| {
                    page.set_busy(attempt, false);
                    match result {
                        Ok(_) => {
                            page.dialog = None;
                            crate::toast::success(cx, format!("{} connected", preset.name));
                        }
                        Err(error) => page.settle_error(attempt, &error, cx),
                    }
                });
            }
            Step::Account => {
                if self.account_problem(cx).is_some() {
                    return;
                }
                let Some(source) = source.and_then(|id| self.server(&id, cx)) else {
                    return;
                };
                let mut request = UpsertMcpServerRequest {
                    name: source.name.clone(),
                    preset: source.preset.clone(),
                    transport: source.transport,
                    url: source.url.clone(),
                    auth_kind: source.auth_kind,
                    account_label: Some(self.text(&self.inputs.account, cx)),
                    enabled: Some(true),
                    ..Default::default()
                };
                if source.auth_kind == McpAuthKind::Bearer {
                    request.bearer_token = Some(self.text(&self.inputs.key, cx));
                }
                let before = ids(self.snapshot(cx));
                self.set_busy(attempt, true);
                self.upsert(request, cx, move |page, result, cx| {
                    page.set_busy(attempt, false);
                    match result {
                        Ok(after) => {
                            let Some(made) = new_server(&before, &after).cloned() else {
                                return;
                            };
                            if made.auth_kind == McpAuthKind::OAuth {
                                page.start_sign_in(made.id, None, true, cx);
                            } else {
                                page.dialog = None;
                                crate::toast::success(
                                    cx,
                                    format!("{} connected", full_name(&made)),
                                );
                            }
                        }
                        Err(error) => page.settle_error(attempt, &error, cx),
                    }
                });
            }
        }
        cx.notify();
    }

    fn set_busy(&mut self, attempt: u64, busy: bool) {
        if let Some(Dialog::Connect(connect)) = self.dialog.as_mut()
            && connect.attempt == attempt
        {
            connect.busy = busy;
        }
    }

    fn close_dialog(&mut self, cx: &mut Context<Self>) {
        if matches!(self.dialog, Some(Dialog::Connect(_))) {
            self.cancel_flow(cx);
        }
        self.dialog = None;
        cx.notify();
    }

    /// Escape that reached Settings unclaimed closes a menu or dialog first.
    pub(crate) fn dismiss_on_escape(&mut self, cx: &mut Context<Self>) -> bool {
        if self.menu.is_open() {
            self.close_menu(cx);
            return true;
        }
        if self.dialog.is_none() {
            return false;
        }
        self.close_dialog(cx);
        true
    }

    // ---- custom servers, renames, removals ----

    fn open_form(&mut self, editing: Option<&McpServerView>, cx: &mut Context<Self>) {
        let i = &self.inputs;
        let all = [
            i.name.clone(),
            i.url.clone(),
            i.token.clone(),
            i.headers.clone(),
            i.form_client_id.clone(),
            i.form_client_secret.clone(),
            i.scopes.clone(),
            i.command.clone(),
            i.args.clone(),
            i.env.clone(),
        ];
        self.clear(&all, cx);
        let mut form = Form {
            editing: None,
            local: false,
            auth: McpAuthKind::OAuth,
            own_app: false,
            busy: false,
            error: None,
        };
        if let Some(server) = editing {
            form.editing = Some(server.id.clone());
            form.local = server.transport == McpTransport::Stdio;
            form.auth = server.auth_kind;
            let set = |input: &Entity<ComposerInput>, text: String, cx: &mut Context<Self>| {
                input.update(cx, |input, cx| input.set_text(text, cx));
            };
            set(&self.inputs.name, server.name.clone(), cx);
            set(&self.inputs.url, server.url.clone().unwrap_or_default(), cx);
            set(
                &self.inputs.command,
                server.command.clone().unwrap_or_default(),
                cx,
            );
            set(&self.inputs.args, format_args(&server.args), cx);
            set(&self.inputs.scopes, server.scopes.join(" "), cx);
        }
        self.focus_next = Some(self.inputs.name.clone());
        self.dialog = Some(Dialog::Form(form));
        cx.notify();
    }

    /// The form's fields as typed (headers and variables one a line).
    fn form_values(&self, form: &Form, cx: &Context<Self>) -> CustomForm {
        let lines = |input: &Entity<ComposerInput>| input.read(cx).text().to_owned();
        CustomForm {
            local: form.local,
            name: self.text(&self.inputs.name, cx),
            url: self.text(&self.inputs.url, cx),
            auth: form.auth,
            token: self.text(&self.inputs.token, cx),
            headers: lines(&self.inputs.headers),
            client_id: self.text(&self.inputs.form_client_id, cx),
            client_secret: self.text(&self.inputs.form_client_secret, cx),
            scopes: self.text(&self.inputs.scopes, cx),
            command: self.text(&self.inputs.command, cx),
            args: self.inputs.args.read(cx).text().to_owned(),
            env: lines(&self.inputs.env),
        }
    }

    fn submit_form(&mut self, cx: &mut Context<Self>) {
        let Some(Dialog::Form(form)) = &self.dialog else {
            return;
        };
        if form.busy {
            return;
        }
        let editing = form.editing.as_deref().and_then(|id| self.server(id, cx));
        let values = self.form_values(form, cx);
        let built = match build_custom(&values, editing.as_ref()) {
            Ok(built) => built,
            Err(error) => {
                if let Some(Dialog::Form(form)) = self.dialog.as_mut() {
                    form.error = Some(error.into());
                }
                cx.notify();
                return;
            }
        };
        if let Some(Dialog::Form(form)) = self.dialog.as_mut() {
            form.busy = true;
            form.error = None;
        }
        let saved_name = editing
            .as_ref()
            .map(full_name)
            .unwrap_or_else(|| values.name.clone());
        let before = ids(self.snapshot(cx));
        let BuiltServer {
            request,
            sign_in_after,
            app,
        } = built;
        let was_editing = editing.is_some();
        self.upsert(request, cx, move |page, result, cx| match result {
            Ok(after) => {
                page.dialog = None;
                match new_server(&before, &after).cloned() {
                    Some(made) if sign_in_after => page.start_sign_in(made.id, app, false, cx),
                    _ if was_editing => crate::toast::success(cx, format!("{saved_name} saved")),
                    _ => crate::toast::success(cx, format!("{saved_name} added")),
                }
            }
            Err(error) => {
                if let Some(Dialog::Form(form)) = page.dialog.as_mut() {
                    form.busy = false;
                    form.error = Some(friendly(&error).into());
                }
            }
        });
        cx.notify();
    }

    fn open_rename(&mut self, server: &McpServerView, cx: &mut Context<Self>) {
        let label = server.account_label.clone().unwrap_or_default();
        self.inputs
            .rename
            .update(cx, |input, cx| input.set_text(label, cx));
        self.focus_next = Some(self.inputs.rename.clone());
        self.dialog = Some(Dialog::Rename {
            id: server.id.clone(),
            busy: false,
            error: None,
        });
        cx.notify();
    }

    fn rename_problem(&self, id: &str, cx: &Context<Self>) -> Option<String> {
        let snapshot = self.snapshot(cx)?;
        let server = snapshot.servers.iter().find(|s| s.id == id)?;
        let typed = self.text(&self.inputs.rename, cx);
        account_taken(&snapshot.servers, server, &typed).map(|taken| {
            format!(
                "You already have a {} account called “{taken}”.",
                server.name
            )
        })
    }

    fn save_rename(&mut self, cx: &mut Context<Self>) {
        let Some(Dialog::Rename {
            id, busy: false, ..
        }) = &self.dialog
        else {
            return;
        };
        let id = id.clone();
        if self.rename_problem(&id, cx).is_some() {
            return;
        }
        let Some(server) = self.server(&id, cx) else {
            return;
        };
        // Everything it has, as it has it, and the new name: what isn't
        // given (its sign-in, its environment) the engine keeps.
        let request = UpsertMcpServerRequest {
            id: Some(server.id.clone()),
            name: server.name.clone(),
            preset: server.preset.clone(),
            transport: server.transport,
            url: server.url.clone(),
            command: server.command.clone(),
            args: server.args.clone(),
            auth_kind: server.auth_kind,
            account_label: Some(self.text(&self.inputs.rename, cx)),
            ..Default::default()
        };
        if let Some(Dialog::Rename { busy, .. }) = self.dialog.as_mut() {
            *busy = true;
        }
        self.upsert(request, cx, |page, result, _| match result {
            Ok(_) => page.dialog = None,
            Err(error) => {
                if let Some(Dialog::Rename {
                    busy, error: slot, ..
                }) = page.dialog.as_mut()
                {
                    *busy = false;
                    *slot = Some(friendly(&error).into());
                }
            }
        });
        cx.notify();
    }

    fn confirm_remove(&mut self, cx: &mut Context<Self>) {
        let Some(Dialog::Remove { ids, name, busy }) = self.dialog.as_mut() else {
            return;
        };
        if *busy {
            return;
        }
        *busy = true;
        let (ids, name) = (ids.clone(), name.clone());
        self.remove_next(ids, 0, name, cx);
        cx.notify();
    }

    /// One after another: each answer is the list as it then stands.
    fn remove_next(&mut self, ids: Vec<String>, at: usize, name: String, cx: &mut Context<Self>) {
        let Some(id) = ids.get(at).cloned() else {
            self.dialog = None;
            crate::toast::info(cx, format!("{name} removed"));
            return;
        };
        self.rpc(
            methods::DELETE_MCP_SERVER,
            serde_json::json!({ "id": id }),
            cx,
            move |page, result, cx| match result {
                Ok(value) => {
                    page.apply_reply(&value, cx);
                    page.remove_next(ids, at + 1, name, cx);
                }
                Err(error) => {
                    page.dialog = None;
                    page.error = Some(format!("Couldn't remove {name}: {}", friendly(&error)));
                }
            },
        );
    }

    // ---- menus ----

    fn close_menu(&mut self, cx: &mut Context<Self>) {
        if self.menu.begin_close() {
            popover::reap_popup(cx, |page: &mut Self| &mut page.menu);
        }
        cx.notify();
    }

    fn run_menu_action(&mut self, action: MenuAction, cx: &mut Context<Self>) {
        self.close_menu(cx);
        match action {
            MenuAction::SignIn(id) => self.sign_in(id, cx),
            MenuAction::SignOut(id) => self.sign_out(id, cx),
            MenuAction::Rename(id) => {
                if let Some(server) = self.server(&id, cx) {
                    self.open_rename(&server, cx);
                }
            }
            MenuAction::Settings(id) => {
                if let Some(server) = self.server(&id, cx) {
                    self.open_form(Some(&server), cx);
                }
            }
            MenuAction::RemoveAccount(id) => {
                if let Some(server) = self.server(&id, cx) {
                    self.dialog = Some(Dialog::Remove {
                        ids: vec![id],
                        name: full_name(&server),
                        busy: false,
                    });
                }
            }
            MenuAction::RemoveService(ids, name) => {
                self.dialog = Some(Dialog::Remove {
                    ids,
                    name,
                    busy: false,
                });
            }
        }
        cx.notify();
    }

    fn copy(&mut self, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
        self.copied = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1400))
                .await;
            this.update(cx, |page, cx| {
                page.copied = false;
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn on_scroll_hovered(&mut self, hovered: &bool, _: &mut Window, cx: &mut Context<Self>) {
        if self.scroll.set_list_hovered(*hovered) {
            cx.notify();
        }
    }
}

/// A preset as a new server (its address and kind of sign-in its own).
fn preset_request(preset: &McpPreset) -> UpsertMcpServerRequest {
    UpsertMcpServerRequest {
        name: preset.name.clone(),
        preset: Some(preset.id.clone()),
        transport: preset.transport,
        url: (!preset.url.is_empty()).then(|| preset.url.clone()),
        auth_kind: preset.auth_kind,
        enabled: Some(true),
        ..Default::default()
    }
}

// ---------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------

/// A service's mark on its tile: its brand's, else its initial on its hue.
fn logo(theme: &Theme, icon: Option<&str>, name: &str, size: f32) -> AnyElement {
    let tile = div()
        .flex_none()
        .size(px(size))
        .rounded(px(size * 0.28))
        .flex()
        .items_center()
        .justify_center();
    if let Some((path, tint)) = icon.and_then(brand_mark) {
        return tile
            .bg(theme.wash(0.06))
            .child(
                crate::icons::icon(path)
                    .size(px(size * 0.46))
                    .text_color(tint.unwrap_or(theme.text)),
            )
            .into_any_element();
    }
    let hue = hue_for(name);
    let initial: SharedString = name
        .trim()
        .chars()
        .next()
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "?".into())
        .into();
    tile.bg(gpui::hsla(hue, 0.55, 0.55, 0.16))
        .text_size(crate::typography::ui_rems(size * 0.4))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(gpui::hsla(hue, 0.6, 0.62, 1.0))
        .child(initial)
        .into_any_element()
}

fn plus_tile(theme: &Theme, size: f32) -> AnyElement {
    div()
        .flex_none()
        .size(px(size))
        .rounded(px(size * 0.28))
        .bg(theme.wash(0.06))
        .flex()
        .items_center()
        .justify_center()
        .child(
            crate::icons::icon(crate::icons::PLUS)
                .size(px(16.0))
                .text_color(theme.text_muted),
        )
        .into_any_element()
}

fn meta_text(text: impl Into<SharedString>) -> AnyElement {
    div().child(text.into()).into_any_element()
}

impl McpPage {
    fn switch(
        &self,
        theme: &Theme,
        key: String,
        on: bool,
        label: String,
        cx: &mut Context<Self>,
        flip: impl Fn(&mut Self, &mut Context<Self>) + Clone + 'static,
    ) -> AnyElement {
        let keyed = flip.clone();
        widgets::toggle_switch(theme, on, key.clone())
            .id(SharedString::from(format!("mcp-switch-{key}")))
            .cursor_pointer()
            .tab_index(0)
            .role(gpui::Role::Switch)
            .aria_label(label)
            .aria_toggled(if on {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            })
            .focus_visible(|s| s.border_2().border_color(theme.accent).opacity(1.0))
            .on_click(cx.listener(move |page, _, _, cx| flip(page, cx)))
            .on_key_down(cx.listener(move |page, event: &gpui::KeyDownEvent, _, cx| {
                if !event.is_held && matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    keyed(page, cx);
                    cx.stop_propagation();
                }
            }))
            .into_any_element()
    }

    /// The `⋯` at a row's end and, when open, its menu.
    fn more_button(
        &self,
        theme: &Theme,
        target: MenuTarget,
        label: String,
        items: Vec<(&'static str, String, bool, MenuAction)>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = match &target {
            MenuTarget::Service(key) => format!("service-{key}"),
            MenuTarget::Account(id) => format!("account-{id}"),
        };
        let open = self.menu.get() == Some(&target);
        let pressed = target.clone();
        let opened = target.clone();
        let mut more = widgets::action_button(theme, widgets::ActionTone::Quiet)
            .id(SharedString::from(format!("mcp-more-{key}")))
            .w(px(28.0))
            .px_0()
            .justify_center()
            .when(open, |el| el.bg(theme.glass_hover()))
            .tab_index(0)
            .role(gpui::Role::Button)
            .aria_label(label)
            .aria_expanded(open)
            .focus_visible(|s| s.border_2().border_color(theme.accent))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |page, _, _, _| {
                    page.menu
                        .note_trigger_press_matching(|open| *open == pressed);
                }),
            )
            .on_click(cx.listener(move |page, _, _, cx| {
                cx.stop_propagation();
                if page.menu.take_press_was_open() {
                    page.close_menu(cx);
                } else {
                    page.menu.open(opened.clone());
                    cx.notify();
                }
            }))
            .child(
                crate::icons::icon(crate::icons::MORE_HORIZONTAL)
                    .size(px(16.0))
                    .text_color(theme.text_muted),
            );
        if open {
            let popup = Theme::of(cx).for_popup();
            let mut menu = popover::popover_card(&popup)
                .w(px(220.0))
                .flex()
                .flex_col()
                .on_mouse_down_out(cx.listener(|page, _, _, cx| page.close_menu(cx)));
            for (ix, (icon, text, danger, action)) in items.into_iter().enumerate() {
                let id = format!("mcp-menu-{key}-{ix}");
                menu = menu.child(
                    popover::menu_row(&popup, false, id.clone())
                        .id(SharedString::from(id))
                        .when(danger, |row| row.text_color(popup.danger_muted))
                        .on_click(cx.listener(move |page, _, _, cx| {
                            page.run_menu_action(action.clone(), cx)
                        }))
                        .child(
                            crate::icons::icon(icon)
                                .size(px(14.0))
                                .flex_none()
                                .text_color(if danger {
                                    popup.danger_muted
                                } else {
                                    popup.text_muted
                                }),
                        )
                        .child(SharedString::from(text)),
                );
            }
            more = more.relative().child(popover::anchored_menu_below_end(
                format!("mcp-menu-{key}"),
                menu.into_any_element(),
                self.menu.closing_since(),
            ));
        }
        more.into_any_element()
    }

    fn agent_badge(&self, theme: &Theme, agent_name: &str) -> Option<AnyElement> {
        (!agent_name.is_empty()).then(|| {
            div()
                .id(SharedString::from(format!("mcp-agent-name-{agent_name}")))
                .child(
                    widgets::badge(theme, agent_name.to_owned())
                        .font_family(theme.font_mono.clone()),
                )
                .tooltip(widgets::text_tooltip("The name your agents see it by"))
                .into_any_element()
        })
    }

    fn sign_in_control(
        &self,
        server: &McpServerView,
        state: &RowState,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if *state == RowState::Waiting {
            return Some(
                div()
                    .px(px(8.0))
                    .child(crate::loaders::ring_spinner(
                        SharedString::from(format!("mcp-waiting-{}", server.id)),
                        14.0,
                        theme.text_muted,
                    ))
                    .into_any_element(),
            );
        }
        if !offers_sign_in(server, state) {
            return None;
        }
        let id = server.id.clone();
        Some(
            widgets::text_action(theme, widgets::ActionTone::Filled, "Sign in")
                .id(SharedString::from(format!("mcp-sign-in-{}", server.id)))
                .flex_none()
                .tab_index(0)
                .role(gpui::Role::Button)
                .focus_visible(|s| s.border_2().border_color(theme.accent))
                .on_click(cx.listener(move |page, _, _, cx| page.sign_in(id.clone(), cx)))
                .into_any_element(),
        )
    }

    fn render_account_row(
        &self,
        server: &McpServerView,
        accounts: usize,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let waiting = self.waiting_on.as_deref() == Some(server.id.as_str());
        let state = row_state(server, waiting);
        let title = account_title(server, accounts);
        let line = describe(server, &state);
        let initial: SharedString = title
            .chars()
            .next()
            .map(|c| c.to_uppercase().to_string())
            .unwrap_or_default()
            .into();
        let error = matches!(state, RowState::Error(_) | RowState::Client);
        let connected =
            server.auth_kind == McpAuthKind::OAuth && server.status == McpServerStatus::Connected;
        let mut items = vec![(
            crate::icons::PEN,
            "Rename…".to_owned(),
            false,
            MenuAction::Rename(server.id.clone()),
        )];
        if connected {
            items.push((
                crate::icons::REFRESH,
                "Sign in again".into(),
                false,
                MenuAction::SignIn(server.id.clone()),
            ));
            items.push((
                crate::icons::LOGOUT_2,
                "Sign out".into(),
                false,
                MenuAction::SignOut(server.id.clone()),
            ));
        }
        items.push((
            crate::icons::TRASH_BIN_MINIMALISTIC,
            "Remove account".into(),
            true,
            MenuAction::RemoveAccount(server.id.clone()),
        ));
        let more = self.more_button(
            theme,
            MenuTarget::Account(server.id.clone()),
            format!("{} actions", full_name(server)),
            items,
            cx,
        );
        div()
            .mx(px(16.0))
            .pl(px(ACCOUNT_INSET))
            .py(px(10.0))
            .min_h(px(52.0))
            .border_t_1()
            .border_color(widgets::row_divider(theme))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(12.0))
            .child(
                div()
                    .flex_none()
                    .size(px(26.0))
                    .rounded_full()
                    .bg(theme.wash(0.09))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(crate::typography::ui_rems(11.0))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.text_muted)
                    .child(initial),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .min_w_0()
                            .child(widgets::row_title(theme, title).truncate())
                            .children(self.agent_badge(theme, &server.agent_name)),
                    )
                    .child(widgets::meta_line(
                        theme,
                        vec![
                            div()
                                .when(error, |el| el.text_color(theme.danger_muted))
                                .child(SharedString::from(line))
                                .into_any_element(),
                        ],
                    )),
            )
            .children(self.sign_in_control(server, &state, theme, cx))
            .child(more)
            .into_any_element()
    }

    fn render_service(
        &self,
        service: &Service<'_>,
        snapshot: &McpServersSnapshot,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let head = service.servers[0];
        let preset = head
            .preset
            .as_deref()
            .and_then(|id| snapshot.presets.iter().find(|p| p.id == id));
        let name = preset.map_or_else(|| head.name.clone(), |p| p.name.clone());
        let icon = preset.map(|p| p.icon.as_str());
        let accounts = takes_accounts(head);
        let ids: Vec<String> = service.servers.iter().map(|s| s.id.clone()).collect();
        let on = match &self.pending_switch {
            Some((id, on)) if ids.contains(id) => *on,
            _ => service.servers.iter().any(|s| s.enabled),
        };

        let mut meta = Vec::new();
        let mut badge = None;
        let mut control = None;
        if accounts {
            let n = service.servers.len();
            meta.push(meta_text(if n > 1 {
                format!("{} · {n} accounts", where_of(head))
            } else {
                where_of(head)
            }));
        } else {
            // No accounts below to say how it stands: said here.
            let waiting = self.waiting_on.as_deref() == Some(head.id.as_str());
            let state = row_state(head, waiting);
            meta.push(meta_text(where_of(head)));
            if state != RowState::Connected {
                let error = matches!(state, RowState::Error(_) | RowState::Client);
                meta.push(
                    div()
                        .when(error, |el| el.text_color(theme.danger_muted))
                        .child(SharedString::from(describe(head, &state)))
                        .into_any_element(),
                );
            }
            badge = self.agent_badge(theme, &head.agent_name);
            control = self.sign_in_control(head, &state, theme, cx);
        }

        let custom = head.preset.as_deref().is_none_or(str::is_empty);
        let mut items = Vec::new();
        if custom {
            items.push((
                crate::icons::SETTINGS_MINIMALISTIC,
                "Settings…".to_owned(),
                false,
                MenuAction::Settings(head.id.clone()),
            ));
        }
        if !accounts {
            items.push((
                crate::icons::PEN,
                "Rename…".to_owned(),
                false,
                MenuAction::Rename(head.id.clone()),
            ));
        }
        items.push((
            crate::icons::TRASH_BIN_MINIMALISTIC,
            format!("Remove {name}"),
            true,
            MenuAction::RemoveService(ids.clone(), name.clone()),
        ));
        let more = self.more_button(
            theme,
            MenuTarget::Service(service.key.clone()),
            format!("{name} actions"),
            items,
            cx,
        );
        let switch_ids = ids.clone();
        let switch_name = name.clone();
        let switch = self.switch(
            theme,
            service.key.replace(':', "-"),
            on,
            name.clone(),
            cx,
            move |page, cx| page.set_enabled(switch_ids.clone(), switch_name.clone(), !on, cx),
        );

        let header = widgets::card_row(theme, true)
            .child(
                div()
                    .flex_1()
                    .min_w(px(180.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.0))
                    .child(logo(theme, icon, &name, 36.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
                                    .min_w_0()
                                    .child(widgets::row_title(theme, name.clone()).truncate())
                                    .children(badge),
                            )
                            .child(widgets::meta_line(theme, meta)),
                    ),
            )
            .children(control)
            .child(switch)
            .child(more);

        let rows: Vec<AnyElement> = if accounts {
            service
                .servers
                .iter()
                .map(|server| self.render_account_row(server, service.servers.len(), theme, cx))
                .collect()
        } else {
            Vec::new()
        };
        let add_account = accounts.then(|| {
            let source = head.clone();
            div()
                .id(SharedString::from(format!(
                    "mcp-add-account-{}",
                    service.key
                )))
                .mx(px(16.0))
                .pl(px(ACCOUNT_INSET))
                .py(px(8.0))
                .min_h(px(44.0))
                .border_t_1()
                .border_color(widgets::row_divider(theme))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(12.0))
                .cursor_pointer()
                .tab_index(0)
                .role(gpui::Role::Button)
                .text_color(theme.text_muted)
                .hover(|s| s.text_color(theme.text))
                .focus_visible(|s| s.border_2().border_color(theme.accent))
                .on_click(cx.listener(move |page, _, _, cx| page.add_account(&source, cx)))
                .child(
                    div()
                        .flex_none()
                        .size(px(26.0))
                        .rounded_full()
                        .bg(theme.wash(0.06))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(crate::icons::icon(crate::icons::PLUS).size(px(14.0))),
                )
                .child(
                    div()
                        .text_size(crate::typography::ui_rems(widgets::ROW_TITLE_SIZE))
                        .child("Add another account"),
                )
        });
        widgets::section_card(theme)
            .mt_0()
            .child(header)
            .children(rows)
            .children(add_account)
            .into_any_element()
    }

    fn render_presets(
        &self,
        snapshot: &McpServersSnapshot,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let added: HashSet<&str> = snapshot
            .servers
            .iter()
            .filter_map(|s| s.preset.as_deref())
            .collect();
        let mut rows: Vec<AnyElement> = Vec::new();
        for preset in snapshot
            .presets
            .iter()
            .filter(|p| !added.contains(p.id.as_str()))
        {
            let connect = preset.clone();
            let mut meta = vec![meta_text(preset.description.clone())];
            if preset.client_required {
                meta.push(meta_text("With an OAuth app of your own"));
            }
            rows.push(
                widgets::card_row(theme, rows.is_empty())
                    .child(logo(theme, Some(&preset.icon), &preset.name, 36.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(180.0))
                            .child(widgets::row_title(theme, preset.name.clone()))
                            .child(widgets::meta_line(theme, meta)),
                    )
                    .child(
                        widgets::text_action(theme, widgets::ActionTone::Filled, "Connect")
                            .id(SharedString::from(format!("mcp-connect-{}", preset.id)))
                            .flex_none()
                            .tab_index(0)
                            .role(gpui::Role::Button)
                            .aria_label(format!("Connect {}", preset.name))
                            .focus_visible(|s| s.border_2().border_color(theme.accent))
                            .on_click(cx.listener(move |page, _, _, cx| {
                                page.connect_preset(connect.clone(), cx)
                            })),
                    )
                    .into_any_element(),
            );
        }
        rows.push(
            widgets::card_row(theme, rows.is_empty())
                .id("mcp-custom-server")
                .cursor_pointer()
                .tab_index(0)
                .role(gpui::Role::Button)
                .focus_visible(|s| s.border_2().border_color(theme.accent))
                .on_click(cx.listener(|page, _, _, cx| page.open_form(None, cx)))
                .child(plus_tile(theme, 36.0))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(180.0))
                        .child(widgets::row_title(theme, "Custom server"))
                        .child(widgets::meta_line(
                            theme,
                            vec![meta_text(
                                "Any MCP server, by its URL or a command on this computer.",
                            )],
                        )),
                )
                .child(
                    crate::icons::icon(crate::icons::ALT_ARROW_RIGHT)
                        .size(px(14.0))
                        .flex_none()
                        .text_color(theme.text_muted),
                )
                .into_any_element(),
        );
        widgets::section_card(theme)
            .mt_0()
            .children(rows)
            .into_any_element()
    }

    fn render_mcp_only(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let Loadable::Ready(settings) = &self.mcp_only else {
            return None;
        };
        if settings.supported.is_empty() {
            return None;
        }
        let mut rows = Vec::new();
        for (ix, harness) in settings.supported.iter().copied().enumerate() {
            let on = match self.pending_mcp_only {
                Some((pending, on)) if pending == harness => on,
                _ => settings.on.contains(&harness),
            };
            let name = accounts::provider_name(harness).to_owned();
            let (icon_path, tint) = crate::pickers::harness_brand_icon(harness);
            rows.push(
                widgets::card_row(theme, ix == 0)
                    .child(
                        div()
                            .flex_none()
                            .size(px(36.0))
                            .rounded(px(10.0))
                            .bg(theme.wash(0.06))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                crate::icons::icon(icon_path)
                                    .size(px(16.0))
                                    .text_color(tint.unwrap_or(theme.text_muted)),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(180.0))
                            .child(widgets::row_title(theme, name.clone()))
                            .child(widgets::meta_line(
                                theme,
                                vec![meta_text(if on {
                                    "Only Commutator's MCP servers"
                                } else {
                                    "Its own MCP servers too"
                                })],
                            )),
                    )
                    .child(self.switch(
                        theme,
                        format!("mcp-only-{harness:?}"),
                        on,
                        format!("Only Commutator's MCP servers for {name}"),
                        cx,
                        move |page, cx| page.set_mcp_only(harness, !on, cx),
                    ))
                    .into_any_element(),
            );
        }
        Some(
            widgets::section(
                theme,
                "Only Commutator's MCP servers",
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        div()
                            .px(px(8.0))
                            .text_size(crate::typography::ui_rems(12.0))
                            .text_color(theme.text_muted.opacity(0.75))
                            .child(
                                "Hide an agent's own MCP servers and connectors in its chats, so \
                                 it doesn't get the same tools twice.",
                            ),
                    )
                    .child(widgets::section_card(theme).mt_0().children(rows)),
            )
            .into_any_element(),
        )
    }

    // ---- dialogs ----

    fn field(
        &self,
        theme: &Theme,
        label: &str,
        input: &Entity<ComposerInput>,
        mono: bool,
        hint: Option<String>,
    ) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .text_size(crate::typography::ui_rems(12.0))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.text_muted)
                    .child(SharedString::from(label.to_owned())),
            )
            .child(
                popover::dialog_field(input.clone().into_any_element())
                    .text_size(crate::typography::ui_rems(13.0))
                    .when(mono, |el| el.font_family(theme.font_mono.clone())),
            )
            .when_some(hint.filter(|h| !h.is_empty()), |el, hint| {
                el.child(
                    div()
                        .text_size(crate::typography::ui_rems(11.5))
                        .text_color(theme.text_muted.opacity(0.75))
                        .child(SharedString::from(hint)),
                )
            })
            .into_any_element()
    }

    fn copy_line(&self, theme: &Theme, text: String, cx: &mut Context<Self>) -> AnyElement {
        let copied = self.copied;
        let value = text.clone();
        div()
            .w_full()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .pl(px(12.0))
            .pr(px(4.0))
            .py(px(4.0))
            .rounded(px(8.0))
            .bg(crate::theme::ink(0.04))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_family(theme.font_mono.clone())
                    .text_size(crate::typography::ui_rems(12.0))
                    .child(SharedString::from(text)),
            )
            .child(
                widgets::action_button(theme, widgets::ActionTone::Quiet)
                    .id("mcp-copy-redirect")
                    .w(px(28.0))
                    .px_0()
                    .justify_center()
                    .aria_label("Copy")
                    .tooltip(widgets::text_tooltip("Copy"))
                    .on_click(cx.listener(move |page, _, _, cx| page.copy(value.clone(), cx)))
                    .child(
                        crate::icons::icon(if copied {
                            crate::icons::CHECK
                        } else {
                            crate::icons::COPY
                        })
                        .size(px(14.0))
                        .text_color(theme.text_muted),
                    ),
            )
            .into_any_element()
    }

    fn chip(
        &self,
        theme: &Theme,
        id: String,
        label: &'static str,
        selected: bool,
        cx: &mut Context<Self>,
        pick: impl Fn(&mut Form) + 'static,
    ) -> AnyElement {
        widgets::text_action(
            theme,
            if selected {
                widgets::ActionTone::Filled
            } else {
                widgets::ActionTone::Quiet
            },
            label,
        )
        .id(SharedString::from(id))
        .min_h(px(28.0))
        .when(selected, |el| el.font_weight(gpui::FontWeight::MEDIUM))
        .tab_index(0)
        .role(gpui::Role::RadioButton)
        .aria_toggled(if selected {
            gpui::Toggled::True
        } else {
            gpui::Toggled::False
        })
        .focus_visible(|s| s.border_2().border_color(theme.accent))
        .on_click(cx.listener(move |page, _, _, cx| {
            if let Some(Dialog::Form(form)) = page.dialog.as_mut() {
                pick(form);
                form.error = None;
            }
            cx.notify();
        }))
        .into_any_element()
    }

    fn dialog_buttons(
        &self,
        theme: &Theme,
        confirm: Option<(&'static str, bool)>,
        cancel: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let action = |id: &'static str, tone, label: &'static str| {
            widgets::text_action(theme, tone, label)
                .id(id)
                .tab_index(0)
                .role(gpui::Role::Button)
                .focus_visible(|s| s.border_2().border_color(theme.accent).opacity(1.0))
        };
        div()
            .mt(px(16.0))
            .flex()
            .flex_row()
            .justify_end()
            .gap(px(8.0))
            .child(
                action("mcp-dialog-cancel", widgets::ActionTone::Quiet, cancel)
                    .on_click(cx.listener(|page, _, _, cx| page.close_dialog(cx))),
            )
            .when_some(confirm, |el, (label, enabled)| {
                let danger = matches!(self.dialog, Some(Dialog::Remove { .. }));
                el.child(
                    action(
                        "mcp-dialog-confirm",
                        if danger {
                            widgets::ActionTone::Danger
                        } else {
                            widgets::ActionTone::Solid
                        },
                        label,
                    )
                    .when(!enabled, |el| el.opacity(0.5))
                    .when(enabled, |el| {
                        el.on_click(cx.listener(|page, _, _, cx| page.confirm(cx)))
                    }),
                )
            })
            .into_any_element()
    }

    fn error_line(theme: &Theme, message: impl Into<SharedString>) -> AnyElement {
        div()
            .text_size(crate::typography::ui_rems(12.0))
            .text_color(theme.danger_muted.opacity(0.9))
            .child(message.into())
            .into_any_element()
    }

    fn render_connect(
        &self,
        connect: &Connect,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> (String, AnyElement) {
        let name = self.connect_name(cx);
        let preset = connect
            .server
            .as_deref()
            .or(connect.source.as_deref())
            .and_then(|id| self.server(id, cx))
            .and_then(|s| s.preset)
            .or_else(|| connect.preset.clone())
            .and_then(|id| self.preset(&id, cx));
        let (title, body) = match &connect.step {
            Step::Waiting { .. } => (
                format!("Sign in to {name}"),
                format!("Finish signing in to {name} in your browser. This closes once you're connected."),
            ),
            Step::Client => (
                format!("Connect {name}"),
                format!(
                    "{name} only lets apps registered with it sign in. Create an app in your {name} \
                     account's developer settings, allow this redirect URL, then paste the app's \
                     client ID and secret."
                ),
            ),
            Step::Key => (
                format!("Connect {name}"),
                format!("Paste the API key {name} gave you. It's kept on this computer and never shown again."),
            ),
            Step::Account => (
                format!("Add another {name} account"),
                "Sign in with another account. Your agents can use all of them, each by its own name."
                    .to_owned(),
            ),
            Step::Error(_) => (
                format!("Couldn't connect {name}"),
                "Nothing was saved from this sign-in.".to_owned(),
            ),
        };
        let header = div()
            .mt(px(12.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(12.0))
            .child(logo(
                theme,
                preset.as_ref().map(|p| p.icon.as_str()),
                &name,
                32.0,
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(widgets::row_title(theme, name.clone()))
                    .child(
                        div()
                            .text_size(crate::typography::ui_rems(12.0))
                            .text_color(theme.text_muted.opacity(0.75))
                            .child("Kept on this computer"),
                    ),
            );
        let middle: AnyElement = match &connect.step {
            Step::Waiting { url, .. } => {
                let hint = if connect.another {
                    format!(
                        "Sign in with your other account. If your browser signs you straight back in \
                         as the first one, switch accounts on {name}'s site first."
                    )
                } else {
                    "Waiting for your browser…".to_owned()
                };
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .px(px(12.0))
                            .py(px(10.0))
                            .rounded(px(8.0))
                            .bg(crate::theme::ink(0.04))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(10.0))
                            .child(crate::loaders::ring_spinner(
                                "mcp-sign-in-wait",
                                16.0,
                                theme.text_muted,
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(crate::typography::ui_rems(12.5))
                                    .text_color(theme.text_muted)
                                    .child(SharedString::from(hint)),
                            ),
                    )
                    .when_some(url.clone(), |el, url| {
                        el.child(
                            div()
                                .id("mcp-reopen-sign-in")
                                .text_size(crate::typography::ui_rems(12.0))
                                .text_color(theme.text_muted)
                                .cursor_pointer()
                                .hover(|s| s.text_color(theme.text))
                                .tab_index(0)
                                .role(gpui::Role::Button)
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    accounts::open_login_url(&url, cx)
                                }))
                                .child("Reopen the sign-in page"),
                        )
                    })
                    .into_any_element()
            }
            Step::Client => {
                let docs = preset
                    .as_ref()
                    .map(|p| p.docs_url.clone())
                    .filter(|d| !d.is_empty());
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_size(crate::typography::ui_rems(12.0))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(theme.text_muted)
                                    .child("Redirect URL"),
                            )
                            .child(self.copy_line(theme, self.redirect_uri(cx), cx)),
                    )
                    .child(self.field(theme, "Client ID", &self.inputs.client_id, true, None))
                    .child(self.field(
                        theme,
                        "Client secret",
                        &self.inputs.client_secret,
                        true,
                        Some("Leave it empty for an app without one.".into()),
                    ))
                    .when_some(docs, |el, docs| {
                        el.child(
                            widgets::text_action(
                                theme,
                                widgets::ActionTone::Quiet,
                                "How to create the app",
                            )
                            .id("mcp-client-docs")
                            .self_start()
                            .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&docs))),
                        )
                    })
                    .into_any_element()
            }
            Step::Key => {
                let label = preset
                    .as_ref()
                    .and_then(|p| p.header_name.clone())
                    .filter(|h| !h.is_empty())
                    .unwrap_or_else(|| "API key".into());
                self.field(theme, &label, &self.inputs.key, true, None)
            }
            Step::Account => {
                let source = connect.source.as_deref().and_then(|id| self.server(id, cx));
                let typed = self.text(&self.inputs.account, cx);
                let problem = self.account_problem(cx).filter(|p| !p.is_empty());
                let hint = match (&source, typed.is_empty()) {
                    (_, true) => "Optional. You can rename it any time.".to_owned(),
                    (Some(source), false) => {
                        format!(
                            "Your agents will see it as {}.",
                            agent_preview(source, &typed)
                        )
                    }
                    (None, false) => String::new(),
                };
                let bearer = source
                    .as_ref()
                    .is_some_and(|s| s.auth_kind == McpAuthKind::Bearer);
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(self.field(
                        theme,
                        "Account name",
                        &self.inputs.account,
                        false,
                        Some(hint),
                    ))
                    .when(bearer, |el| {
                        el.child(self.field(
                            theme,
                            "API key or token for the new account",
                            &self.inputs.key,
                            true,
                            None,
                        ))
                    })
                    .when_some(problem, |el, problem| {
                        el.child(Self::error_line(theme, problem))
                    })
                    .into_any_element()
            }
            Step::Error(message) => div()
                .px(px(12.0))
                .py(px(10.0))
                .rounded(px(8.0))
                .bg(theme.danger.opacity(0.08))
                .child(Self::error_line(theme, message.clone()))
                .into_any_element(),
        };
        let confirm = match &connect.step {
            Step::Waiting { .. } => None,
            Step::Error(_) => Some(("Try again", true)),
            Step::Client => Some((
                if connect.busy {
                    "Saving…"
                } else {
                    "Continue in browser"
                },
                !connect.busy && !self.text(&self.inputs.client_id, cx).is_empty(),
            )),
            Step::Key => Some((
                if connect.busy { "Saving…" } else { "Connect" },
                !connect.busy && !self.text(&self.inputs.key, cx).is_empty(),
            )),
            Step::Account => {
                let oauth = connect
                    .source
                    .as_deref()
                    .and_then(|id| self.server(id, cx))
                    .is_some_and(|s| s.auth_kind == McpAuthKind::OAuth);
                Some((
                    if connect.busy {
                        "Saving…"
                    } else if oauth {
                        "Continue in browser"
                    } else {
                        "Add account"
                    },
                    !connect.busy && self.account_problem(cx).is_none(),
                ))
            }
        };
        let cancel = if matches!(connect.step, Step::Error(_)) {
            "Close"
        } else {
            "Cancel"
        };
        let card = div()
            .flex()
            .flex_col()
            .child(div().mt(px(8.0)).child(popover::dialog_body(theme, body)))
            .child(header)
            .child(div().mt(px(16.0)).child(middle))
            .child(self.dialog_buttons(theme, confirm, cancel, cx))
            .into_any_element();
        (title, card)
    }

    fn render_form(
        &self,
        form: &Form,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> (String, AnyElement) {
        let editing = form.editing.as_deref().and_then(|id| self.server(id, cx));
        let title = editing
            .as_ref()
            .map_or_else(|| "Custom server".to_owned(), full_name);
        let body = match &editing {
            None => "Connect any MCP server by its URL, or run one on this computer.".to_owned(),
            Some(s) if s.transport == McpTransport::Stdio => format!(
                "{} {}",
                s.command.as_deref().unwrap_or(""),
                format_args(&s.args)
            ),
            Some(s) => s.url.clone().unwrap_or_default(),
        };
        let mut fields: Vec<AnyElement> =
            vec![self.field(theme, "Name", &self.inputs.name, false, None)];
        if editing.is_none() {
            fields.push(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(6.0))
                    .child(self.chip(
                        theme,
                        "mcp-kind-remote".into(),
                        "Remote URL",
                        !form.local,
                        cx,
                        |f| f.local = false,
                    ))
                    .child(self.chip(
                        theme,
                        "mcp-kind-local".into(),
                        "Local command",
                        form.local,
                        cx,
                        |f| f.local = true,
                    ))
                    .into_any_element(),
            );
        }
        if form.local {
            let env_kept = editing
                .as_ref()
                .filter(|s| !s.env_keys.is_empty())
                .map(|s| {
                    format!(
                        "Saved: {}. Variables you enter replace them.",
                        s.env_keys.join(", ")
                    )
                });
            fields.push(self.field(theme, "Command", &self.inputs.command, true, None));
            fields.push(self.field(
                theme,
                "Arguments",
                &self.inputs.args,
                true,
                Some("Quote an argument that has spaces in it.".into()),
            ));
            fields.push(self.field(
                theme,
                "Environment",
                &self.inputs.env,
                true,
                Some(env_kept.unwrap_or_else(|| {
                    "One a line, as NAME=value (Shift-Enter for the next).".into()
                })),
            ));
        } else {
            fields.push(self.field(theme, "URL", &self.inputs.url, true, None));
            let auths: [(McpAuthKind, &'static str); 4] = [
                (McpAuthKind::OAuth, "OAuth"),
                (McpAuthKind::Bearer, "API key"),
                (McpAuthKind::Headers, "Headers"),
                (McpAuthKind::None, "None"),
            ];
            let mut chips = div().flex().flex_row().flex_wrap().gap(px(6.0));
            for (kind, label) in auths {
                chips = chips.child(self.chip(
                    theme,
                    format!("mcp-auth-{kind:?}"),
                    label,
                    form.auth == kind,
                    cx,
                    move |f| f.auth = kind,
                ));
            }
            fields.push(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_size(crate::typography::ui_rems(12.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(theme.text_muted)
                            .child("Sign-in"),
                    )
                    .child(chips)
                    .into_any_element(),
            );
            match form.auth {
                McpAuthKind::Bearer => {
                    let kept = editing
                        .as_ref()
                        .filter(|s| s.auth_kind == McpAuthKind::Bearer)
                        .map(|_| "Leave it empty to keep the one saved.".to_owned());
                    fields.push(self.field(
                        theme,
                        "API key or token",
                        &self.inputs.token,
                        true,
                        kept,
                    ));
                }
                McpAuthKind::Headers => {
                    let kept = editing
                        .as_ref()
                        .filter(|s| !s.header_keys.is_empty())
                        .map(|s| {
                            format!(
                                "Saved: {}. Headers you enter replace them.",
                                s.header_keys.join(", ")
                            )
                        });
                    fields.push(self.field(
                        theme,
                        "Headers",
                        &self.inputs.headers,
                        true,
                        Some(kept.unwrap_or_else(|| {
                            "One a line, as Name: value (Shift-Enter for the next).".into()
                        })),
                    ));
                }
                McpAuthKind::OAuth if !form.own_app => {
                    fields.push(
                        widgets::text_action(
                            theme,
                            widgets::ActionTone::Quiet,
                            "Use an OAuth app of your own",
                        )
                        .id("mcp-own-app")
                        .self_start()
                        .on_click(cx.listener(|page, _, _, cx| {
                            if let Some(Dialog::Form(form)) = page.dialog.as_mut() {
                                form.own_app = true;
                            }
                            cx.notify();
                        }))
                        .into_any_element(),
                    );
                }
                McpAuthKind::OAuth => {
                    fields.push(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_size(crate::typography::ui_rems(12.0))
                                    .text_color(theme.text_muted.opacity(0.75))
                                    .child(
                                        "For a server that doesn't register apps itself. Allow this \
                                         redirect URL in your app's settings.",
                                    ),
                            )
                            .child(self.copy_line(theme, self.redirect_uri(cx), cx))
                            .into_any_element(),
                    );
                    fields.push(self.field(
                        theme,
                        "Client ID",
                        &self.inputs.form_client_id,
                        true,
                        None,
                    ));
                    fields.push(self.field(
                        theme,
                        "Client secret",
                        &self.inputs.form_client_secret,
                        true,
                        None,
                    ));
                    fields.push(self.field(theme, "Scopes", &self.inputs.scopes, true, None));
                }
                McpAuthKind::None => {}
            }
        }
        let confirm = (
            if form.busy {
                "Saving…"
            } else if editing.is_some() {
                "Save"
            } else {
                "Add server"
            },
            !form.busy,
        );
        let card = div()
            .flex()
            .flex_col()
            .child(div().mt(px(8.0)).child(popover::dialog_body(theme, body)))
            .child(
                div()
                    .mt(px(16.0))
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .children(fields),
            )
            .when_some(form.error.clone(), |el, error| {
                el.child(div().mt(px(12.0)).child(Self::error_line(theme, error)))
            })
            .child(self.dialog_buttons(theme, Some(confirm), "Cancel", cx))
            .into_any_element();
        (title, card)
    }

    fn render_dialog(
        &self,
        viewport: gpui::Size<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = Theme::of(cx).for_popup();
        let (title, content, wide) = match self.dialog.as_ref()? {
            Dialog::Connect(connect) => {
                let (title, content) = self.render_connect(connect, &theme, cx);
                (title, content, false)
            }
            Dialog::Form(form) => {
                let (title, content) = self.render_form(form, &theme, cx);
                (title, content, true)
            }
            Dialog::Rename { id, busy, error } => {
                let server = self.server(id, cx);
                let accounts = server.as_ref().and_then(|server| {
                    let key = service_key(server);
                    self.snapshot(cx)
                        .map(|s| s.servers.iter().filter(|o| service_key(o) == key).count())
                });
                let typed = self.text(&self.inputs.rename, cx);
                let problem = self.rename_problem(id, cx);
                let hint = match (&server, accounts.unwrap_or(1)) {
                    (_, n) if typed.is_empty() && n > 1 => {
                        "Left empty, your agents tell it apart by a number.".to_owned()
                    }
                    (Some(s), 1) if !s.agent_name.is_empty() => {
                        format!("Your agents will see it as {}.", s.agent_name)
                    }
                    (Some(s), _) if !typed.is_empty() => {
                        format!("Your agents will see it as {}.", agent_preview(s, &typed))
                    }
                    _ => String::new(),
                };
                let name = server.as_ref().map(|s| s.name.clone()).unwrap_or_default();
                let content = div()
                    .flex()
                    .flex_col()
                    .child(div().mt(px(8.0)).child(popover::dialog_body(
                        &theme,
                        format!(
                            "Name this {name} account so you and your agents can tell it apart."
                        ),
                    )))
                    .child(div().mt(px(16.0)).child(self.field(
                        &theme,
                        "Account name",
                        &self.inputs.rename,
                        false,
                        Some(hint),
                    )))
                    .when_some(
                        problem
                            .clone()
                            .or_else(|| error.as_ref().map(|e| e.to_string())),
                        |el, e| el.child(div().mt(px(8.0)).child(Self::error_line(&theme, e))),
                    )
                    .child(self.dialog_buttons(
                        &theme,
                        Some((
                            if *busy { "Saving…" } else { "Save" },
                            !*busy && problem.is_none(),
                        )),
                        "Cancel",
                        cx,
                    ))
                    .into_any_element();
                ("Rename account".to_owned(), content, false)
            }
            Dialog::Remove { ids, name, busy } => {
                let body = if ids.len() > 1 {
                    format!(
                        "Removes all {} accounts and their sign-ins from this computer. Agents lose \
                         their tools. You can connect them again any time.",
                        ids.len()
                    )
                } else {
                    "Its sign-in is deleted from this computer and agents lose its tools. You can \
                     connect it again any time."
                        .to_owned()
                };
                let content = div()
                    .flex()
                    .flex_col()
                    .child(div().mt(px(8.0)).child(popover::dialog_body(&theme, body)))
                    .child(self.dialog_buttons(
                        &theme,
                        Some((if *busy { "Removing…" } else { "Remove" }, !*busy)),
                        "Cancel",
                        cx,
                    ))
                    .into_any_element();
                (format!("Remove {name}?"), content, false)
            }
        };
        let card = popover::dialog_card(&theme)
            .id("mcp-dialog-card")
            .when(wide, |card| card.w(px(440.0)))
            .role(gpui::Role::Dialog)
            .aria_label(title.clone())
            .on_key_down(cx.listener(|page, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    page.close_dialog(cx);
                    cx.stop_propagation();
                }
            }))
            .child(popover::dialog_title(&theme, &title))
            .child(content)
            .into_any_element();
        Some(popover::modal("mcp-dialog", viewport, card))
    }
}

impl popover::ScrollRailHost for McpPage {
    fn rail_bar(&mut self) -> &mut popover::MenuScrollbarState {
        self.scroll.rail_bar()
    }

    fn rail_scroll(&self) -> Option<gpui::ScrollHandle> {
        self.scroll.rail_scroll()
    }
}

impl Render for McpPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(input) = self.focus_next.take() {
            window.focus(&input.read(cx).focus_handle(cx), cx);
        }
        let theme = Theme::of(cx).for_settings_surface();
        let snapshot = self.state.read(cx).mcp_servers.clone();

        let refresh = div()
            .id("mcp-refresh")
            .flex_none()
            .size(px(28.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.0))
            .tab_index(0)
            .role(gpui::Role::Button)
            .aria_label("Check the servers again")
            .tooltip(widgets::text_tooltip("Check the servers again"))
            .focus_visible(|s| s.border_2().border_color(theme.accent))
            .cursor_pointer()
            .hover(|style| style.bg(crate::theme::ink(0.05)))
            .on_click(cx.listener(|page, _, _, cx| page.refresh(cx)))
            .child(if self.refreshing {
                crate::loaders::ring_spinner("mcp-refresh-spinner", 12.0, theme.text_muted)
                    .into_any_element()
            } else {
                crate::icons::icon(crate::icons::REFRESH)
                    .size(px(16.0))
                    .text_color(theme.text_muted)
                    .into_any_element()
            });

        let mut column = widgets::page_column()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(widgets::page_header(&theme, "MCP", None))
                    .child(refresh),
            )
            .child(widgets::page_subtitle(
                &theme,
                "MCP servers give your agents tools: every agent gets them in every chat, on any \
                 provider. Servers and their sign-ins stay on this computer.",
            ));

        match &snapshot {
            None => {
                column = column.child(
                    widgets::section_card(&theme)
                        .h(px(200.0))
                        .items_center()
                        .justify_center()
                        .child(crate::loaders::ring_spinner(
                            "mcp-loading",
                            20.0,
                            theme.text_muted,
                        )),
                );
            }
            Some(snapshot) => {
                let services = services(&snapshot.servers);
                if !services.is_empty() {
                    let cards: Vec<AnyElement> = services
                        .iter()
                        .map(|service| self.render_service(service, snapshot, &theme, cx))
                        .collect();
                    column = column.child(widgets::section(
                        &theme,
                        "Your servers",
                        div().flex().flex_col().gap(px(12.0)).children(cards),
                    ));
                }
                column = column.child(widgets::section(
                    &theme,
                    "Add a server",
                    self.render_presets(snapshot, &theme, cx),
                ));
            }
        }
        column = column.children(self.render_mcp_only(&theme, cx));

        let dialog = self.render_dialog(window.viewport_size(), cx);
        crate::toast::take_error(&mut self.error, cx);
        let scrollbar = popover::rail(self, "mcp-page-scrollbar", &theme, cx);
        div()
            .id("mcp-page-host")
            .relative()
            .size_full()
            .on_hover(cx.listener(Self::on_scroll_hovered))
            .child(
                crate::edge_fade::edge_faded(
                    16.0,
                    true,
                    true,
                    div()
                        .id("mcp-page")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll.scroll)
                        .child(column),
                )
                .fade_overflow_y(&self.scroll.scroll),
            )
            .children(scrollbar)
            .children(dialog)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(id: &str, preset: Option<&str>, name: &str, label: Option<&str>) -> McpServerView {
        McpServerView {
            id: id.into(),
            name: name.into(),
            preset: preset.map(Into::into),
            account_label: label.map(Into::into),
            enabled: true,
            status: McpServerStatus::Connected,
            ..Default::default()
        }
    }

    #[test]
    fn header_and_env_lines_parse_or_name_the_bad_line() {
        let headers = parse_lines("X-Api-Key:  abc \n\n Authorization: Bearer x:y ", ':').unwrap();
        assert_eq!(headers["X-Api-Key"], "abc");
        assert_eq!(headers["Authorization"], "Bearer x:y");
        assert_eq!(
            parse_lines("X-Api-Key abc", ':').unwrap_err(),
            "X-Api-Key abc"
        );
        assert_eq!(parse_lines(": value", ':').unwrap_err(), ": value");
        let env = parse_lines("TOKEN= spaced value\nPATH=/a=b", '=').unwrap();
        assert_eq!(
            env["TOKEN"], " spaced value",
            "a variable keeps its value as typed"
        );
        assert_eq!(env["PATH"], "/a=b");
        assert_eq!(parse_lines("JUSTANAME", '=').unwrap_err(), "JUSTANAME");
        assert!(parse_lines("  \n ", '=').unwrap().is_empty());
    }

    #[test]
    fn arguments_split_like_a_shell_and_round_trip() {
        assert_eq!(
            split_args(r#"-y @mcp/server  "My Documents" 'it''s' "a \"q\"" """#),
            vec!["-y", "@mcp/server", "My Documents", "its", "a \"q\"", ""]
        );
        assert!(split_args("   ").is_empty());
        let args: Vec<String> = ["-y", "two words", "a\"b"].map(String::from).to_vec();
        assert_eq!(split_args(&format_args(&args)), args);
        assert_eq!(
            split_scopes("read, write  admin"),
            vec!["read", "write", "admin"]
        );
    }

    #[test]
    fn urls_are_http_with_something_after_the_scheme() {
        assert!(valid_http_url("https://mcp.example.com/mcp"));
        assert!(valid_http_url("HTTP://localhost:3000"));
        assert!(!valid_http_url("https://"));
        assert!(!valid_http_url("ftp://x"));
        assert!(!valid_http_url("https://a b"));
        assert_eq!(host_of("https://mcp.linear.app/sse?x=1"), "mcp.linear.app");
        assert_eq!(host_of("nonsense"), "nonsense");
    }

    #[test]
    fn a_services_accounts_share_a_card_in_list_order() {
        let servers = vec![
            server("linear", Some("linear"), "Linear", Some("Work")),
            server("files", None, "Files", None),
            server("linear-2", Some("linear"), "Linear", Some("Personal")),
            server("files-2", None, " files ", None),
            server("context7", Some("context7"), "Context7", None),
        ];
        let grouped = services(&servers);
        let ids: Vec<Vec<&str>> = grouped
            .iter()
            .map(|s| s.servers.iter().map(|s| s.id.as_str()).collect())
            .collect();
        assert_eq!(
            ids,
            vec![
                vec!["linear", "linear-2"],
                vec!["files", "files-2"],
                vec!["context7"]
            ]
        );
        assert_eq!(full_name(&servers[0]), "Linear · Work");
        assert_eq!(full_name(&servers[4]), "Context7");
        assert_eq!(account_title(&servers[4], 1), "Your account");
        assert_eq!(
            account_title(&server("x", None, "X", Some(" ")), 2),
            "Unnamed account"
        );
        assert_eq!(
            account_taken(&servers, &servers[0], "personal"),
            Some("Personal")
        );
        assert_eq!(
            account_taken(&servers, &servers[0], "Work"),
            None,
            "its own name"
        );
        assert_eq!(
            account_taken(&servers, &servers[4], "Work"),
            None,
            "another service's"
        );
    }

    #[test]
    fn only_services_that_sign_in_take_more_accounts() {
        let mut oauth = server("a", None, "A", None);
        oauth.auth_kind = McpAuthKind::OAuth;
        assert!(takes_accounts(&oauth));
        oauth.auth_kind = McpAuthKind::Bearer;
        assert!(takes_accounts(&oauth));
        oauth.auth_kind = McpAuthKind::None;
        assert!(!takes_accounts(&oauth));
        let mut stdio = server("b", None, "B", None);
        stdio.transport = McpTransport::Stdio;
        stdio.auth_kind = McpAuthKind::OAuth;
        assert!(!takes_accounts(&stdio));
    }

    #[test]
    fn a_rows_state_reads_off_status_and_errors() {
        let mut s = server("linear", Some("linear"), "Linear", None);
        s.auth_kind = McpAuthKind::OAuth;
        assert_eq!(row_state(&s, false), RowState::Connected);
        assert_eq!(describe(&s, &RowState::Connected), "Signed in");
        assert_eq!(row_state(&s, true), RowState::Waiting);
        s.status = McpServerStatus::NeedsAuth;
        assert_eq!(row_state(&s, false), RowState::SignIn);
        assert!(offers_sign_in(&s, &RowState::SignIn));
        s.last_error = Some("mcp_client_required: no registration endpoint".into());
        assert_eq!(row_state(&s, false), RowState::Client);
        s.last_error = None;
        s.status = McpServerStatus::ReauthRequired;
        assert_eq!(row_state(&s, false), RowState::Expired);
        s.status = McpServerStatus::Error;
        s.last_error = Some("token expired".into());
        assert_eq!(
            describe(&s, &row_state(&s, false)),
            "Couldn't connect: token expired"
        );
        s.enabled = false;
        assert_eq!(row_state(&s, false), RowState::Off);
        let mut open = server("context7", Some("context7"), "Context7", None);
        open.auth_kind = McpAuthKind::None;
        open.status = McpServerStatus::NeedsAuth;
        assert_eq!(row_state(&open, false), RowState::Connected);
        assert_eq!(describe(&open, &RowState::Connected), "Ready");
        assert!(!offers_sign_in(&open, &RowState::Connected));
    }

    #[test]
    fn errors_are_said_in_words() {
        assert_eq!(
            friendly("mcp_client_required"),
            "This server needs an OAuth app of your own to sign in."
        );
        assert!(friendly("OAuth flow timed out after 300s").starts_with("Sign-in timed out"));
        assert!(friendly("callback port 38417 already in use").contains("redirect port"));
        assert_eq!(friendly(""), "Something went wrong signing in.");
        assert_eq!(friendly("boom\nstack"), "Couldn't connect: boom");
        assert!(friendly(&"x".repeat(400)).ends_with('…'));
    }

    #[test]
    fn agents_names_are_previewed_as_the_engine_slugs_them() {
        let linear = server("linear", Some("linear"), "Linear", None);
        assert_eq!(agent_preview(&linear, "Work"), "linear_work");
        assert_eq!(
            agent_preview(&linear, "My  Side-Gig!"),
            "linear_my_side_gig"
        );
        assert_eq!(agent_preview(&linear, ""), "linear");
        let custom = server("x", None, "Commutator", None);
        assert_eq!(agent_preview(&custom, "a"), "commutator_mcp_a");
    }

    #[test]
    fn the_custom_form_builds_a_remote_or_local_server() {
        let remote = CustomForm {
            name: " Docs ".into(),
            url: "https://docs.example.com/mcp".into(),
            auth: McpAuthKind::Headers,
            headers: "X-Api-Key: abc\nX-Team: core".into(),
            ..Default::default()
        };
        let built = build_custom(&remote, None).unwrap();
        assert_eq!(built.request.name, "Docs");
        assert_eq!(built.request.transport, McpTransport::Http);
        assert_eq!(built.request.headers.len(), 2);
        assert_eq!(built.request.enabled, Some(true));
        assert!(!built.sign_in_after);

        let oauth = CustomForm {
            auth: McpAuthKind::OAuth,
            client_id: "cid".into(),
            scopes: "read write".into(),
            ..remote.clone()
        };
        let built = build_custom(&oauth, None).unwrap();
        assert!(built.sign_in_after, "a new OAuth server signs in after");
        assert_eq!(
            built.app,
            Some(OwnApp {
                id: "cid".into(),
                secret: None
            })
        );
        assert_eq!(built.request.oauth_scopes, vec!["read", "write"]);
        assert!(built.request.headers.is_empty());

        let local = CustomForm {
            local: true,
            name: "Files".into(),
            command: "npx".into(),
            args: "-y @mcp/fs \"My Docs\"".into(),
            env: "TOKEN=abc".into(),
            ..Default::default()
        };
        let built = build_custom(&local, None).unwrap();
        assert_eq!(built.request.transport, McpTransport::Stdio);
        assert_eq!(built.request.args, vec!["-y", "@mcp/fs", "My Docs"]);
        assert_eq!(built.request.env["TOKEN"], "abc");
        assert_eq!(built.request.auth_kind, McpAuthKind::None);

        let err = |form: CustomForm| build_custom(&form, None).unwrap_err();
        assert_eq!(err(CustomForm::default()), "Give the server a name.");
        assert!(
            err(CustomForm {
                name: "x".into(),
                url: "mcp.example.com".into(),
                ..Default::default()
            })
            .contains("https://")
        );
        assert_eq!(
            err(CustomForm {
                local: true,
                name: "x".into(),
                ..Default::default()
            }),
            "Enter the command to run."
        );
        assert!(
            err(CustomForm {
                env: "oops".into(),
                ..local.clone()
            })
            .contains("“oops”")
        );
        let bearer = CustomForm {
            name: "x".into(),
            url: "https://x.dev".into(),
            auth: McpAuthKind::Bearer,
            ..Default::default()
        };
        assert_eq!(err(bearer.clone()), "Paste the API key or token.");

        // Editing keeps what isn't typed again: a saved token, its id.
        let mut saved = server("x", None, "x", None);
        saved.auth_kind = McpAuthKind::Bearer;
        let built = build_custom(&bearer, Some(&saved)).unwrap();
        assert_eq!(built.request.id.as_deref(), Some("x"));
        assert_eq!(built.request.bearer_token, None);
        assert_eq!(built.request.enabled, None, "editing keeps on/off");
    }

    fn request(id: &str, created_at: i64, status: McpRequestStatus) -> McpRequestView {
        McpRequestView {
            id: id.into(),
            change: McpChange::Add {
                preset: None,
                name: Some("Files".into()),
                url: None,
                auth_kind: None,
                command: Some("npx".into()),
                args: vec!["-y".into(), "two words".into()],
                account_label: None,
            },
            reason: Some("To read your docs".into()),
            chat_id: Some("chat-1".into()),
            title: "Files".into(),
            status,
            server_id: None,
            error: None,
            created_at,
        }
    }

    #[test]
    fn the_notice_shows_the_oldest_request_not_being_answered() {
        let snapshot = McpServersSnapshot {
            requests: vec![
                request("late", 20, McpRequestStatus::Pending),
                request("done", 5, McpRequestStatus::Approved),
                request("early", 10, McpRequestStatus::Pending),
            ],
            ..Default::default()
        };
        let mut answering = HashSet::new();
        let (shown, waiting) = notice_request(Some(&snapshot), &answering).unwrap();
        assert_eq!((shown.id.as_str(), waiting), ("early", 2));
        answering.insert("early".to_owned());
        assert_eq!(
            notice_request(Some(&snapshot), &answering).unwrap().0.id,
            "late"
        );
        answering.insert("late".to_owned());
        assert!(notice_request(Some(&snapshot), &answering).is_none());
        assert!(notice_request(None, &HashSet::new()).is_none());
        assert!(notice_request(Some(&McpServersSnapshot::default()), &HashSet::new()).is_none());
    }

    #[test]
    fn a_request_says_what_who_and_exactly_what_runs() {
        let r = request("r", 1, McpRequestStatus::Pending);
        assert_eq!(request_title(&r), "An agent asks to add Files");
        assert_eq!(
            request_detail(&r).as_deref(),
            Some("Runs npx -y \"two words\" on this computer")
        );
        assert_eq!(request_who(&r, &[]), "An agent: “To read your docs”");
        let off = McpRequestView {
            change: McpChange::SetEnabled {
                server: "linear".into(),
                enabled: false,
            },
            reason: None,
            title: "Linear".into(),
            ..r
        };
        assert_eq!(request_title(&off), "An agent asks to turn off Linear");
        assert_eq!(request_who(&off, &[]), "An agent asked.");
        assert_eq!(request_detail(&off), None);
    }

    #[test]
    fn every_preset_with_a_mark_has_one_registered() {
        for icon in [
            "linear",
            "notion",
            "sentry",
            "atlassian",
            "stripe",
            "supabase",
            "vercel",
            "cloudflare",
            "posthog",
        ] {
            assert!(brand_mark(icon).is_some(), "{icon}");
        }
        assert!(
            brand_mark("context7").is_none(),
            "its initial on a hue instead"
        );
        assert_eq!(hue_for("Context7"), hue_for("Context7"));
    }

    /// The page draws its cards, presets and every dialog; a preset that
    /// signs in only with an app of the person's own asks for it first.
    #[gpui::test]
    fn the_page_and_its_dialogs_draw(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext;
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            crate::settings::init(Default::default(), dir.path(), cx);
            gpui_base::init(cx);
            cx.set_global(crate::theme::Theme::default());
        });
        let mut linear = server("linear", Some("linear"), "Linear", Some("Work"));
        linear.auth_kind = McpAuthKind::OAuth;
        linear.agent_name = "linear_work".into();
        let mut linear_2 = server("linear-2", Some("linear"), "Linear", Some("Personal"));
        linear_2.auth_kind = McpAuthKind::OAuth;
        linear_2.status = McpServerStatus::NeedsAuth;
        let mut files = server("files", None, "Files", None);
        files.transport = McpTransport::Stdio;
        files.auth_kind = McpAuthKind::None;
        files.command = Some("npx".into());
        let preset = |id: &str, name: &str, client_required| McpPreset {
            id: id.into(),
            name: name.into(),
            description: format!("{name} things."),
            icon: id.into(),
            auth_kind: McpAuthKind::OAuth,
            url: format!("https://mcp.{id}.dev/mcp"),
            client_required,
            ..Default::default()
        };
        let snapshot = McpServersSnapshot {
            presets: vec![
                preset("linear", "Linear", false),
                preset("slack", "Slack", true),
                preset("context7", "Context7", false),
            ],
            servers: vec![linear.clone(), linear_2, files.clone()],
            client_redirect_uri: DEFAULT_REDIRECT_URI.into(),
            requests: Vec::new(),
        };
        let window = cx.add_window(|_, cx| {
            let state = cx.new(|_| AppState::new());
            state.update(cx, |state, _| {
                state.apply_mcp_servers(snapshot.clone());
            });
            McpPage::new(state, cx)
        });
        let draw = |cx: &mut gpui::TestAppContext| {
            cx.update_window(window.into(), |_, window, cx| window.draw(cx).clear())
                .unwrap();
        };
        draw(cx);
        window
            .update(cx, |page, _, cx| {
                let slack = page.preset("slack", cx).unwrap();
                page.connect_preset(slack, cx);
                assert!(matches!(
                    &page.dialog,
                    Some(Dialog::Connect(Connect {
                        step: Step::Client,
                        ..
                    }))
                ));
            })
            .unwrap();
        draw(cx);
        window
            .update(cx, |page, _, cx| {
                page.add_account(&linear, cx);
                assert!(matches!(
                    &page.dialog,
                    Some(Dialog::Connect(Connect {
                        step: Step::Account,
                        ..
                    }))
                ));
                // Its first account's name is taken already.
                page.inputs
                    .account
                    .update(cx, |input, cx| input.set_text("work", cx));
                assert!(
                    page.account_problem(cx)
                        .is_some_and(|p| p.contains("already have a Linear account"))
                );
                page.inputs
                    .account
                    .update(cx, |input, cx| input.set_text("Side", cx));
                assert_eq!(page.account_problem(cx), None);
            })
            .unwrap();
        draw(cx);
        window
            .update(cx, |page, _, cx| {
                page.open_form(Some(&files), cx);
                assert_eq!(page.inputs.command.read(cx).text(), "npx");
            })
            .unwrap();
        draw(cx);
        window
            .update(cx, |page, _, cx| {
                page.open_rename(&linear, cx);
                assert_eq!(page.inputs.rename.read(cx).text(), "Work");
                page.inputs
                    .rename
                    .update(cx, |input, cx| input.set_text("Personal", cx));
                assert!(page.rename_problem("linear", cx).is_some());
            })
            .unwrap();
        draw(cx);
        window
            .update(cx, |page, _, cx| {
                page.run_menu_action(
                    MenuAction::RemoveService(
                        vec!["linear".into(), "linear-2".into()],
                        "Linear".into(),
                    ),
                    cx,
                );
                assert!(matches!(&page.dialog, Some(Dialog::Remove { ids, .. }) if ids.len() == 2));
                assert!(page.dismiss_on_escape(cx));
                assert!(page.dialog.is_none());
            })
            .unwrap();
        draw(cx);
    }
}
