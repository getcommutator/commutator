//! Guest links: one chat shared with people in their
//! browsers, no account, each by a link of their own for 24 hours. The page
//! is the Commutator server's (`/g/{device}#{secret}`); its socket reaches
//! this engine as [`commutator_rpc::device_room::GUEST_KIND`] frames, served
//! by [`GuestService`] and nothing else.
//!
//! A guest sees the transcript as text and can write; what they write waits
//! here as a request until the owner sends it (a queued message, so a normal
//! turn in the chat's own config) or dismisses it. Each link is one person's:
//! the first browser to join keeps it, and inviting someone else makes another
//! link in the same share.
//!
//! Kept in `guest-links.json` beside the Labs settings; the secrets and the
//! guests' sessions only as SHA-256.

use std::collections::HashMap;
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
/// People one chat may be shared with at once, opened or not.
const MAX_GUESTS: usize = 10;
/// Files a guest may have uploaded and not sent yet, and attach to one message.
const MAX_FILES: usize = 10;
/// Transcript entries a guest sees.
const WINDOW: usize = 60;
/// The most a guest's view holds. A change sends only what changed, but each
/// still renders this many entries to see what did.
const MAX_WINDOW: usize = 2000;
/// A streaming reply changes many times a second; the guest gets one view per this.
const COALESCE: Duration = Duration::from_millis(400);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Share {
    pub id: String,
    pub chat_id: String,
    pub title: String,
    /// One per link, oldest first; the share ends with its last.
    #[serde(default)]
    pub guests: Vec<Guest>,
    #[serde(default)]
    pub requests: Vec<GuestRequest>,
    /// The guests' messages go to the agent without the owner's Send.
    #[serde(default)]
    pub auto_send: bool,
    /// A file from before guests were a list kept its one guest here
    /// ([`Share::migrate`]).
    #[serde(default, skip_serializing)]
    secret_sha: Option<String>,
    #[serde(default, skip_serializing)]
    session_sha: Option<String>,
    #[serde(default, skip_serializing)]
    guest_name: Option<String>,
    #[serde(default, skip_serializing)]
    expires_at: Option<i64>,
}

/// One person's link into a share.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Guest {
    pub id: String,
    secret_sha: String,
    #[serde(default)]
    session_sha: Option<String>,
    /// `None` until someone opens the link.
    #[serde(default)]
    pub name: Option<String>,
    /// Their profile photo, when they joined signed in to the server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<String>,
    /// Epoch millis.
    pub expires_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuestRequest {
    pub id: String,
    pub text: String,
    pub at: i64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<GuestAttachment>,
    /// Who wrote it: their [`Guest::id`], and their name then, which stays
    /// when the owner removes them.
    #[serde(default)]
    pub guest: String,
    #[serde(default)]
    pub name: String,
}

/// A file a guest uploaded: where it landed on this device, and its name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GuestAttachment {
    pub name: String,
    pub path: String,
}

impl GuestRequest {
    /// As `viewer` sees it: never a path on this device; who wrote it, and
    /// whether it's theirs to take back.
    fn guest_view(&self, viewer: &str) -> Value {
        let names: Vec<&str> = self.attachments.iter().map(|a| a.name.as_str()).collect();
        json!({
            "id": self.id, "text": self.text, "at": self.at, "attachments": names,
            "name": self.name, "mine": self.guest == viewer,
        })
    }
}

impl Share {
    /// When the last of its links ends.
    pub fn expires_at(&self) -> i64 {
        self.guests.iter().map(|g| g.expires_at).max().unwrap_or(0)
    }

    /// A share saved with one guest of its own becomes one with a list.
    fn migrate(&mut self) {
        if let Some(secret_sha) = self.secret_sha.take() {
            for request in self.requests.iter_mut().filter(|r| r.guest.is_empty()) {
                request.guest.clone_from(&self.id);
                request.name = self.guest_name.clone().unwrap_or_default();
            }
            self.guests.push(Guest {
                id: self.id.clone(),
                secret_sha,
                session_sha: self.session_sha.take(),
                name: self.guest_name.take(),
                picture: None,
                expires_at: self.expires_at.take().unwrap_or(0),
            });
        }
    }

    /// What the owner's app shows.
    pub fn owner_view(&self) -> Value {
        let names: Vec<&str> = self.guests.iter().filter_map(|g| g.name.as_deref()).collect();
        let guests: Vec<Value> = self
            .guests
            .iter()
            .map(|g| json!({ "id": g.id, "name": g.name, "picture": g.picture, "expiresAt": g.expires_at }))
            .collect();
        json!({
            "shareId": self.id,
            // An app from before `guests` shows one name: everyone who joined.
            "guestName": (!names.is_empty()).then(|| names.join(", ")),
            "expiresAt": self.expires_at(),
            "guests": guests,
            "requests": self.requests,
            "autoSend": self.auto_send,
        })
    }

    /// `QueueMessage`'s params for one of the guests' messages, files and
    /// all, named after who wrote it so the agent knows who asked.
    pub fn queue_params(&self, request: &GuestRequest) -> Value {
        let paths: Vec<&str> = request.attachments.iter().map(|a| a.path.as_str()).collect();
        let name = if request.name.is_empty() { "Guest" } else { &request.name };
        // Their photo from their link, while it's there.
        let picture = self.guests.iter().find(|g| g.id == request.guest).and_then(|g| g.picture.as_deref());
        let text = commutator_proto::guest_mentions::guest_message(name, picture, &request.text);
        json!({ "chatId": self.chat_id, "text": text, "attachments": paths })
    }
}

/// Where the guest with `session_sha` is: their share's index and theirs in it.
fn seat(shares: &[Share], session_sha: &str) -> Option<(usize, usize)> {
    shares.iter().enumerate().find_map(|(s, share)| {
        let g = share.guests.iter().position(|g| g.session_sha.as_deref() == Some(session_sha))?;
        Some((s, g))
    })
}

pub struct GuestLinks {
    path: PathBuf,
    shares: Mutex<Vec<Share>>,
    changes: watch::Sender<u64>,
    /// `(server url, device id)` of the room this engine hosts: where links point.
    server: Mutex<Option<(String, String)>>,
    /// Per shared chat, the pictures its guest was last shown: key → path.
    /// `GuestImage` reads only these, so a guest names no path of its own.
    images: Mutex<HashMap<String, HashMap<String, String>>>,
    /// Per guest session (its SHA), the files it uploaded and hasn't sent
    /// yet, by the id the page gave each.
    staged: Mutex<HashMap<String, Vec<(String, GuestAttachment)>>>,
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
        let mut shares: Vec<Share> = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        shares.iter_mut().for_each(Share::migrate);
        Self {
            path,
            shares: Mutex::new(shares),
            changes: watch::Sender::new(0),
            server: Mutex::new(None),
            images: Mutex::default(),
            staged: Mutex::default(),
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

    /// Something a watcher should look at again.
    fn bump(&self) {
        self.changes.send_modify(|n| *n += 1);
    }

    /// Change the shares, drop the expired links (and shares left without
    /// one), save, tell the watchers.
    fn update<T>(&self, now: i64, f: impl FnOnce(&mut Vec<Share>) -> Result<T, RpcError>) -> Result<T, RpcError> {
        let mut shares = self.shares.lock().unwrap_or_else(PoisonError::into_inner);
        shares.iter_mut().for_each(|share| share.guests.retain(|g| g.expires_at > now));
        shares.retain(|share| !share.guests.is_empty());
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

    /// A new link for one more person in `chat_id`'s share (made with the
    /// first): the share, the link's guest and its secret.
    pub fn create(&self, chat_id: &str, title: &str, now: i64) -> Result<(Share, Guest, String), RpcError> {
        let secret = token();
        let guest =
            Guest { id: token(), secret_sha: sha(&secret), session_sha: None, name: None, picture: None, expires_at: now + TTL_MS };
        let share = self.update(now, |shares| {
            let at = match shares.iter().position(|s| s.chat_id == chat_id) {
                Some(at) => at,
                None => {
                    shares.push(Share {
                        id: token(),
                        chat_id: chat_id.into(),
                        title: title.into(),
                        guests: Vec::new(),
                        requests: Vec::new(),
                        auto_send: false,
                        secret_sha: None,
                        session_sha: None,
                        guest_name: None,
                        expires_at: None,
                    });
                    shares.len() - 1
                }
            };
            let share = &mut shares[at];
            if share.guests.len() >= MAX_GUESTS {
                return Err(failed("This chat has 10 guest links already. Remove one first."));
            }
            share.title = title.into();
            share.guests.push(guest.clone());
            Ok(share.clone())
        })?;
        Ok((share, guest, secret))
    }

    /// End one person's link; the share ends with its last. Their waiting
    /// messages stay for the owner to send or dismiss.
    pub fn remove_guest(&self, chat_id: &str, guest_id: &str, now: i64) -> Result<bool, RpcError> {
        let removed = self.update(now, |shares| {
            let Some(share) = shares.iter_mut().find(|s| s.chat_id == chat_id) else {
                return Ok(None);
            };
            let Some(at) = share.guests.iter().position(|g| g.id == guest_id) else {
                return Ok(None);
            };
            let guest = share.guests.remove(at);
            shares.retain(|share| !share.guests.is_empty());
            Ok(Some(guest))
        })?;
        if let Some(session_sha) = removed.as_ref().and_then(|g| g.session_sha.as_ref()) {
            self.staged.lock().unwrap_or_else(PoisonError::into_inner).remove(session_sha);
        }
        Ok(removed.is_some())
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

    /// The chats with a link now.
    pub fn chat_ids(&self, now: i64) -> Vec<String> {
        self.read(|shares| shares.iter().filter(|s| s.expires_at() > now).map(|s| s.chat_id.clone()).collect())
    }

    /// Per shared chat, everyone who joined by a link that still works, in
    /// the order they were invited: chat id → (name, photo if signed in).
    pub fn joined(&self, now: i64) -> HashMap<String, Vec<(String, Option<String>)>> {
        self.read(|shares| {
            shares
                .iter()
                .map(|s| {
                    let joined = s.guests.iter().filter(|g| g.expires_at > now);
                    (s.chat_id.clone(), joined.filter_map(|g| Some((g.name.clone()?, g.picture.clone()))).collect())
                })
                .filter(|(_, joined): &(_, Vec<_>)| !joined.is_empty())
                .collect()
        })
    }

    pub fn for_chat(&self, chat_id: &str, now: i64) -> Option<Share> {
        self.read(|shares| shares.iter().find(|s| s.chat_id == chat_id && s.expires_at() > now).cloned())
    }

    /// The first browser with the secret gets a session; the link is then its.
    pub fn join(&self, secret: &str, name: &str, now: i64) -> Result<(String, Share), RpcError> {
        self.join_as(secret, name, None, now)
    }

    /// [`Self::join`], with the photo of the account the server says they are.
    pub fn join_as(&self, secret: &str, name: &str, picture: Option<&str>, now: i64) -> Result<(String, Share), RpcError> {
        let name = name.trim();
        // ponytail: only an https URL of sane length; the host's app loads it.
        let picture = picture.filter(|p| p.starts_with("https://") && p.len() <= 2048);
        if name.is_empty() || name.chars().count() > MAX_NAME_CHARS {
            return Err(failed("Enter a name of up to 40 characters."));
        }
        let secret_sha = sha(secret);
        let session = token();
        self.update(now, |shares| {
            let share = shares
                .iter_mut()
                .find(|s| s.guests.iter().any(|g| g.secret_sha == secret_sha))
                .ok_or_else(|| failed("This link has ended."))?;
            let guest = share.guests.iter_mut().find(|g| g.secret_sha == secret_sha).expect("found above");
            if guest.session_sha.is_some() {
                return Err(failed("This link was already opened in another browser."));
            }
            guest.session_sha = Some(sha(&session));
            guest.name = Some(name.to_owned());
            guest.picture = picture.map(str::to_owned);
            Ok((session, share.clone()))
        })
    }

    /// The share a guest's session is in, and that guest.
    pub fn by_session(&self, session: &str, now: i64) -> Result<(Share, Guest), RpcError> {
        let session_sha = sha(session);
        self.read(|shares| {
            let (s, g) = seat(shares, &session_sha)?;
            let guest = &shares[s].guests[g];
            (guest.expires_at > now).then(|| (shares[s].clone(), guest.clone()))
        })
        .ok_or_else(|| failed("This link has ended."))
    }

    pub fn submit(&self, session: &str, text: &str, uploads: &[String], now: i64) -> Result<GuestRequest, RpcError> {
        let text = text.trim();
        if text.is_empty() && uploads.is_empty() {
            return Err(failed("The message is empty."));
        }
        if text.len() > MAX_TEXT {
            return Err(failed("The message is too long (8 KB at most)."));
        }
        let session_sha = sha(session);
        self.update(now, |shares| {
            let (s, g) = seat(shares, &session_sha).ok_or_else(|| failed("This link has ended."))?;
            let share = &mut shares[s];
            let guest = share.guests[g].clone();
            if share.requests.iter().filter(|r| r.guest == guest.id).count() >= MAX_PENDING {
                return Err(failed("Wait for the host to answer your earlier messages."));
            }
            let attachments = self.take_staged(&session_sha, uploads)?;
            let request = GuestRequest {
                id: token(),
                text: text.to_owned(),
                at: now,
                attachments,
                guest: guest.id,
                name: guest.name.unwrap_or_default(),
            };
            share.requests.push(request.clone());
            Ok(request)
        })
    }

    /// The guest takes back one of its own messages the host hasn't sent.
    pub fn cancel(&self, session: &str, id: &str, now: i64) -> Result<bool, RpcError> {
        let session_sha = sha(session);
        self.update(now, |shares| {
            let (s, g) = seat(shares, &session_sha).ok_or_else(|| failed("This link has ended."))?;
            let share = &mut shares[s];
            let guest = share.guests[g].id.clone();
            let before = share.requests.len();
            share.requests.retain(|r| r.id != id || r.guest != guest);
            Ok(share.requests.len() != before)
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
    /// A file the guest's page uploaded (`upload`, its own id) landed at `path`.
    fn stage(&self, session: &str, upload: &str, attachment: GuestAttachment) -> Result<(), RpcError> {
        let mut staged = self.staged.lock().unwrap_or_else(PoisonError::into_inner);
        let files = staged.entry(sha(session)).or_default();
        if files.len() >= MAX_FILES {
            return Err(failed("Send or remove the files you attached first (10 at most)."));
        }
        files.retain(|(id, _)| id != upload);
        files.push((upload.to_owned(), attachment));
        Ok(())
    }

    /// The staged files `uploads` names, in that order, off the stage.
    fn take_staged(&self, session_sha: &str, uploads: &[String]) -> Result<Vec<GuestAttachment>, RpcError> {
        if uploads.is_empty() {
            return Ok(Vec::new());
        }
        let mut staged = self.staged.lock().unwrap_or_else(PoisonError::into_inner);
        let files = staged.get_mut(session_sha).ok_or_else(|| failed("Attach the files again."))?;
        let taken = uploads
            .iter()
            .map(|upload| files.iter().find(|(id, _)| id == upload).map(|(_, a)| a.clone()))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| failed("Attach the files again."))?;
        files.retain(|(id, _)| !uploads.contains(id));
        Ok(taken)
    }

    /// What `chat_id`'s guest may load now ([`guest_view`] gives the keys).
    fn set_images(&self, chat_id: &str, images: HashMap<String, String>) {
        self.images.lock().unwrap_or_else(PoisonError::into_inner).insert(chat_id.to_owned(), images);
    }

    fn image_path(&self, chat_id: &str, key: &str) -> Option<String> {
        self.images.lock().unwrap_or_else(PoisonError::into_inner).get(chat_id)?.get(key).cloned()
    }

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
#[derive(Clone)]
pub struct GuestService {
    pub labs: Arc<Labs>,
    /// The engine's own service, called as this device (for the transcript).
    pub rpc: Arc<dyn RpcService>,
    /// The chat's row: its project, branch and model under the guest's composer.
    pub workspace: crate::WorkspaceHost,
    /// Serving a direct (WebRTC) connection, past the server: no `account`
    /// here is the server's word, so none is taken.
    pub direct: bool,
}

/// The account a guest's browser is signed in to, as the server's relay
/// puts it on `GuestJoin` (`commutator-server`'s `vouch`).
#[derive(Deserialize)]
struct Account {
    name: Option<String>,
    picture: Option<String>,
}

#[derive(Deserialize)]
struct Params {
    #[serde(default)]
    account: Option<Account>,
    #[serde(default)]
    secret: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    session: String,
    #[serde(default)]
    text: String,
    /// `GuestCancel`: the waiting message to take back.
    #[serde(default)]
    id: String,
    /// `GuestSend`: the uploads to attach, by the page's ids.
    #[serde(default)]
    attachments: Vec<String>,
    /// `GuestUpload` / `GuestCommit`: the page's id for a file, a chunk of
    /// it (base64) and its place, and the file's name.
    #[serde(default)]
    upload: String,
    #[serde(default)]
    seq: u64,
    #[serde(default)]
    data: String,
    /// `GuestImage`: a key from the view, and where to read from.
    #[serde(default)]
    image: String,
    #[serde(default)]
    offset: u64,
    /// `GuestRtc`: the browser's offer.
    #[serde(default)]
    sdp: String,
    /// `GuestWatch`: how many of the latest messages to show (scrolling
    /// up asks for more).
    #[serde(default)]
    limit: Option<usize>,
}

/// The engine's upload id for a guest's file: the session's and the page's
/// own id, so two guests' files never share one.
fn guest_upload_id(session: &str, upload: &str) -> Result<String, RpcError> {
    let ok = (1..=40).contains(&upload.len())
        && upload.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if !ok {
        return Err(RpcError::BadParams("bad upload id".into()));
    }
    Ok(format!("g{}-{upload}", &sha(session)[..16]))
}

#[async_trait::async_trait]
impl RpcService for GuestService {
    async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
        let p: Params = serde_json::from_value(params).map_err(|e| RpcError::BadParams(e.to_string()))?;
        let links = self.labs.guest_links();
        match method {
            "GuestJoin" => {
                let account = p.account.filter(|_| !self.direct);
                // An account's name may be longer than a typed one may.
                let name: Option<String> = account
                    .as_ref()
                    .and_then(|a| a.name.as_deref())
                    .filter(|n| !n.trim().is_empty())
                    .map(|n| n.trim().chars().take(MAX_NAME_CHARS).collect());
                let picture = account.as_ref().and_then(|a| a.picture.as_deref());
                let (session, share) =
                    links.join_as(&p.secret, name.as_deref().unwrap_or(&p.name), picture, now_ms())?;
                RpcReply::value(&json!({ "session": session, "shareId": share.id }))
            }
            "GuestSend" => {
                let request = links.submit(&p.session, &p.text, &p.attachments, now_ms())?;
                let (share, _) = links.by_session(&p.session, now_ms())?;
                let mut sent = false;
                if share.auto_send && links.take(&share.chat_id, &request.id, now_ms())?.is_some() {
                    let queued = self.rpc.handle(methods::QUEUE_MESSAGE, share.queue_params(&request)).await;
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
            "GuestWatch" => self.watch(p.session, p.limit.unwrap_or(WINDOW).clamp(1, MAX_WINDOW)).await,
            // A direct connection: the same calls over a WebRTC DataChannel,
            // past the server (`commutator_preview::guest`).
            "GuestRtc" => {
                links.by_session(&p.session, now_ms())?;
                let (sdp, channel) = commutator_preview::guest::answer(&p.sdp)
                    .await
                    .map_err(|error| failed(&format!("No direct connection: {error}")))?;
                let service: Arc<dyn RpcService> = Arc::new(Self { direct: true, ..self.clone() });
                tokio::spawn(commutator_rpc::serve_connection(service, channel.outgoing, channel.incoming));
                RpcReply::value(&json!({ "sdp": sdp }))
            }
            "GuestCancel" => RpcReply::value(&json!({ "cancelled": links.cancel(&p.session, &p.id, now_ms())? })),
            // A file the guest attaches, in chunks through the engine's own uploads.
            "GuestUpload" => {
                links.by_session(&p.session, now_ms())?;
                let upload_id = guest_upload_id(&p.session, &p.upload)?;
                self.rpc
                    .handle(methods::UPLOAD_CHUNK, json!({ "uploadId": upload_id, "seq": p.seq, "data": p.data }))
                    .await
            }
            "GuestCommit" => {
                links.by_session(&p.session, now_ms())?;
                let upload_id = guest_upload_id(&p.session, &p.upload)?;
                let name = p.name.trim();
                if name.is_empty() || name.chars().count() > 200 {
                    return Err(failed("The file needs a name of up to 200 characters."));
                }
                let reply = self
                    .rpc
                    .handle(methods::UPLOAD_COMMIT, json!({ "uploadId": upload_id, "fileName": name }))
                    .await?;
                let RpcReply::Value(reply) = reply else {
                    return Err(failed("The file didn't arrive."));
                };
                let path = reply["path"].as_str().ok_or_else(|| failed("The file didn't arrive."))?;
                links.stage(&p.session, &p.upload, GuestAttachment { name: name.to_owned(), path: path.to_owned() })?;
                RpcReply::value(&json!({ "upload": p.upload, "name": name }))
            }
            // One chunk of a picture the guest's view shows, read as this device.
            "GuestImage" => {
                let (share, _) = links.by_session(&p.session, now_ms())?;
                let path = links
                    .image_path(&share.chat_id, &p.image)
                    .ok_or_else(|| failed("That picture isn't in the chat."))?;
                self.rpc
                    .handle(methods::READ_ATTACHMENT_CHUNK, json!({ "path": path, "offset": p.offset }))
                    .await
            }
            _ => Err(failed("Not available to guests.")),
        }
    }
}

impl GuestService {
    /// The chat as the guest sees it, again on every change, until the link
    /// ends or pauses.
    async fn watch(&self, session: String, window: usize) -> Result<RpcReply, RpcError> {
        let links = self.labs.guest_links();
        let (share, _) = links.by_session(&session, now_ms())?;
        let reply = self
            .rpc
            .handle(
                methods::WATCH_DOC_MESSAGES,
                json!({ "chatId": share.chat_id, "window": { "limit": window } }),
            )
            .await?;
        let RpcReply::Stream(transcript) = reply else {
            return Err(failed("The chat isn't available."));
        };
        // The chat's own queue: what waits for the agent, the guest's
        // accepted messages too. Without one the guest just doesn't see it.
        let waiting = match self.rpc.handle(methods::WATCH_WAITING_MESSAGES, json!({ "chatId": share.chat_id })).await {
            Ok(RpcReply::Stream(waiting)) => waiting,
            _ => futures::stream::pending().boxed(),
        };
        // The chat's model ids by label, from its harness's catalog.
        let harness = self.workspace.chat(&share.chat_id).ok().flatten().and_then(|chat| chat.config).map(|c| c.harness);
        let labels: HashMap<String, String> = match harness {
            Some(harness) => match self.rpc.handle(methods::LIST_MODELS, json!({ "harness": harness })).await {
                Ok(RpcReply::Value(models)) => models
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|m| Some((m["id"].as_str()?.to_owned(), m["label"].as_str()?.to_owned())))
                    .collect(),
                _ => HashMap::new(),
            },
            None => HashMap::new(),
        };
        struct State {
            labs: Arc<Labs>,
            workspace: crate::WorkspaceHost,
            labels: HashMap<String, String>,
            /// The project's artwork, looked up once per project folder.
            icon: Option<(String, Option<String>)>,
            context: Value,
            session: String,
            transcript: futures::stream::BoxStream<'static, Value>,
            waiting: futures::stream::BoxStream<'static, Value>,
            changes: watch::Receiver<u64>,
            entries: Vec<commutator_doc::SessionMessageEntry>,
            queue: Vec<Value>,
            opened: bool,
            /// The window leaves out older messages.
            older: bool,
            sent: Sent,
        }
        let state = State {
            labs: self.labs.clone(),
            workspace: self.workspace.clone(),
            labels,
            icon: None,
            context: Value::Null,
            session,
            transcript,
            waiting,
            changes: links.subscribe(),
            entries: Vec::new(),
            queue: Vec::new(),
            opened: false,
            older: false,
            sent: Sent::default(),
        };
        let stream = futures::stream::unfold(state, |mut state| async move {
            // Wait for the opening reset, then for any change, then let a burst settle.
            loop {
                let mut changed = false;
                tokio::select! {
                    item = state.transcript.next() => {
                        let mut item = item?;
                        state.opened |= item.get("reset").is_some();
                        state.context = item["contextUsage"].clone();
                        if let Some(window) = item.as_object_mut().and_then(|object| object.remove("window")) {
                            state.older = window["start"].as_u64().is_some_and(|start| start > 0);
                        }
                        let frame: commutator_doc::transcript_delta::TranscriptFrame =
                            serde_json::from_value(item).ok()?;
                        commutator_doc::transcript_delta::apply_transcript_frame(&mut state.entries, frame).ok()?;
                    }
                    result = state.changes.changed() => {
                        result.ok()?;
                        changed = true;
                    }
                    Some(item) = state.waiting.next() => {
                        state.queue = item["items"].as_array().map(|items| items.iter().map(queued_view).collect()).unwrap_or_default();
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
                                state.context = item["contextUsage"].clone();
                                if let Some(window) = item.as_object_mut().and_then(|object| object.remove("window")) {
                                    state.older = window["start"].as_u64().is_some_and(|start| start > 0);
                                }
                                let frame = serde_json::from_value(item).ok()?;
                                commutator_doc::transcript_delta::apply_transcript_frame(&mut state.entries, frame).ok()?;
                            }
                        }
                    }
                }
                break;
            }
            let (share, guest) = state.labs.guest_links().by_session(&state.session, now_ms()).ok()?;
            let (mut view, mut images) = guest_view(&share, &guest, &state.entries, &mut state.sent);
            view["queue"] = json!(state.queue);
            view["older"] = json!(state.older);
            view["context"] = state.context.clone();
            if let Some(chat) = state.workspace.chat(&share.chat_id).ok().flatten() {
                let space = chat.space_id.as_deref().and_then(|id| state.workspace.space(id).ok().flatten());
                let harness = chat.config.as_ref().map(|c| c.harness.as_str());
                let model = chat.config.as_ref().and_then(|c| c.model.clone()).map(|id| state.labels.get(&id).cloned().unwrap_or(id));
                view["harness"] = json!(harness);
                view["project"] = json!(space.as_ref().map(|s| s.display_name()));
                // The desktop's project icon: the repo's artwork, read as one of
                // the chat's pictures, else a monogram in the folder's tone.
                if let Some(space) = &space {
                    if state.icon.as_ref().is_none_or(|(folder, _)| *folder != space.path) {
                        state.icon = Some((space.path.clone(), project_icon(Path::new(&space.path))));
                    }
                    if let Some((_, Some(icon))) = &state.icon {
                        images.insert(PROJECT_ICON.to_owned(), icon.clone());
                        view["projectIcon"] = json!(PROJECT_ICON);
                    }
                    view["projectTone"] = json!(monogram_tone(&space.path));
                }
                view["branch"] = json!(chat.branch);
                view["model"] = json!(model);
            }
            state.labs.guest_links().set_images(&share.chat_id, images);
            Some((view, state))
        });
        Ok(RpcReply::Stream(stream.boxed()))
    }
}

/// The key the guest reads the project's artwork by, among the chat's pictures.
const PROJECT_ICON: &str = "project-icon";

/// Where a repo keeps its icon, as the desktop looks (`shell/project_icon.rs`),
/// less the `.ico` files a guest can't be sent.
const ICON_PATHS: &[&str] = &[
    "public/apple-touch-icon.png",
    "apple-touch-icon.png",
    "public/favicon.svg",
    "favicon.svg",
    "public/favicon.png",
    "public/icon.png",
    "public/logo.png",
    "favicon.png",
    "app/icon.png",
    "src/app/icon.png",
    "src-tauri/icons/icon.png",
    "assets/icon.png",
    "src/assets/icon.png",
];

/// The project's artwork at its checkout's root (the folder holding `.git`).
fn project_icon(folder: &Path) -> Option<String> {
    let folder = folder.canonicalize().ok()?;
    let root = folder.ancestors().find(|path| path.join(".git").exists()).unwrap_or(&folder);
    ICON_PATHS
        .iter()
        .map(|path| root.join(path))
        .find(|path| path.is_file())
        .map(|path| path.to_string_lossy().into_owned())
}

/// The desktop monogram's palette entry: FNV-1a of the project's folder, mod 8.
fn monogram_tone(folder: &str) -> u32 {
    folder.bytes().fold(2166136261u32, |hash, byte| (hash ^ u32::from(byte)).wrapping_mul(16777619)) % 8
}

/// The share as `guest` sees it: the chat as text (tools as one-liners, no
/// reasoning), its pictures, and every guest's messages still waiting for
/// the host. Also the pictures' paths by the key the view names them with.
pub fn guest_view(
    share: &Share,
    guest: &Guest,
    entries: &[commutator_doc::SessionMessageEntry],
    sent: &mut Sent,
) -> (Value, HashMap<String, String>) {
    use commutator_doc::MessagePart;
    use std::hash::{Hash, Hasher};
    // A continuation's pictures belong to the message it continues, as its text does.
    let mut shown: HashMap<&str, Vec<Value>> = HashMap::new();
    let mut paths = HashMap::new();
    for entry in entries {
        let owner = entry
            .continuation_of
            .as_deref()
            .filter(|parent| entries.iter().any(|e| e.id == *parent))
            .unwrap_or(&entry.id);
        for part in &entry.parts {
            if let MessagePart::Image { id, path, name, .. } = part {
                let key = format!("{}/{id}", entry.id);
                shown.entry(owner).or_default().push(json!({ "key": key, "name": name }));
                paths.insert(key, path.clone());
            }
        }
    }
    let full = !sent.started;
    sent.started = true;
    let mut changed = Vec::new();
    let mut hashes = HashMap::new();
    let mut order = Vec::new();
    for m in commutator_mcp::render_entries(entries, commutator_mcp::RenderOptions::default()) {
        // A guest's own message: their name as a label, not the chip's link.
        let (guest, text) = match commutator_proto::guest_mentions::guest_mentions(&m.text).first() {
            Some(chip) if m.role == commutator_doc::MessageRole::User && chip.range.start == 0 => {
                (Some(chip.name.clone()), m.text[chip.range.end..].trim_start().to_owned())
            }
            _ => (None, m.text.clone()),
        };
        let images = shown.remove(m.id.as_str()).unwrap_or_default();
        // The picture itself is shown, not its one-liner.
        let tools: Vec<&String> = m.tools.iter().filter(|t| !t.starts_with("image: ")).collect();
        let mut message = json!({
            "id": m.id, "role": m.role, "text": text, "guest": guest,
            "tools": tools, "images": images, "status": m.status, "at": m.created_at,
        });
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        message.to_string().hash(&mut hasher);
        let hash = hasher.finish();
        // Markdown is rendered for what the page doesn't have yet.
        if full || sent.hashes.get(&m.id) != Some(&hash) {
            message["html"] = json!(message_html(&text));
            changed.push(message);
        }
        hashes.insert(m.id.clone(), hash);
        order.push(m.id);
    }
    let mut view = json!({
        "title": share.title,
        "guestName": guest.name,
        "expiresAt": guest.expires_at,
        "autoSend": share.auto_send,
        "messages": changed,
        "requests": share.requests.iter().map(|r| r.guest_view(&guest.id)).collect::<Vec<_>>(),
        "flavour": flavour_seed(&share.chat_id),
    });
    if full {
        view["reset"] = json!(true);
    } else {
        let kept = sent.order.iter().filter(|id| hashes.contains_key(*id));
        let removed: Vec<&String> = sent.order.iter().filter(|id| !hashes.contains_key(*id)).collect();
        // The page keeps its order and appends what's new to it; the order
        // itself goes along only when that isn't it.
        let expected = kept.chain(order.iter().filter(|id| !sent.hashes.contains_key(*id)));
        if !expected.eq(order.iter()) {
            view["order"] = json!(order);
        }
        view["remove"] = json!(removed);
    }
    sent.hashes = hashes;
    sent.order = order;
    (view, paths)
}

/// What a guest's page holds, so a change sends only what changed: the
/// first view is whole (`reset`), each after it the messages that are new or
/// changed, the ids that left (`remove`), and the order when it isn't the
/// page's own with the new ones at the end.
#[derive(Default)]
pub struct Sent {
    started: bool,
    hashes: HashMap<String, u64>,
    order: Vec<String>,
}

/// Which of the desktop's working words a chat starts on: its
/// `flavour_seed` (FNV-1a of the chat id) mod the 21 words, so the guest
/// page rolls through the same words at the same times without the id.
fn flavour_seed(chat_id: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in chat_id.bytes() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x1_0000_01b3);
    }
    hash % 21
}

/// One of the chat's waiting messages as its guest sees it: the text without
/// the attachment trailer (host paths) and a guest's chip as their name, and
/// how many files go with it.
fn queued_view(item: &Value) -> Value {
    let prompt = item["prompt"].as_str().unwrap_or_default();
    let (text, files) = match prompt.find("\n\nAttached images (local files") {
        Some(at) => (&prompt[..at], prompt[at..].lines().filter(|l| l.trim_start().starts_with("- ")).count()),
        None => (prompt, 0),
    };
    let (guest, text) = match commutator_proto::guest_mentions::guest_mentions(text).first() {
        Some(chip) if chip.range.start == 0 => (Some(chip.name.clone()), text[chip.range.end..].trim_start()),
        _ => (None, text),
    };
    let text = commutator_proto::attachment_mentions::attachment_mention_prompt(text);
    json!({ "id": item["id"], "text": text.trim(), "guest": guest, "files": files })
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

    fn said(id: &str, text: &str) -> commutator_doc::SessionMessageEntry {
        commutator_doc::SessionMessageEntry {
            id: id.into(),
            role: commutator_doc::MessageRole::Assistant,
            parts: vec![commutator_doc::MessagePart::Text { id: "t0".into(), text: text.into() }],
            created_at: 0,
            device_id: "dev".into(),
            status: None,
            continuation_of: None,
            duration_ms: None,
        }
    }

    #[test]
    fn a_projects_icon_is_found_from_its_repos_root() {
        let repo = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(repo.path().join(".git")).unwrap();
        std::fs::create_dir_all(repo.path().join("app/sub")).unwrap();
        assert_eq!(super::project_icon(&repo.path().join("app/sub")), None);
        std::fs::create_dir_all(repo.path().join("public")).unwrap();
        std::fs::write(repo.path().join("public/favicon.svg"), "<svg/>").unwrap();
        let found = super::project_icon(&repo.path().join("app/sub")).unwrap();
        assert!(found.ends_with("public/favicon.svg"), "{found}");
    }

    #[test]
    fn a_change_sends_only_the_messages_it_changed() {
        let dir = tempfile::tempdir().unwrap();
        let links = GuestLinks::open(dir.path());
        let (share, guest, _) = links.create("chat-1", "Fix the build", 1_000).unwrap();
        let ids = |view: &Value| -> Vec<String> {
            view["messages"].as_array().unwrap().iter().map(|m| m["id"].as_str().unwrap().to_owned()).collect()
        };
        let mut sent = Sent::default();
        let (first, _) = guest_view(&share, &guest, &[said("a", "one"), said("b", "two")], &mut sent);
        assert_eq!(first["reset"], json!(true));
        assert_eq!(ids(&first), ["a", "b"]);
        assert!(first["messages"][0]["html"].as_str().unwrap().contains("one"));

        let (same, _) = guest_view(&share, &guest, &[said("a", "one"), said("b", "two")], &mut sent);
        assert_eq!(same.get("reset"), None);
        assert!(ids(&same).is_empty(), "{same}");

        // The reply streams on, a new message comes, the oldest leaves the window.
        let (next, _) = guest_view(&share, &guest, &[said("b", "two, three"), said("c", "four")], &mut sent);
        assert_eq!(ids(&next), ["b", "c"]);
        assert_eq!(next["remove"], json!(["a"]));
        assert_eq!(next.get("order"), None, "the page's own order, the new one appended");

        let (moved, _) = guest_view(&share, &guest, &[said("c", "four"), said("b", "two, three")], &mut sent);
        assert!(ids(&moved).is_empty());
        assert_eq!(moved["order"], json!(["c", "b"]));
    }

    #[test]
    fn joined_lists_those_who_opened_their_link() {
        let dir = tempfile::tempdir().unwrap();
        let links = GuestLinks::open(dir.path());
        let (_, ann, ann_link) = links.create("chat-1", "Fix the build", 1_000).unwrap();
        let (_, _, bob_link) = links.create("chat-1", "Fix the build", 1_000).unwrap();
        links.create("chat-1", "Fix the build", 1_000).unwrap();
        assert!(links.joined(1_001).is_empty(), "links alone are no one");

        links.join_as(&bob_link, "Bob", Some("https://example.test/bob.png"), 1_002).unwrap();
        links.join(&ann_link, "Ann", 1_003).unwrap();
        let bob = ("Bob".to_owned(), Some("https://example.test/bob.png".to_owned()));
        assert_eq!(links.joined(1_004)["chat-1"], [("Ann".to_owned(), None), bob.clone()]);

        links.remove_guest("chat-1", &ann.id, 1_005).unwrap();
        assert_eq!(links.joined(1_006)["chat-1"], [bob]);
        assert!(links.joined(1_000 + TTL_MS).is_empty(), "their links ended");
    }

    #[test]
    fn a_link_is_one_browsers_and_holds_requests_until_taken() {
        let dir = tempfile::tempdir().unwrap();
        let links = GuestLinks::open(dir.path());
        assert_eq!(links.url("s"), None, "no room hosted yet, no link");
        links.set_server("https://example.test/", "laptop");
        let (_, guest, secret) = links.create("chat-1", "Fix the build", 1_000).unwrap();
        assert_eq!(links.url(&secret).unwrap(), format!("https://example.test/g/laptop#{secret}"));
        assert!(links.join("wrong", "Ann", 1_001).is_err());
        assert!(links.join(&secret, "  ", 1_001).is_err());
        let (session, joined) = links.join(&secret, "Ann", 1_001).unwrap();
        assert_eq!(joined.guests[0].name.as_deref(), Some("Ann"));
        // One browser: the link is spent.
        assert!(links.join(&secret, "Bob", 1_002).is_err());

        let request = links.submit(&session, " please run the tests ", &[], 1_003).unwrap();
        assert_eq!((request.text.as_str(), request.name.as_str()), ("please run the tests", "Ann"));
        assert!(links.submit("not-a-session", "hi", &[], 1_003).is_err());
        assert!(links.submit(&session, "", &[], 1_003).is_err());
        assert!(links.submit(&session, &"x".repeat(MAX_TEXT + 1), &[], 1_003).is_err());

        // Survives a restart, secrets not stored in the clear.
        let saved = std::fs::read_to_string(dir.path().join("guest-links.json")).unwrap();
        assert!(!saved.contains(&secret) && !saved.contains(&session));
        let reopened = GuestLinks::open(dir.path());
        assert_eq!(reopened.by_session(&session, 1_004).unwrap().0.requests.len(), 1);

        assert_eq!(links.take("chat-1", &request.id, 1_005).unwrap(), Some(request.clone()));
        assert_eq!(links.take("chat-1", &request.id, 1_005).unwrap(), None);

        // Auto-send hands back what waited and is kept; the agent sees who asked.
        let waiting = links.submit(&session, "and the Linux job", &[], 1_006).unwrap();
        let (share_now, drained) = links.set_auto_send("chat-1", true, 1_007).unwrap();
        assert_eq!(drained, vec![waiting.clone()]);
        assert!(share_now.auto_send && share_now.requests.is_empty());
        assert_eq!(
            commutator_proto::guest_mentions::guest_mention_prompt(
                share_now.queue_params(&waiting)["text"].as_str().unwrap()
            ),
            "Ann (guest): and the Linux job"
        );
        assert!(GuestLinks::open(dir.path()).for_chat("chat-1", 1_008).unwrap().auto_send);
        assert!(links.set_auto_send("no-such-chat", true, 1_008).is_err());

        // Expiry ends the link and its share; Stop ends every link.
        assert!(links.by_session(&session, guest.expires_at).is_err());
        let (_, _, secret2) = links.create("chat-1", "Fix the build", guest.expires_at + 1).unwrap();
        assert_eq!(links.for_chat("chat-1", guest.expires_at + 1).unwrap().guests.len(), 1);
        let (session2, _) = links.join(&secret2, "Ann", guest.expires_at + 2).unwrap();
        assert!(links.stop("chat-1", guest.expires_at + 3).unwrap());
        assert!(links.by_session(&session2, guest.expires_at + 4).is_err());
    }

    #[test]
    fn each_guest_has_a_link_of_their_own() {
        let dir = tempfile::tempdir().unwrap();
        let links = GuestLinks::open(dir.path());
        let (_, ann, ann_secret) = links.create("chat-1", "Fix the build", 1_000).unwrap();
        let (share, bob, bob_secret) = links.create("chat-1", "Fix the build", 2_000).unwrap();
        assert_eq!(share.guests.len(), 2, "a second invite joins the first, not replaces it");
        let (ann_session, _) = links.join(&ann_secret, "Ann", 2_001).unwrap();
        let (bob_session, _) = links.join(&bob_secret, "Bob", 2_002).unwrap();

        let from_ann = links.submit(&ann_session, "run the tests", &[], 2_003).unwrap();
        let from_bob = links.submit(&bob_session, "and lint", &[], 2_004).unwrap();
        assert_eq!((from_ann.name.as_str(), from_bob.name.as_str()), ("Ann", "Bob"));
        let (share, bob_now) = links.by_session(&bob_session, 2_005).unwrap();
        assert!(share.queue_params(&from_bob)["text"].as_str().unwrap().starts_with("[Bob]"));
        // Each sees their own name and everyone's waiting messages, theirs marked.
        let (view, _) = guest_view(&share, &bob_now, &[], &mut Sent::default());
        assert_eq!(view["guestName"], json!("Bob"));
        let requests = view["requests"].as_array().unwrap();
        assert_eq!(requests.len(), 2);
        assert_eq!((&requests[0]["name"], &requests[0]["mine"]), (&json!("Ann"), &json!(false)));
        assert_eq!((&requests[1]["text"], &requests[1]["mine"]), (&json!("and lint"), &json!(true)));
        // Nor can they take back someone else's.
        assert!(!links.cancel(&bob_session, &from_ann.id, 2_006).unwrap());

        let owner = share.owner_view();
        assert_eq!(owner["guestName"], json!("Ann, Bob"));
        assert_eq!(owner["guests"][1]["id"], json!(bob.id));
        assert_eq!(owner["expiresAt"], json!(bob.expires_at));

        // Removing one leaves the other, and what they wrote waits on.
        assert!(links.remove_guest("chat-1", &ann.id, 2_007).unwrap());
        assert!(links.by_session(&ann_session, 2_008).is_err());
        let (share, _) = links.by_session(&bob_session, 2_008).unwrap();
        assert_eq!(share.requests.len(), 2);
        // Ann's link ran out with her first day; Bob's goes on.
        assert!(links.remove_guest("chat-1", &bob.id, 2_009).unwrap());
        assert!(links.for_chat("chat-1", 2_010).is_none(), "the share ends with its last guest");

        for _ in 0..MAX_GUESTS {
            links.create("chat-2", "t", 3_000).unwrap();
        }
        assert!(links.create("chat-2", "t", 3_000).is_err());
    }

    #[test]
    fn a_share_saved_with_one_guest_loads_as_a_list() {
        let dir = tempfile::tempdir().unwrap();
        let secret = "s3cret";
        let old = json!([{
            "id": "s", "chatId": "c", "title": "t", "secretSha": sha(secret), "sessionSha": null,
            "guestName": null, "expiresAt": 9_000,
            "requests": [{ "id": "r", "text": "hi", "at": 1 }],
        }]);
        std::fs::write(dir.path().join("guest-links.json"), old.to_string()).unwrap();
        let links = GuestLinks::open(dir.path());
        let (session, share) = links.join(secret, "Ann", 1_000).unwrap();
        assert_eq!(share.expires_at(), 9_000);
        assert!(!share.auto_send);
        // Its waiting message is the one guest's: theirs to see and take back.
        assert!(links.cancel(&session, "r", 1_001).unwrap());
        let saved = std::fs::read_to_string(dir.path().join("guest-links.json")).unwrap();
        assert!(saved.contains(r#""guests""#), "{saved}");
    }

    #[test]
    fn a_queued_message_shows_its_guest_and_never_a_host_path() {
        let prompt = format!(
            "{} look\n\nAttached images (local files — open them to view):\n- /Users/host/secret/a.png\n- /Users/host/b.zip",
            commutator_proto::guest_mentions::guest_message("Ann", None, "").trim_end()
        );
        let view = queued_view(&json!({ "id": "c1", "prompt": prompt }));
        assert_eq!(view, json!({ "id": "c1", "text": "look", "guest": "Ann", "files": 2 }));
    }

    #[test]
    fn a_guest_attaches_only_its_own_uploads_and_never_sees_a_path() {
        let dir = tempfile::tempdir().unwrap();
        let links = GuestLinks::open(dir.path());
        let (_, _, secret) = links.create("chat-1", "Fix the build", 1_000).unwrap();
        let (session, _) = links.join(&secret, "Ann", 1_001).unwrap();
        let file = |name: &str| GuestAttachment { name: name.into(), path: format!("/host/uploads/{name}") };
        links.stage(&session, "up1", file("shot.png")).unwrap();
        // Text can be empty when files go along; an id it never uploaded can't.
        assert!(links.submit(&session, "", &["nope".into()], 1_002).is_err());
        let request = links.submit(&session, "", &["up1".into()], 1_002).unwrap();
        assert_eq!(request.attachments, vec![file("shot.png")]);
        assert!(links.submit(&session, "again", &["up1".into()], 1_003).is_err(), "sent once");

        let (share, guest) = links.by_session(&session, 1_004).unwrap();
        let queued = share.queue_params(&request);
        assert_eq!(queued["attachments"], json!(["/host/uploads/shot.png"]));
        assert!(queued["text"].as_str().unwrap().starts_with("[Ann](commutator-guest:guest)"));
        let (view, _) = guest_view(&share, &guest, &[], &mut Sent::default());
        assert_eq!(view["requests"][0]["attachments"], json!(["shot.png"]));
        assert!(!view.to_string().contains("/host/"), "{view}");

        assert!(links.cancel(&session, &request.id, 1_005).unwrap());
        assert!(links.by_session(&session, 1_005).unwrap().0.requests.is_empty());
        assert!(guest_upload_id(&session, "../x").is_err());
        assert!(guest_upload_id(&session, "up1").unwrap().len() <= 64);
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
