//! Guest links (Settings → Labs): one chat shared with one person in their
//! browser, no account, for 24 hours. The page is the Commutator server's
//! (`/g/{device}#{secret}`); its socket reaches this engine as
//! [`commutator_rpc::device_room::GUEST_KIND`] frames, served by
//! [`GuestService`] and nothing else.
//!
//! The guest sees the transcript as text and can write; what they write waits
//! here as a request until the owner sends it (a queued message, so a normal
//! turn in the chat's own config) or dismisses it. The first browser to join
//! keeps the link. Turning the Lab off pauses every link: guest calls are
//! refused and their watches end, until it's back on.
//!
//! Kept in `guest-links.json` beside the Labs settings; the secret and the
//! guest's session only as SHA-256.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use commutator_rpc::{RpcError, RpcReply, RpcService, methods};
use futures::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::watch;

use crate::labs::Labs;

pub const TTL_MS: i64 = 24 * 60 * 60 * 1000;
const MAX_TEXT: usize = 8 * 1024;
const MAX_PENDING: usize = 10;
const MAX_NAME_CHARS: usize = 40;
/// Transcript entries a guest sees.
const WINDOW: usize = 60;
/// A streaming reply changes many times a second; the guest gets one view per this.
const COALESCE: Duration = Duration::from_millis(400);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Share {
    pub id: String,
    pub chat_id: String,
    pub title: String,
    secret_sha: String,
    #[serde(default)]
    session_sha: Option<String>,
    #[serde(default)]
    pub guest_name: Option<String>,
    /// Epoch millis.
    pub expires_at: i64,
    #[serde(default)]
    pub requests: Vec<GuestRequest>,
    /// The guest's messages go to the agent without the owner's Send.
    #[serde(default)]
    pub auto_send: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuestRequest {
    pub id: String,
    pub text: String,
    pub at: i64,
}

impl Share {
    /// What the owner's app shows.
    pub fn owner_view(&self) -> Value {
        json!({
            "shareId": self.id,
            "guestName": self.guest_name,
            "expiresAt": self.expires_at,
            "requests": self.requests,
            "autoSend": self.auto_send,
        })
    }

    /// A guest's message as the chat gets it, so the agent knows who asked.
    pub fn guest_text(&self, text: &str) -> String {
        format!("{} (guest): {text}", self.guest_name.as_deref().unwrap_or("Guest"))
    }
}

pub struct GuestLinks {
    path: PathBuf,
    shares: Mutex<Vec<Share>>,
    changes: watch::Sender<u64>,
    /// `(server url, device id)` of the room this engine hosts: where links point.
    server: Mutex<Option<(String, String)>>,
}

fn sha(value: &str) -> String {
    Sha256::digest(value.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

fn token() -> String {
    commutator_rpc::ipc_auth::generate_token().expect("OS randomness")
}

pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn failed(message: &str) -> RpcError {
    RpcError::Failed(message.into())
}

impl GuestLinks {
    pub fn open(dir: &Path) -> Self {
        let path = dir.join("guest-links.json");
        let shares = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            path,
            shares: Mutex::new(shares),
            changes: watch::Sender::new(0),
            server: Mutex::new(None),
        }
    }

    pub fn set_server(&self, url: &str, device_id: &str) {
        *self.server.lock().unwrap_or_else(PoisonError::into_inner) =
            Some((url.trim_end_matches('/').to_owned(), device_id.to_owned()));
    }

    fn server(&self) -> Option<(String, String)> {
        self.server.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }

    /// Something a watcher should look at again (a Labs change, too).
    pub fn bump(&self) {
        self.changes.send_modify(|n| *n += 1);
    }

    /// Change the shares, drop the expired, save, tell the watchers.
    fn update<T>(&self, now: i64, f: impl FnOnce(&mut Vec<Share>) -> Result<T, RpcError>) -> Result<T, RpcError> {
        let mut shares = self.shares.lock().unwrap_or_else(PoisonError::into_inner);
        shares.retain(|share| share.expires_at > now);
        let out = f(&mut shares)?;
        // ponytail: a failed save keeps the change in memory; links then end with the engine.
        if let Err(error) = save(&self.path, &shares) {
            tracing::warn!(%error, "guest links: save failed");
        }
        drop(shares);
        self.bump();
        Ok(out)
    }

    fn read<T>(&self, f: impl FnOnce(&[Share]) -> T) -> T {
        f(&self.shares.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// A new link for `chat_id` (ending its old one): the share and its secret.
    pub fn create(&self, chat_id: &str, title: &str, now: i64) -> Result<(Share, String), RpcError> {
        let secret = token();
        let share = Share {
            id: token(),
            chat_id: chat_id.into(),
            title: title.into(),
            secret_sha: sha(&secret),
            session_sha: None,
            guest_name: None,
            expires_at: now + TTL_MS,
            requests: Vec::new(),
            auto_send: false,
        };
        self.update(now, |shares| {
            shares.retain(|s| s.chat_id != chat_id);
            shares.push(share.clone());
            Ok(())
        })?;
        Ok((share, secret))
    }

    /// The link to `share` with `secret`, once this engine hosts a room.
    pub fn url(&self, secret: &str) -> Option<String> {
        self.server().map(|(server, device)| format!("{server}/g/{device}#{secret}"))
    }

    pub fn stop(&self, chat_id: &str, now: i64) -> Result<bool, RpcError> {
        self.update(now, |shares| {
            let before = shares.len();
            shares.retain(|s| s.chat_id != chat_id);
            Ok(shares.len() != before)
        })
    }

    pub fn for_chat(&self, chat_id: &str, now: i64) -> Option<Share> {
        self.read(|shares| shares.iter().find(|s| s.chat_id == chat_id && s.expires_at > now).cloned())
    }

    /// The first browser with the secret gets a session; the link is then its.
    pub fn join(&self, secret: &str, name: &str, now: i64) -> Result<(String, Share), RpcError> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > MAX_NAME_CHARS {
            return Err(failed("Enter a name of up to 40 characters."));
        }
        let secret_sha = sha(secret);
        let session = token();
        self.update(now, |shares| {
            let share = shares
                .iter_mut()
                .find(|s| s.secret_sha == secret_sha)
                .ok_or_else(|| failed("This link has ended."))?;
            if share.session_sha.is_some() {
                return Err(failed("This link was already opened in another browser."));
            }
            share.session_sha = Some(sha(&session));
            share.guest_name = Some(name.to_owned());
            Ok((session, share.clone()))
        })
    }

    pub fn by_session(&self, session: &str, now: i64) -> Result<Share, RpcError> {
        let session_sha = sha(session);
        self.read(|shares| {
            shares
                .iter()
                .find(|s| s.session_sha.as_deref() == Some(session_sha.as_str()) && s.expires_at > now)
                .cloned()
        })
        .ok_or_else(|| failed("This link has ended."))
    }

    pub fn submit(&self, session: &str, text: &str, now: i64) -> Result<GuestRequest, RpcError> {
        let text = text.trim();
        if text.is_empty() {
            return Err(failed("The message is empty."));
        }
        if text.len() > MAX_TEXT {
            return Err(failed("The message is too long (8 KB at most)."));
        }
        let session_sha = sha(session);
        self.update(now, |shares| {
            let share = shares
                .iter_mut()
                .find(|s| s.session_sha.as_deref() == Some(session_sha.as_str()))
                .ok_or_else(|| failed("This link has ended."))?;
            if share.requests.len() >= MAX_PENDING {
                return Err(failed("Wait for the host to answer your earlier messages."));
            }
            let request = GuestRequest { id: token(), text: text.to_owned(), at: now };
            share.requests.push(request.clone());
            Ok(request)
        })
    }

    /// Turn auto-send on or off; turning it on hands back what was waiting,
    /// for the caller to send, with the share as it is now.
    pub fn set_auto_send(&self, chat_id: &str, on: bool, now: i64) -> Result<(Share, Vec<GuestRequest>), RpcError> {
        self.update(now, |shares| {
            let share = shares
                .iter_mut()
                .find(|s| s.chat_id == chat_id)
                .ok_or_else(|| failed("This chat has no guest link."))?;
            share.auto_send = on;
            let waiting = if on { std::mem::take(&mut share.requests) } else { Vec::new() };
            Ok((share.clone(), waiting))
        })
    }

    /// Take a guest's request off `chat_id`'s share, to send or drop.
    pub fn take(&self, chat_id: &str, id: &str, now: i64) -> Result<Option<GuestRequest>, RpcError> {
        self.update(now, |shares| {
            Ok(shares.iter_mut().find(|s| s.chat_id == chat_id).and_then(|share| {
                let at = share.requests.iter().position(|r| r.id == id)?;
                Some(share.requests.remove(at))
            }))
        })
    }
}

impl GuestLinks {
    /// Put a taken request back (its send failed).
    pub fn restore(&self, chat_id: &str, request: GuestRequest) -> Result<(), RpcError> {
        self.update(now_ms(), |shares| {
            if let Some(share) = shares.iter_mut().find(|s| s.chat_id == chat_id) {
                share.requests.insert(0, request);
            }
            Ok(())
        })
    }
}

fn save(path: &Path, shares: &[Share]) -> std::io::Result<()> {
    let parent = path.parent().expect("guest links have a directory");
    std::fs::create_dir_all(parent)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer_pretty(&mut temp, shares)?;
    temp.persist(path).map_err(|error| error.error)?;
    Ok(())
}

/// What a guest link's browser may call, and nothing else.
pub struct GuestService {
    pub labs: Arc<Labs>,
    /// The engine's own service, called as this device (for the transcript).
    pub rpc: Arc<dyn RpcService>,
}

#[derive(Deserialize)]
struct Params {
    #[serde(default)]
    secret: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    session: String,
    #[serde(default)]
    text: String,
}

const PAUSED: &str = "Guest links are paused on the host's computer.";

#[async_trait::async_trait]
impl RpcService for GuestService {
    async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
        if !self.labs.get().guest_links {
            return Err(failed(PAUSED));
        }
        let p: Params = serde_json::from_value(params).map_err(|e| RpcError::BadParams(e.to_string()))?;
        let links = self.labs.guest_links();
        match method {
            "GuestJoin" => {
                let (session, share) = links.join(&p.secret, &p.name, now_ms())?;
                RpcReply::value(&json!({ "session": session, "shareId": share.id }))
            }
            "GuestSend" => {
                let request = links.submit(&p.session, &p.text, now_ms())?;
                let share = links.by_session(&p.session, now_ms())?;
                let mut sent = false;
                if share.auto_send && links.take(&share.chat_id, &request.id, now_ms())?.is_some() {
                    let queued = self
                        .rpc
                        .handle(
                            methods::QUEUE_MESSAGE,
                            json!({ "chatId": share.chat_id, "text": share.guest_text(&request.text) }),
                        )
                        .await;
                    match queued {
                        Ok(_) => sent = true,
                        // It waits for the owner instead.
                        Err(error) => {
                            tracing::warn!(%error, "guest links: auto-send failed");
                            links.restore(&share.chat_id, request.clone())?;
                        }
                    }
                }
                RpcReply::value(&json!({ "id": request.id, "sent": sent }))
            }
            "GuestWatch" => self.watch(p.session).await,
            _ => Err(failed("Not available to guests.")),
        }
    }
}

impl GuestService {
    /// The chat as the guest sees it, again on every change, until the link
    /// ends or pauses.
    async fn watch(&self, session: String) -> Result<RpcReply, RpcError> {
        let links = self.labs.guest_links();
        let share = links.by_session(&session, now_ms())?;
        let reply = self
            .rpc
            .handle(
                methods::WATCH_DOC_MESSAGES,
                json!({ "chatId": share.chat_id, "window": { "limit": WINDOW } }),
            )
            .await?;
        let RpcReply::Stream(transcript) = reply else {
            return Err(failed("The chat isn't available."));
        };
        struct State {
            labs: Arc<Labs>,
            session: String,
            transcript: futures::stream::BoxStream<'static, Value>,
            changes: watch::Receiver<u64>,
            entries: Vec<commutator_doc::SessionMessageEntry>,
            opened: bool,
        }
        let state = State {
            labs: self.labs.clone(),
            session,
            transcript,
            changes: links.subscribe(),
            entries: Vec::new(),
            opened: false,
        };
        let stream = futures::stream::unfold(state, |mut state| async move {
            // Wait for the opening reset, then for any change, then let a burst settle.
            loop {
                let mut changed = false;
                tokio::select! {
                    item = state.transcript.next() => {
                        let mut item = item?;
                        state.opened |= item.get("reset").is_some();
                        if let Some(object) = item.as_object_mut() {
                            object.remove("window");
                        }
                        let frame: commutator_doc::transcript_delta::TranscriptFrame =
                            serde_json::from_value(item).ok()?;
                        commutator_doc::transcript_delta::apply_transcript_frame(&mut state.entries, frame).ok()?;
                    }
                    result = state.changes.changed() => {
                        result.ok()?;
                        changed = true;
                    }
                }
                if !state.opened {
                    continue;
                }
                if !changed {
                    let settle = tokio::time::sleep(COALESCE);
                    tokio::pin!(settle);
                    loop {
                        tokio::select! {
                            _ = &mut settle => break,
                            item = state.transcript.next() => {
                                let mut item = item?;
                                if let Some(object) = item.as_object_mut() {
                                    object.remove("window");
                                }
                                let frame = serde_json::from_value(item).ok()?;
                                commutator_doc::transcript_delta::apply_transcript_frame(&mut state.entries, frame).ok()?;
                            }
                        }
                    }
                }
                break;
            }
            if !state.labs.get().guest_links {
                return None;
            }
            let share = state.labs.guest_links().by_session(&state.session, now_ms()).ok()?;
            let view = guest_view(&share, &state.entries);
            Some((view, state))
        });
        Ok(RpcReply::Stream(stream.boxed()))
    }
}

/// The share as its guest sees it: the chat as text (tools as one-liners, no
/// reasoning), and their own messages still waiting for the host.
pub fn guest_view(share: &Share, entries: &[commutator_doc::SessionMessageEntry]) -> Value {
    let messages: Vec<Value> = commutator_mcp::render_entries(entries, commutator_mcp::RenderOptions::default())
        .into_iter()
        .map(|m| {
            let html = message_html(&m.text);
            json!({ "id": m.id, "role": m.role, "text": m.text, "html": html, "tools": m.tools, "status": m.status })
        })
        .collect();
    json!({
        "title": share.title,
        "guestName": share.guest_name,
        "expiresAt": share.expires_at,
        "autoSend": share.auto_send,
        "messages": messages,
        "requests": share.requests,
    })
}

/// A message's markdown as HTML for the guest page, through the parser the
/// desktop transcript uses. Every text is escaped and no raw HTML passes;
/// links only for http(s) and mailto, images as their alt text.
pub fn message_html(markdown: &str) -> String {
    let mut out = String::new();
    for top in &commutator_markdown::parse_message(markdown).blocks {
        block_html(&top.block, &mut out);
    }
    out
}

fn escape_into(text: &str, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
}

fn block_html(block: &commutator_markdown::Block, out: &mut String) {
    use commutator_markdown::Block;
    use commutator_markdown::parser::TableAlign;
    match block {
        Block::Paragraph { runs } => {
            out.push_str("<p>");
            runs_html(runs, out);
            out.push_str("</p>");
        }
        Block::Heading { level, runs } => {
            let level = (*level).clamp(1, 6);
            out.push_str(&format!("<h{level}>"));
            runs_html(runs, out);
            out.push_str(&format!("</h{level}>"));
        }
        Block::CodeBlock { language, code } => {
            out.push_str("<pre data-lang=\"");
            escape_into(language.as_deref().unwrap_or(""), out);
            out.push_str("\"><code>");
            escape_into(code.strip_suffix('\n').unwrap_or(code), out);
            out.push_str("</code></pre>");
        }
        Block::BlockQuote { alert, children } => {
            match alert {
                Some(kind) => {
                    let kind = format!("{kind:?}").to_lowercase();
                    out.push_str(&format!("<blockquote class=\"alert {kind}\"><p class=\"alert-title\">{kind}</p>"));
                }
                None => out.push_str("<blockquote>"),
            }
            children.iter().for_each(|b| block_html(b, out));
            out.push_str("</blockquote>");
        }
        Block::List { ordered_start, items } => {
            match ordered_start {
                Some(start) if *start != 1 => out.push_str(&format!("<ol start=\"{start}\">")),
                Some(_) => out.push_str("<ol>"),
                None => out.push_str("<ul>"),
            }
            for item in items {
                out.push_str("<li>");
                item.iter().for_each(|b| block_html(b, out));
                out.push_str("</li>");
            }
            out.push_str(if ordered_start.is_some() { "</ol>" } else { "</ul>" });
        }
        Block::Table { header, rows, align } => {
            let cell = |tag: &str, i: usize, runs: &[commutator_markdown::InlineRun], out: &mut String| {
                let style = match align.get(i) {
                    Some(TableAlign::Center) => " style=\"text-align:center\"",
                    Some(TableAlign::Right) => " style=\"text-align:right\"",
                    _ => "",
                };
                out.push_str(&format!("<{tag}{style}>"));
                runs_html(runs, out);
                out.push_str(&format!("</{tag}>"));
            };
            out.push_str("<div class=\"table\"><table><thead><tr>");
            header.iter().enumerate().for_each(|(i, runs)| cell("th", i, runs, out));
            out.push_str("</tr></thead><tbody>");
            for row in rows {
                out.push_str("<tr>");
                row.iter().enumerate().for_each(|(i, runs)| cell("td", i, runs, out));
                out.push_str("</tr>");
            }
            out.push_str("</tbody></table></div>");
        }
        // ponytail: TeX shown as source; a renderer when guests ask for one.
        Block::Math { tex } => {
            out.push_str("<pre class=\"math\"><code>");
            escape_into(tex, out);
            out.push_str("</code></pre>");
        }
        Block::Rule => out.push_str("<hr>"),
    }
}

fn runs_html(runs: &[commutator_markdown::InlineRun], out: &mut String) {
    for run in runs {
        let style = &run.style;
        if let Some(task) = &style.task {
            out.push_str(if task.checked {
                "<input type=\"checkbox\" checked disabled> "
            } else {
                "<input type=\"checkbox\" disabled> "
            });
            continue;
        }
        let text = match &style.image {
            Some(image) => image.alt.as_str(),
            None => run.text.as_str(),
        };
        let link = style.link.as_deref().filter(|url| {
            let lower = url.trim_start().to_ascii_lowercase();
            ["http://", "https://", "mailto:"].iter().any(|scheme| lower.starts_with(scheme))
        });
        let mut close = Vec::new();
        if let Some(url) = link {
            out.push_str("<a href=\"");
            escape_into(url, out);
            out.push_str("\" target=\"_blank\" rel=\"noopener noreferrer\">");
            close.push("</a>");
        }
        for (on, open, end) in [
            (style.bold, "<strong>", "</strong>"),
            (style.italic, "<em>", "</em>"),
            (style.strikethrough, "<del>", "</del>"),
            (style.code || style.math, "<code>", "</code>"),
        ] {
            if on {
                out.push_str(open);
                close.push(end);
            }
        }
        // A message's own line breaks arrive as "\n" runs (GFM breaks).
        let mut lines = text.split('\n');
        if let Some(first) = lines.next() {
            escape_into(first, out);
        }
        for line in lines {
            out.push_str("<br>");
            escape_into(line, out);
        }
        close.iter().rev().for_each(|end| out.push_str(end));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_is_one_browsers_and_holds_requests_until_taken() {
        let dir = tempfile::tempdir().unwrap();
        let links = GuestLinks::open(dir.path());
        assert_eq!(links.url("s"), None, "no room hosted yet, no link");
        links.set_server("https://example.test/", "laptop");
        let (share, secret) = links.create("chat-1", "Fix the build", 1_000).unwrap();
        assert_eq!(links.url(&secret).unwrap(), format!("https://example.test/g/laptop#{secret}"));
        assert!(links.join("wrong", "Ann", 1_001).is_err());
        assert!(links.join(&secret, "  ", 1_001).is_err());
        let (session, joined) = links.join(&secret, "Ann", 1_001).unwrap();
        assert_eq!(joined.guest_name.as_deref(), Some("Ann"));
        // One browser: the link is spent.
        assert!(links.join(&secret, "Bob", 1_002).is_err());

        let request = links.submit(&session, " please run the tests ", 1_003).unwrap();
        assert_eq!(request.text, "please run the tests");
        assert!(links.submit("not-a-session", "hi", 1_003).is_err());
        assert!(links.submit(&session, "", 1_003).is_err());
        assert!(links.submit(&session, &"x".repeat(MAX_TEXT + 1), 1_003).is_err());

        // Survives a restart, secrets not stored in the clear.
        let saved = std::fs::read_to_string(dir.path().join("guest-links.json")).unwrap();
        assert!(!saved.contains(&secret) && !saved.contains(&session));
        let reopened = GuestLinks::open(dir.path());
        assert_eq!(reopened.by_session(&session, 1_004).unwrap().requests.len(), 1);

        assert_eq!(links.take("chat-1", &request.id, 1_005).unwrap(), Some(request.clone()));
        assert_eq!(links.take("chat-1", &request.id, 1_005).unwrap(), None);

        // Auto-send hands back what waited and is kept; the agent sees who asked.
        let waiting = links.submit(&session, "and the Linux job", 1_006).unwrap();
        let (share_now, drained) = links.set_auto_send("chat-1", true, 1_007).unwrap();
        assert_eq!(drained, vec![waiting]);
        assert!(share_now.auto_send && share_now.requests.is_empty());
        assert_eq!(share_now.guest_text("hi"), "Ann (guest): hi");
        assert!(GuestLinks::open(dir.path()).for_chat("chat-1", 1_008).unwrap().auto_send);
        assert!(links.set_auto_send("no-such-chat", true, 1_008).is_err());
        // A file from before auto-send still loads.
        let old: Share = serde_json::from_value(json!({
            "id": "s", "chatId": "c", "title": "t", "secretSha": "x", "expiresAt": 1
        }))
        .unwrap();
        assert!(!old.auto_send);

        // Expiry, then a new link ends the old one.
        assert!(links.by_session(&session, share.expires_at).is_err());
        let (_, secret2) = links.create("chat-1", "Fix the build", 2_000).unwrap();
        assert!(links.by_session(&session, 2_001).is_err());
        let (session2, _) = links.join(&secret2, "Ann", 2_001).unwrap();
        assert!(links.stop("chat-1", 2_002).unwrap());
        assert!(links.by_session(&session2, 2_003).is_err());
    }

    #[test]
    fn message_html_escapes_and_keeps_only_safe_links() {
        let html = message_html(
            "Hi <script>alert(1)</script> [x](javascript:alert(1)) [ok](https://a.test/?q=\"1\")\n\n\
             ```ts\nconst a = 1 < 2;\n```\n\n- [x] done\n- two\n\n| a | b |\n|:-:|--:|\n| 1 | 2 |\n\n> [!WARNING]\n> careful",
        );
        assert!(!html.contains("<script>") && html.contains("&lt;script&gt;"), "{html}");
        assert!(!html.contains("javascript:"), "{html}");
        assert!(html.contains("<a href=\"https://a.test/?q=&quot;1&quot;\""), "{html}");
        assert!(html.contains("<pre data-lang=\"ts\"><code>const a = 1 &lt; 2;</code></pre>"), "{html}");
        assert!(html.contains("<input type=\"checkbox\" checked disabled>") && html.contains("<ul>"), "{html}");
        assert!(html.contains("<th style=\"text-align:center\">a</th>") && html.contains("<td style=\"text-align:right\">2</td>"), "{html}");
        assert!(html.contains("<blockquote class=\"alert warning\">"), "{html}");
    }
}
