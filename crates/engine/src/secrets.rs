//! Secret requests, on the chat's host: an agent asks the person for a
//! credential (`request_secret`), the person answers from any device with
//! the values sealed to a one-time key this host made for the request, and
//! the host opens them into owner-only files the agent's commands read.
//!
//! Kept in memory: the request, its key, its status and the paths. Only the
//! files touch disk, under `<data>/secrets/<chat>` (dirs `0700`, files
//! `0600`). A chat's folder goes when its turn ends and when it's archived;
//! what a crash left behind is swept a day after it was written. Nothing
//! here logs a value, a file's contents or an envelope.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use commutator_proto::{AgentEvent, SealedSecret, SecretField, SecretStatus};
use commutator_rpc::secret_box::{self, HostKey};
use serde::Serialize;

/// What an agent asks for.
pub struct SecretAsk {
    pub label: String,
    pub reason: String,
    pub url: Option<String>,
    /// Empty: one secret field named `value`, labeled with `label`.
    pub fields: Vec<SecretField>,
    pub timeout: Duration,
}

/// Where a request stands, as its agent reads it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretReport {
    pub status: SecretStatus,
    /// Secret field name → the file holding its value (`saved` only).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub files: BTreeMap<String, String>,
    /// The `secret = false` fields' values (`saved` only).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub values: BTreeMap<String, String>,
    /// This read is the first to see it `timedOut` (the chat is told once).
    #[serde(skip)]
    pub newly_timed_out: bool,
}

/// Never carries a value, an envelope or a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SecretError {
    #[error("No such secret request")]
    Unknown,
    #[error("That secret request is no longer pending")]
    NotPending(SecretStatus),
    #[error("{0}")]
    Invalid(&'static str),
    #[error("Secret requests aren't available on this device")]
    Unavailable,
    #[error("Couldn't set up the secret request on this device")]
    Io,
}

const MAX_FIELDS: usize = 8;
const MAX_LABEL_CHARS: usize = 80;
const MAX_REASON_CHARS: usize = 500;
const MAX_NAME_CHARS: usize = 40;
/// A settled request is forgotten this long after it settled.
const FORGET_AFTER: Duration = Duration::from_secs(30 * 60);
/// A secret file is deleted this long after it was written.
const FILE_LIFETIME: Duration = Duration::from_secs(24 * 60 * 60);
const SWEEP_EVERY: Duration = Duration::from_secs(60 * 60);

struct Request {
    chat_id: String,
    fields: Vec<SecretField>,
    /// Spent by the first answer, dropped when the request settles.
    key: Option<HostKey>,
    deadline: Instant,
    status: SecretStatus,
    settled_at: Option<Instant>,
    files: BTreeMap<String, String>,
    values: BTreeMap<String, String>,
    /// A read already reported it `TimedOut`.
    timeout_reported: bool,
}

impl Request {
    /// The deadline is the engine's: a pending request past it is timed out.
    fn expire(&mut self, now: Instant) {
        if self.status == SecretStatus::Pending && now >= self.deadline {
            self.settle(SecretStatus::TimedOut, now);
        }
    }

    fn settle(&mut self, status: SecretStatus, now: Instant) {
        self.status = status;
        self.settled_at = Some(now);
        self.key = None;
    }
}

/// The secret requests this device's chats have open, and the folder their
/// answers are written to. Cheap to clone: clones share one store.
#[derive(Clone)]
pub struct SecretRequests {
    requests: Arc<Mutex<HashMap<String, Request>>>,
    /// `None`: this device takes no requests ([`Self::disabled`]).
    dir: Option<PathBuf>,
    sweep_task: Arc<Mutex<Option<tokio::task::AbortHandle>>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl SecretRequests {
    /// Requests whose answers are written under `dir` (created owner-only
    /// with the first request).
    pub fn new(dir: PathBuf) -> Self {
        Self {
            requests: Arc::default(),
            dir: Some(dir),
            sweep_task: Arc::default(),
        }
    }

    /// Refuses every request.
    pub fn disabled() -> Self {
        Self {
            requests: Arc::default(),
            dir: None,
            sweep_task: Arc::default(),
        }
    }

    /// Open a request for `chat_id`: the event that shows it in the chat,
    /// carrying the one-time key the answer is sealed to.
    pub fn start(&self, chat_id: &str, ask: SecretAsk) -> Result<AgentEvent, SecretError> {
        let dir = self.dir.as_deref().ok_or(SecretError::Unavailable)?;
        let SecretAsk {
            label,
            reason,
            url,
            mut fields,
            timeout,
        } = ask;
        let label = label.trim().to_owned();
        let reason = reason.trim().to_owned();
        if label.is_empty() || label.chars().count() > MAX_LABEL_CHARS {
            return Err(SecretError::Invalid("label must be 1 to 80 characters"));
        }
        if reason.is_empty() || reason.chars().count() > MAX_REASON_CHARS {
            return Err(SecretError::Invalid("reason must be 1 to 500 characters"));
        }
        if url
            .as_deref()
            .is_some_and(|url| url.strip_prefix("https://").is_none_or(str::is_empty))
        {
            return Err(SecretError::Invalid("url must be an https:// link"));
        }
        if fields.is_empty() {
            fields.push(SecretField {
                name: "value".into(),
                label: label.clone(),
                secret: true,
            });
        }
        if fields.len() > MAX_FIELDS {
            return Err(SecretError::Invalid("a request takes 1 to 8 fields"));
        }
        for field in &mut fields {
            field.label = field.label.trim().to_owned();
            if field.label.is_empty() || field.label.chars().count() > MAX_LABEL_CHARS {
                return Err(SecretError::Invalid("field labels must be 1 to 80 characters"));
            }
        }
        let valid_name = |name: &str| {
            (1..=MAX_NAME_CHARS).contains(&name.len())
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        };
        if !fields.iter().all(|f| valid_name(&f.name)) {
            return Err(SecretError::Invalid(
                "field names are 1 to 40 of A-Z, a-z, 0-9, _ and -",
            ));
        }
        let mut names: Vec<&str> = fields.iter().map(|f| f.name.as_str()).collect();
        names.sort_unstable();
        names.dedup();
        if names.len() != fields.len() {
            return Err(SecretError::Invalid("field names must be unique"));
        }
        // Before the person is asked: an answer must have somewhere to go.
        private_dir(dir).map_err(|err| {
            tracing::warn!(error = %err, "secrets: couldn't make the secrets folder");
            SecretError::Io
        })?;
        let key = HostKey::new().map_err(|_| SecretError::Io)?;
        let request_id = crate::new_id();
        let host_key = key.public().to_owned();
        let now = Instant::now();
        let mut requests = lock(&self.requests);
        forget_settled(&mut requests, now);
        requests.insert(
            request_id.clone(),
            Request {
                chat_id: chat_id.to_owned(),
                fields: fields.clone(),
                key: Some(key),
                deadline: now + timeout,
                status: SecretStatus::Pending,
                settled_at: None,
                files: BTreeMap::new(),
                values: BTreeMap::new(),
                timeout_reported: false,
            },
        );
        Ok(AgentEvent::SecretRequested {
            request_id,
            label,
            reason,
            url,
            fields,
            host_key,
        })
    }

    /// The person's answer: `None` declines. One answer per request; an
    /// envelope that doesn't open (or names fields the request didn't ask
    /// for) is final, `Failed`, as the key is spent.
    pub fn answer(
        &self,
        chat_id: &str,
        request_id: &str,
        sealed: Option<&SealedSecret>,
    ) -> Result<SecretStatus, SecretError> {
        let now = Instant::now();
        let mut requests = lock(&self.requests);
        forget_settled(&mut requests, now);
        let request = requests
            .get_mut(request_id)
            .filter(|r| r.chat_id == chat_id)
            .ok_or(SecretError::Unknown)?;
        request.expire(now);
        if request.status != SecretStatus::Pending {
            return Err(SecretError::NotPending(request.status));
        }
        let Some(sealed) = sealed else {
            request.settle(SecretStatus::Declined, now);
            return Ok(SecretStatus::Declined);
        };
        let key = request.key.take().ok_or(SecretError::Unknown)?;
        let opened = secret_box::open(key, chat_id, request_id, sealed)
            .ok()
            .filter(|values| {
                values.len() == request.fields.len()
                    && request.fields.iter().all(|f| values.contains_key(&f.name))
            });
        let Some(mut values) = opened else {
            tracing::info!(chat = %chat_id, "secrets: an answer didn't open");
            request.settle(SecretStatus::Failed, now);
            return Ok(SecretStatus::Failed);
        };
        let dir = self.dir.as_deref().ok_or(SecretError::Unavailable)?;
        let mut files = BTreeMap::new();
        for field in request.fields.iter().filter(|f| f.secret) {
            let value = values.remove(&field.name).unwrap_or_default();
            match write_secret(&chat_dir(dir, chat_id), &value) {
                Ok(path) => {
                    files.insert(field.name.clone(), path.to_string_lossy().into_owned());
                }
                Err(err) => {
                    tracing::warn!(chat = %chat_id, error = %err, "secrets: couldn't write an answer");
                    for path in files.values() {
                        let _ = std::fs::remove_file(path);
                    }
                    request.settle(SecretStatus::Failed, now);
                    return Ok(SecretStatus::Failed);
                }
            }
        }
        request.files = files;
        request.values = values;
        request.settle(SecretStatus::Saved, now);
        Ok(SecretStatus::Saved)
    }

    /// How the request stands; a pending one past its deadline is timed out.
    pub fn get(&self, chat_id: &str, request_id: &str) -> Result<SecretReport, SecretError> {
        let now = Instant::now();
        let mut requests = lock(&self.requests);
        forget_settled(&mut requests, now);
        let request = requests
            .get_mut(request_id)
            .filter(|r| r.chat_id == chat_id)
            .ok_or(SecretError::Unknown)?;
        request.expire(now);
        let timed_out = request.status == SecretStatus::TimedOut;
        let newly_timed_out = timed_out && !request.timeout_reported;
        request.timeout_reported |= timed_out;
        Ok(SecretReport {
            status: request.status,
            files: request.files.clone(),
            values: request.values.clone(),
            newly_timed_out,
        })
    }

    /// Only the request's status (`None`: unknown, or forgotten).
    pub fn status(&self, chat_id: &str, request_id: &str) -> Option<SecretStatus> {
        let now = Instant::now();
        let mut requests = lock(&self.requests);
        let request = requests
            .get_mut(request_id)
            .filter(|r| r.chat_id == chat_id)?;
        request.expire(now);
        Some(request.status)
    }

    /// Cancel the chat's pending requests (its turn ended): the ids cancelled.
    pub fn cancel_chat(&self, chat_id: &str) -> Vec<String> {
        let now = Instant::now();
        let mut requests = lock(&self.requests);
        let mut cancelled: Vec<String> = requests
            .iter_mut()
            .filter(|(_, r)| r.chat_id == chat_id && r.status == SecretStatus::Pending)
            .map(|(id, r)| {
                r.settle(SecretStatus::Cancelled, now);
                id.clone()
            })
            .collect();
        cancelled.sort_unstable();
        cancelled
    }

    /// Delete the chat's secret files: its turn ended, or it was archived.
    pub fn drop_chat_files(&self, chat_id: &str) {
        let Some(dir) = self.dir.as_deref() else {
            return;
        };
        for request in lock(&self.requests).values_mut() {
            if request.chat_id == chat_id {
                request.files.clear();
            }
        }
        match std::fs::remove_dir_all(chat_dir(dir, chat_id)) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                tracing::warn!(chat = %chat_id, error = %err, "secrets: couldn't delete a chat's files");
            }
        }
    }

    /// Delete the files written at least `older_than` ago: how many.
    pub fn sweep(&self, older_than: Duration) -> std::io::Result<usize> {
        match self.dir.as_deref() {
            Some(dir) => sweep_dir(dir, older_than),
            None => Ok(0),
        }
    }

    /// Sweep files a day old now, then hourly, and delete an archived
    /// chat's files as `chats` show it archived, until [`Self::stop_sweep`]
    /// (or another `spawn_sweep`, which replaces it).
    pub fn spawn_sweep(
        &self,
        mut chats: tokio::sync::watch::Receiver<Vec<commutator_proto::Chat>>,
    ) {
        let Some(dir) = self.dir.clone() else {
            return;
        };
        let store = self.clone();
        let task = tokio::spawn(async move {
            let mut archived = HashSet::<String>::new();
            let mut chats_open = true;
            let mut next_sweep = tokio::time::Instant::now();
            loop {
                if tokio::time::Instant::now() >= next_sweep {
                    let swept = dir.clone();
                    match tokio::task::spawn_blocking(move || sweep_dir(&swept, FILE_LIFETIME))
                        .await
                    {
                        Ok(Ok(0)) => {}
                        Ok(Ok(removed)) => tracing::info!(removed, "secrets: swept old files"),
                        Ok(Err(err)) => tracing::warn!(error = %err, "secrets: sweep failed"),
                        Err(_) => {}
                    }
                    next_sweep = tokio::time::Instant::now() + SWEEP_EVERY;
                }
                let now_archived: HashSet<String> = chats
                    .borrow_and_update()
                    .iter()
                    .filter(|chat| chat.archived)
                    .map(|chat| chat.id.clone())
                    .collect();
                for id in now_archived.difference(&archived) {
                    store.drop_chat_files(id);
                }
                archived = now_archived;
                tokio::select! {
                    changed = chats.changed(), if chats_open => chats_open = changed.is_ok(),
                    () = tokio::time::sleep_until(next_sweep) => {}
                }
            }
        });
        if let Some(old) = lock(&self.sweep_task).replace(task.abort_handle()) {
            old.abort();
        }
    }

    pub fn stop_sweep(&self) {
        if let Some(task) = lock(&self.sweep_task).take() {
            task.abort();
        }
    }
}

/// The folder `chat_id`'s files go in: named by a hash, so any id is safe.
fn chat_dir(dir: &Path, chat_id: &str) -> PathBuf {
    let digest = ring::digest::digest(&ring::digest::SHA256, chat_id.as_bytes());
    let name: String = digest.as_ref()[..16]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    dir.join(name)
}

/// Delete the files in `dir` and its chats' folders written at least
/// `older_than` ago: how many. A chat's folder left empty goes too.
fn sweep_dir(dir: &Path, older_than: Duration) -> std::io::Result<usize> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(err) => return Err(err),
    };
    let now = SystemTime::now();
    let mut removed = 0;
    for entry in entries.flatten() {
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let age = |meta: &std::fs::Metadata| {
            meta.modified()
                .ok()
                .and_then(|written| now.duration_since(written).ok())
                .unwrap_or(Duration::ZERO)
        };
        if meta.is_dir() {
            removed += sweep_dir(&entry.path(), older_than)?;
            // Only an old one: a new chat's folder may be about to get a file.
            if std::fs::metadata(entry.path()).is_ok_and(|m| age(&m) >= older_than) {
                let _ = std::fs::remove_dir(entry.path()); // fails unless empty
            }
            continue;
        }
        if meta.is_file() && age(&meta) >= older_than && std::fs::remove_file(entry.path()).is_ok()
        {
            removed += 1;
        }
    }
    Ok(removed)
}

/// Time out what's past its deadline (its key dropped), and forget what
/// settled long enough ago.
fn forget_settled(requests: &mut HashMap<String, Request>, now: Instant) {
    requests.retain(|_, r| {
        r.expire(now);
        r.settled_at
            .is_none_or(|at| now.duration_since(at) < FORGET_AFTER)
    });
}

/// `dir` created (parents as needed) and itself made owner-only.
fn private_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        if let Some(parent) = dir.parent() {
            std::fs::create_dir_all(parent)?;
        }
        match std::fs::DirBuilder::new().mode(0o700).create(dir) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists && dir.is_dir() => {}
            Err(err) => return Err(err),
        }
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(dir)
    }
}

/// 16 random bytes, hex.
fn random_name() -> std::io::Result<String> {
    use ring::rand::SecureRandom;
    let mut bytes = [0u8; 16];
    ring::rand::SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| std::io::Error::other("no randomness"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// `value` in a new owner-only file under `dir`: written exclusively to a
/// temporary name, then renamed into place.
fn write_secret(dir: &Path, value: &str) -> std::io::Result<PathBuf> {
    private_dir(dir)?;
    let name = random_name()?;
    let tmp = dir.join(format!(".{name}.tmp"));
    let path = dir.join(name);
    let written = write_exclusive(&tmp, value).and_then(|()| std::fs::rename(&tmp, &path));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written.map(|()| path)
}

/// Create `path` (which must not exist) owner-only and durably write `value`.
fn write_exclusive(path: &Path, value: &str) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    #[cfg(unix)]
    {
        // umask can only clear bits, but be explicit about the contract.
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    file.write_all(value.as_bytes())?;
    file.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;
    use commutator_rpc::secret_box::seal;

    fn field(name: &str, secret: bool) -> SecretField {
        SecretField {
            name: name.into(),
            label: name.into(),
            secret,
        }
    }

    fn ask(fields: Vec<SecretField>) -> SecretAsk {
        SecretAsk {
            label: "GitHub token".into(),
            reason: "to push the branch".into(),
            url: Some("https://github.com/settings/tokens".into()),
            fields,
            timeout: Duration::from_secs(600),
        }
    }

    /// A started request's id and host key.
    fn started(store: &SecretRequests, chat: &str, ask: SecretAsk) -> (String, String) {
        match store.start(chat, ask).unwrap() {
            AgentEvent::SecretRequested {
                request_id,
                host_key,
                ..
            } => (request_id, host_key),
            other => panic!("not a request: {other:?}"),
        }
    }

    fn sealed(host_key: &str, chat: &str, id: &str, values: &[(&str, &str)]) -> SealedSecret {
        let values = values
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        seal(host_key, chat, id, &values).unwrap()
    }

    fn dir_entries(dir: &std::path::Path) -> usize {
        std::fs::read_dir(dir).map_or(0, |entries| entries.count())
    }

    #[test]
    fn saved_values_land_in_owner_only_files() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("secrets");
        let store = SecretRequests::new(dir.clone());
        let event = store
            .start("c1", ask(vec![field("token", true), field("user", false)]))
            .unwrap();
        let AgentEvent::SecretRequested {
            request_id: id,
            host_key,
            ..
        } = &event
        else {
            panic!("not a request");
        };
        let envelope = sealed(host_key, "c1", id, &[("token", "hunter2"), ("user", "me")]);
        assert_eq!(
            store.answer("c1", id, Some(&envelope)),
            Ok(SecretStatus::Saved)
        );

        let report = store.get("c1", id).unwrap();
        assert_eq!(report.status, SecretStatus::Saved);
        assert_eq!(report.files.len(), 1);
        let file = std::path::Path::new(&report.files["token"]);
        assert_eq!(std::fs::read_to_string(file).unwrap(), "hunter2");
        assert!(file.starts_with(&dir));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode =
                |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(file), 0o600);
            assert_eq!(mode(&dir), 0o700);
        }
        assert_eq!(
            report.values,
            BTreeMap::from([("user".to_string(), "me".to_string())])
        );
        // What the chat and the agent see carries no value.
        let event_json = serde_json::to_string(&event).unwrap();
        assert!(!event_json.contains("hunter2"), "{event_json}");
        let report_json = serde_json::to_string(&report).unwrap();
        assert!(!report_json.contains("hunter2"), "{report_json}");
    }

    #[test]
    fn declined_writes_nothing() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("secrets");
        let store = SecretRequests::new(dir.clone());
        let (id, _) = started(&store, "c1", ask(Vec::new()));
        assert_eq!(store.answer("c1", &id, None), Ok(SecretStatus::Declined));
        let report = store.get("c1", &id).unwrap();
        assert_eq!(report.status, SecretStatus::Declined);
        assert!(report.files.is_empty() && report.values.is_empty());
        assert_eq!(dir_entries(&dir), 0);
    }

    #[test]
    fn a_second_answer_is_refused() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("secrets");
        let store = SecretRequests::new(dir.clone());
        let (id, key) = started(&store, "c1", ask(Vec::new()));
        let envelope = sealed(&key, "c1", &id, &[("value", "hunter2")]);
        assert_eq!(
            store.answer("c1", &id, Some(&envelope)),
            Ok(SecretStatus::Saved)
        );
        // The same envelope again, or a decline: the first answer stands.
        assert_eq!(
            store.answer("c1", &id, Some(&envelope)),
            Err(SecretError::NotPending(SecretStatus::Saved))
        );
        assert_eq!(
            store.answer("c1", &id, None),
            Err(SecretError::NotPending(SecretStatus::Saved))
        );
        assert_eq!(dir_entries(&dir), 1);
        // Another chat can't reach it at all.
        assert_eq!(store.answer("c2", &id, None), Err(SecretError::Unknown));
        assert_eq!(store.get("c2", &id), Err(SecretError::Unknown));
    }

    #[test]
    fn garbled_envelope_fails_and_writes_nothing() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("secrets");
        let store = SecretRequests::new(dir.clone());
        let (id, key) = started(&store, "c1", ask(Vec::new()));
        let mut envelope = sealed(&key, "c1", &id, &[("value", "hunter2")]);
        let first = if envelope.ciphertext.starts_with('A') {
            'B'
        } else {
            'A'
        };
        envelope.ciphertext = format!("{first}{}", &envelope.ciphertext[1..]);
        assert_eq!(
            store.answer("c1", &id, Some(&envelope)),
            Ok(SecretStatus::Failed)
        );
        assert_eq!(store.get("c1", &id).unwrap().status, SecretStatus::Failed);
        assert_eq!(dir_entries(&dir), 0);
        // Replayed: refused, and the refusal quotes nothing it was sent.
        let err = store.answer("c1", &id, Some(&envelope)).unwrap_err();
        assert_eq!(err, SecretError::NotPending(SecretStatus::Failed));
        for shown in [format!("{err:?}"), err.to_string()] {
            for part in [&envelope.ciphertext, &envelope.nonce, &envelope.client_key] {
                assert!(!shown.contains(part.as_str()), "{shown}");
            }
        }
    }

    #[test]
    fn an_answer_with_fields_it_was_not_asked_for_fails() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("secrets");
        let store = SecretRequests::new(dir.clone());
        let (id, key) = started(&store, "c1", ask(Vec::new()));
        let envelope = sealed(&key, "c1", &id, &[("value", "a"), ("extra", "b")]);
        assert_eq!(
            store.answer("c1", &id, Some(&envelope)),
            Ok(SecretStatus::Failed)
        );
        assert_eq!(dir_entries(&dir), 0);
    }

    #[test]
    fn past_the_deadline_is_timed_out() {
        let temp = tempfile::tempdir().unwrap();
        let store = SecretRequests::new(temp.path().join("secrets"));
        let mut quick = ask(Vec::new());
        quick.timeout = Duration::ZERO;
        let (id, key) = started(&store, "c1", quick);
        assert_eq!(store.get("c1", &id).unwrap().status, SecretStatus::TimedOut);
        let envelope = sealed(&key, "c1", &id, &[("value", "hunter2")]);
        assert_eq!(
            store.answer("c1", &id, Some(&envelope)),
            Err(SecretError::NotPending(SecretStatus::TimedOut))
        );
    }

    /// The agent's poll is told once that its request timed out, so the
    /// chat hears it once.
    #[test]
    fn a_timeout_is_reported_once() {
        let temp = tempfile::tempdir().unwrap();
        let store = SecretRequests::new(temp.path().join("secrets"));
        let mut quick = ask(Vec::new());
        quick.timeout = Duration::ZERO;
        let (id, _) = started(&store, "c1", quick);
        let first = store.get("c1", &id).unwrap();
        assert_eq!(first.status, SecretStatus::TimedOut);
        assert!(first.newly_timed_out);
        let again = store.get("c1", &id).unwrap();
        assert_eq!(again.status, SecretStatus::TimedOut);
        assert!(!again.newly_timed_out);
        // Timed out by another call first (an answer too late): still told once.
        let mut quick = ask(Vec::new());
        quick.timeout = Duration::ZERO;
        let (late, _) = started(&store, "c1", quick);
        assert_eq!(
            store.answer("c1", &late, None),
            Err(SecretError::NotPending(SecretStatus::TimedOut))
        );
        assert!(store.get("c1", &late).unwrap().newly_timed_out);
        assert!(!store.get("c1", &late).unwrap().newly_timed_out);
        // Never on the wire.
        let json = serde_json::to_value(store.get("c1", &late).unwrap()).unwrap();
        assert_eq!(json, serde_json::json!({ "status": "timedOut" }));
    }

    /// A request nobody polls any more still times out, drops its key, and
    /// is forgotten in time.
    #[test]
    fn an_abandoned_request_times_out_and_is_forgotten() {
        let temp = tempfile::tempdir().unwrap();
        let store = SecretRequests::new(temp.path().join("secrets"));
        let mut quick = ask(Vec::new());
        quick.timeout = Duration::ZERO;
        let (id, _) = started(&store, "c1", quick);
        let later = Instant::now() + Duration::from_secs(1);
        let mut requests = lock(&store.requests);
        forget_settled(&mut requests, later);
        let request = &requests[&id];
        assert_eq!(request.status, SecretStatus::TimedOut);
        assert!(request.key.is_none());
        forget_settled(&mut requests, later + FORGET_AFTER);
        assert!(!requests.contains_key(&id));
    }

    #[test]
    fn cancel_chat_cancels_only_that_chat() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("secrets");
        let store = SecretRequests::new(dir.clone());
        let (a1, key) = started(&store, "a", ask(Vec::new()));
        let (a2, _) = started(&store, "a", ask(Vec::new()));
        let (b1, _) = started(&store, "b", ask(Vec::new()));
        store.answer("a", &a2, None).unwrap();

        // Only what was still pending, of that chat.
        assert_eq!(store.cancel_chat("a"), vec![a1.clone()]);
        assert!(store.cancel_chat("a").is_empty());
        assert_eq!(store.get("a", &a1).unwrap().status, SecretStatus::Cancelled);
        assert_eq!(store.get("a", &a2).unwrap().status, SecretStatus::Declined);
        assert_eq!(store.get("b", &b1).unwrap().status, SecretStatus::Pending);

        // The person answering after the turn ended writes nothing.
        let envelope = sealed(&key, "a", &a1, &[("value", "hunter2")]);
        assert_eq!(
            store.answer("a", &a1, Some(&envelope)),
            Err(SecretError::NotPending(SecretStatus::Cancelled))
        );
        assert_eq!(dir_entries(&dir), 0);
    }

    #[test]
    fn drop_chat_files_deletes_only_that_chats_files() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("secrets");
        let store = SecretRequests::new(dir.clone());
        let saved = |chat: &str| {
            let (id, key) = started(&store, chat, ask(Vec::new()));
            let envelope = sealed(&key, chat, &id, &[("value", "hunter2")]);
            store.answer(chat, &id, Some(&envelope)).unwrap();
            (
                id.clone(),
                store.get(chat, &id).unwrap().files["value"].clone(),
            )
        };
        let (a, a_file) = saved("a");
        let (_, b_file) = saved("b");
        store.drop_chat_files("a");
        assert!(!std::path::Path::new(&a_file).exists());
        assert!(store.get("a", &a).unwrap().files.is_empty());
        assert_eq!(std::fs::read_to_string(&b_file).unwrap(), "hunter2");
        assert_eq!(dir_entries(&dir), 1);
        store.drop_chat_files("a"); // nothing left: fine
        // A chat id never escapes the folder.
        assert!(chat_dir(&dir, "../..").starts_with(&dir));
    }

    #[test]
    fn sweep_deletes_files_older_than_the_cutoff() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("secrets");
        let store = SecretRequests::new(dir.clone());
        // Nothing there yet: nothing to do.
        assert_eq!(store.sweep(Duration::ZERO).unwrap(), 0);
        let (id, key) = started(&store, "c1", ask(Vec::new()));
        let envelope = sealed(&key, "c1", &id, &[("value", "hunter2")]);
        store.answer("c1", &id, Some(&envelope)).unwrap();
        assert_eq!(store.sweep(Duration::from_secs(3600)).unwrap(), 0);
        assert_eq!(dir_entries(&dir), 1);
        assert_eq!(store.sweep(Duration::ZERO).unwrap(), 1);
        assert_eq!(dir_entries(&dir), 0);
    }

    #[test]
    fn invalid_asks_are_refused() {
        let temp = tempfile::tempdir().unwrap();
        let store = SecretRequests::new(temp.path().join("secrets"));
        let refused = |ask: SecretAsk| {
            assert!(
                matches!(store.start("c1", ask), Err(SecretError::Invalid(_))),
                "accepted"
            );
        };
        refused(ask((0..9).map(|i| field(&format!("f{i}"), true)).collect()));
        refused(ask(vec![field("token", true), field("token", false)]));
        refused(ask(vec![field("my token", true)]));
        refused(SecretAsk {
            url: Some("http://github.com/settings/tokens".into()),
            ..ask(Vec::new())
        });
        refused(SecretAsk {
            label: "  ".into(),
            ..ask(Vec::new())
        });
        refused(SecretAsk {
            reason: String::new(),
            ..ask(Vec::new())
        });
        // A field's label is shown to the person, like the request's.
        let labeled = |label: &str| SecretField {
            label: label.into(),
            ..field("token", true)
        };
        refused(ask(vec![labeled(" ")]));
        refused(ask(vec![labeled(&"x".repeat(81))]));
        store
            .start("c1", ask(vec![labeled(&"x".repeat(80))]))
            .unwrap();
        // Eight is fine, and no fields means one named `value`.
        store
            .start(
                "c1",
                ask((0..8).map(|i| field(&format!("f{i}"), true)).collect()),
            )
            .unwrap();
        let AgentEvent::SecretRequested { fields, label, .. } =
            store.start("c1", ask(Vec::new())).unwrap()
        else {
            panic!("not a request");
        };
        assert_eq!(
            fields,
            vec![SecretField {
                name: "value".into(),
                label,
                secret: true
            }]
        );
    }

    #[test]
    fn a_device_without_a_store_refuses() {
        let store = SecretRequests::disabled();
        let refused = store.start("c1", ask(Vec::new())).unwrap_err();
        assert_eq!(refused, SecretError::Unavailable);
        assert_eq!(
            refused.to_string(),
            "Secret requests aren't available on this device"
        );
    }
}
