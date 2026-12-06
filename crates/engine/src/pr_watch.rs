//! Pull request watches: a chat asks (the Commutator MCP's
//! `pull_request_watch`) to be woken when its PR needs it, and this engine,
//! the chat's host, looks at the PR every [`TICK`] and queues one message in
//! the chat for what changed: a check that failed, every check passed, a
//! comment or review from someone else, merge conflicts, and once on merge or
//! close (which ends the watch).
//!
//! What was already there when the watch began never wakes the chat. Reads
//! go through this engine's own `GetChangeRequest` (GitHub, GitLab by URL),
//! sends through `QueueMessage`: an idle chat takes it as its next turn, a
//! working one after its turn.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use commutator_proto::ChangeRequestDetail;
use commutator_proto::change_request_assessment::{
    ChangeRequestCi, CiState, check_failed, check_status,
};
use commutator_rpc::{RpcReply, RpcService, methods};
use serde::{Deserialize, Serialize};

use crate::WorkspaceHost;

const FILE: &str = "pr_watches.json";
/// How often each watched PR is read.
const TICK: Duration = Duration::from_secs(120);
/// Reads failed in a row before a watch gives up (and says so).
const MAX_FAILURES: u32 = 8;
/// Wakes in a row with only comments in them before a watch stops: a bot
/// and an agent answering each other would never end.
const MAX_COMMENT_WAKES: u32 = 10;
/// A comment's text, at most, in a wake.
const QUOTE_CHARS: usize = 300;

/// What a watch has already told (or found when it began).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Seen {
    /// Comments, reviews and review-thread comments, by id.
    comments: BTreeSet<String>,
    failing: BTreeSet<String>,
    passed: bool,
    conflicting: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Watch {
    chat_id: String,
    url: String,
    seen: Seen,
    #[serde(default)]
    failures: u32,
    #[serde(default)]
    comment_wakes: u32,
}

/// What one read found new.
#[derive(Debug, Default, PartialEq)]
struct Wake {
    lines: Vec<String>,
    /// Nothing but comments: counts toward [`MAX_COMMENT_WAKES`].
    comments_only: bool,
    /// Merged or closed: the watch ends.
    done: bool,
    seen: Seen,
}

#[derive(Clone)]
pub struct PrWatches {
    inner: Arc<Inner>,
}

struct Inner {
    path: PathBuf,
    watches: Mutex<Vec<Watch>>,
    task: Mutex<Option<tokio::task::AbortHandle>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl PrWatches {
    /// A file that doesn't parse is set aside (`.corrupt`), not overwritten.
    pub fn open(root: &Path) -> std::io::Result<Self> {
        let path = root.join(FILE);
        let watches = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|err| {
                tracing::warn!(%err, "{FILE} unreadable; set aside");
                let _ = std::fs::rename(&path, path.with_extension("json.corrupt"));
                Vec::new()
            }),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(err) => return Err(err),
        };
        Ok(Self {
            inner: Arc::new(Inner {
                path,
                watches: Mutex::new(watches),
                task: Mutex::new(None),
            }),
        })
    }

    /// The PRs `chat_id` watches, by URL.
    pub fn watching(&self, chat_id: &str) -> Vec<String> {
        lock(&self.inner.watches)
            .iter()
            .filter(|w| w.chat_id == chat_id)
            .map(|w| w.url.clone())
            .collect()
    }

    /// Start (or restart) watching `url` for `chat_id`, from what `detail`
    /// shows now. `Err` when the PR is already merged or closed.
    pub fn watch(
        &self,
        chat_id: &str,
        url: &str,
        detail: &ChangeRequestDetail,
    ) -> Result<(), String> {
        if let Some(end) = ended(detail) {
            return Err(format!("This PR is already {end}"));
        }
        self.change(|watches| {
            watches.retain(|w| !(w.chat_id == chat_id && w.url == url));
            watches.push(Watch {
                chat_id: chat_id.to_owned(),
                url: url.to_owned(),
                seen: observe(detail),
                failures: 0,
                comment_wakes: 0,
            });
        });
        Ok(())
    }

    /// Stop watching `url` for `chat_id`; `false` when it wasn't watched.
    pub fn unwatch(&self, chat_id: &str, url: &str) -> bool {
        let mut found = false;
        self.change(|watches| {
            let before = watches.len();
            watches.retain(|w| !(w.chat_id == chat_id && w.url == url));
            found = watches.len() != before;
        });
        found
    }

    /// Read every watched PR each [`TICK`] until [`Self::shutdown`].
    pub fn spawn(&self, rpc: Arc<dyn RpcService>, workspace: WorkspaceHost) {
        let store = self.clone();
        let task = tokio::spawn(async move {
            loop {
                tokio::time::sleep(TICK).await;
                store.tick(&*rpc, &workspace).await;
            }
        });
        if let Some(old) = lock(&self.inner.task).replace(task.abort_handle()) {
            old.abort();
        }
    }

    pub fn shutdown(&self) {
        if let Some(task) = lock(&self.inner.task).take() {
            task.abort();
        }
    }

    // ponytail: one PR after another each tick; parallel reads if someone watches dozens.
    async fn tick(&self, rpc: &dyn RpcService, workspace: &WorkspaceHost) {
        let watches = lock(&self.inner.watches).clone();
        for w in watches {
            // A chat that's gone or archived stops its watches quietly.
            let live = workspace
                .chat(&w.chat_id)
                .ok()
                .flatten()
                .is_some_and(|chat| !chat.archived);
            if !live {
                self.unwatch(&w.chat_id, &w.url);
                continue;
            }
            let read = call(
                rpc,
                methods::GET_CHANGE_REQUEST,
                serde_json::json!({ "url": w.url, "refresh": true }),
            )
            .await
            .and_then(|v| {
                serde_json::from_value::<ChangeRequestDetail>(v).map_err(|e| e.to_string())
            });
            let (message, keep, next) = match read {
                Err(err) => {
                    let failures = w.failures + 1;
                    if failures >= MAX_FAILURES {
                        let text = format!(
                            "[PR watch] {}\nCouldn't read it {MAX_FAILURES} times in a row ({err}), so the watch stopped. Call pull_request_watch again to restart it.",
                            w.url
                        );
                        (Some(text), false, w)
                    } else {
                        (None, true, Watch { failures, ..w })
                    }
                }
                Ok(detail) => {
                    let wake = wake(&w.seen, &detail);
                    let comment_wakes = match (wake.lines.is_empty(), wake.comments_only) {
                        (true, _) => w.comment_wakes,
                        (false, true) => w.comment_wakes + 1,
                        (false, false) => 0,
                    };
                    let mut lines = wake.lines;
                    let tired = comment_wakes >= MAX_COMMENT_WAKES;
                    if tired {
                        lines.push(format!(
                            "{MAX_COMMENT_WAKES} wakes in a row were only comments, so the watch stopped. Call pull_request_watch again to restart it."
                        ));
                    }
                    let text = (!lines.is_empty()).then(|| {
                        format!(
                            "[PR watch] {}\n{}\nRead it with pull_request_read.",
                            w.url,
                            lines
                                .iter()
                                .map(|l| format!("- {l}"))
                                .collect::<Vec<_>>()
                                .join("\n")
                        )
                    });
                    let next = Watch {
                        seen: wake.seen,
                        failures: 0,
                        comment_wakes,
                        ..w
                    };
                    (text, !(wake.done || tired), next)
                }
            };
            // The chat may have stopped this watch while it was read.
            let still_watched = lock(&self.inner.watches)
                .iter()
                .any(|x| x.chat_id == next.chat_id && x.url == next.url);
            if !still_watched {
                continue;
            }
            if let Some(text) = message {
                let sent = call(
                    rpc,
                    methods::QUEUE_MESSAGE,
                    serde_json::json!({ "chatId": next.chat_id, "text": text, "holdForTurnEnd": true }),
                )
                .await;
                if let Err(err) = sent {
                    // Told next tick: what's seen stays as it was.
                    tracing::warn!(chat = %next.chat_id, %err, "PR watch wake not queued");
                    continue;
                }
            }
            self.change(|watches| {
                watches.retain(|x| !(x.chat_id == next.chat_id && x.url == next.url));
                if keep {
                    watches.push(next);
                }
            });
        }
    }

    fn change(&self, f: impl FnOnce(&mut Vec<Watch>)) {
        let mut watches = lock(&self.inner.watches);
        f(&mut watches);
        // ponytail: the whole file per change; fine for a handful of watches.
        let saved = serde_json::to_vec_pretty(&*watches)
            .map_err(std::io::Error::other)
            .and_then(|bytes| {
                let tmp = self.inner.path.with_extension("json.tmp");
                std::fs::write(&tmp, bytes).and_then(|()| std::fs::rename(&tmp, &self.inner.path))
            });
        if let Err(err) = saved {
            tracing::warn!(%err, "{FILE} not saved");
        }
    }
}

async fn call(
    rpc: &dyn RpcService,
    method: &str,
    params: serde_json::Value,
) -> Result<serde_json::Value, String> {
    match rpc.handle(method, params).await {
        Ok(RpcReply::Value(v)) => Ok(v),
        Ok(RpcReply::Stream(_)) => Err(format!("{method}: unexpected stream")),
        Err(err) => Err(format!("{method}: {err}")),
    }
}

/// "merged" or "closed", once it is.
fn ended(d: &ChangeRequestDetail) -> Option<&'static str> {
    match d.state.to_ascii_uppercase().as_str() {
        "MERGED" => Some("merged"),
        "CLOSED" => Some("closed"),
        _ => None,
    }
}

fn observe(d: &ChangeRequestDetail) -> Seen {
    let comments = d
        .comments
        .iter()
        .chain(&d.reviews)
        .chain(d.review_threads.iter().flatten().flat_map(|t| &t.comments))
        .map(|c| c.id.clone())
        .filter(|id| !id.is_empty())
        .collect();
    let failing = d
        .status_check_rollup
        .iter()
        .filter(|c| check_failed(&check_status(c)))
        .map(|c| {
            if c.name.is_empty() {
                c.context.clone()
            } else {
                c.name.clone()
            }
        })
        .collect();
    Seen {
        comments,
        failing,
        passed: ChangeRequestCi::from_checks(&d.status_check_rollup).state == CiState::Passed,
        conflicting: d.mergeable.eq_ignore_ascii_case("CONFLICTING"),
    }
}

/// What `d` shows that `seen` hasn't told.
fn wake(seen: &Seen, d: &ChangeRequestDetail) -> Wake {
    let now = observe(d);
    let mut lines = Vec::new();
    for check in &d.status_check_rollup {
        let name = if check.name.is_empty() {
            &check.context
        } else {
            &check.name
        };
        if now.failing.contains(name) && !seen.failing.contains(name) {
            let link = [&check.details_url, &check.target_url]
                .into_iter()
                .find(|u| !u.is_empty())
                .map(|u| format!(" ({u})"))
                .unwrap_or_default();
            lines.push(format!("Check failed: {name}{link}"));
        }
    }
    if now.passed && !seen.passed {
        lines.push("All checks passed.".into());
    }
    if now.conflicting && !seen.conflicting {
        lines.push(format!("It has merge conflicts with {}.", d.base_ref_name));
    }
    let before = lines.len();
    let mine = |login: &str, viewer_did_author: bool| {
        viewer_did_author || d.viewer_login.as_deref().is_some_and(|v| v == login)
    };
    for c in &d.comments {
        if !seen.comments.contains(&c.id) && !mine(&c.author.login, c.viewer_did_author) {
            lines.push(format!("@{} commented: {}", c.author.login, quote(&c.body)));
        }
    }
    for r in &d.reviews {
        let says = !r.body.trim().is_empty() || !matches!(r.state.as_str(), "" | "COMMENTED");
        if says && !seen.comments.contains(&r.id) && !mine(&r.author.login, r.viewer_did_author) {
            let verdict = r.state.to_ascii_lowercase().replace('_', " ");
            lines.push(format!(
                "@{} reviewed ({verdict}): {}",
                r.author.login,
                quote(&r.body)
            ));
        }
    }
    for t in d.review_threads.iter().flatten() {
        for c in &t.comments {
            if !seen.comments.contains(&c.id) && !mine(&c.author.login, c.viewer_did_author) {
                let line = t
                    .line
                    .or(t.original_line)
                    .map(|l| format!(":{l}"))
                    .unwrap_or_default();
                lines.push(format!(
                    "@{} on {}{line} (thread {}): {}",
                    c.author.login,
                    t.path,
                    t.id,
                    quote(&c.body)
                ));
            }
        }
    }
    let comments_only = before == 0 && lines.len() > before;
    let done = ended(d).is_some();
    if let Some(end) = ended(d) {
        lines.push(format!("It was {end}; the watch ended."));
    }
    Wake {
        lines,
        comments_only,
        done,
        seen: now,
    }
}

fn quote(body: &str) -> String {
    let flat = body.split_whitespace().collect::<Vec<_>>().join(" ");
    match flat.char_indices().nth(QUOTE_CHARS) {
        Some((cut, _)) => format!("«{}…»", &flat[..cut]),
        None => format!("«{flat}»"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn detail(v: serde_json::Value) -> ChangeRequestDetail {
        serde_json::from_value(v).unwrap()
    }

    fn base() -> serde_json::Value {
        json!({
            "url": "https://github.com/o/r/pull/7", "state": "OPEN", "baseRefName": "main",
            "viewerLogin": "me", "mergeable": "MERGEABLE",
            "statusCheckRollup": [{"name": "lint", "status": "IN_PROGRESS"}],
            "comments": [{"id": "c1", "author": {"login": "rev"}, "body": "old"}],
            "reviewThreads": [],
        })
    }

    #[test]
    fn what_was_there_never_wakes() {
        let d = detail(base());
        let w = wake(&observe(&d), &d);
        assert!(w.lines.is_empty(), "{:?}", w.lines);
        assert!(!w.done);
    }

    #[test]
    fn a_failure_then_a_pass_each_wake_once() {
        let seen = observe(&detail(base()));
        let mut v = base();
        v["statusCheckRollup"] = json!([{"name": "lint", "status": "COMPLETED", "conclusion": "FAILURE", "detailsUrl": "https://ci/1"}]);
        let w = wake(&seen, &detail(v.clone()));
        assert_eq!(w.lines, ["Check failed: lint (https://ci/1)"]);
        assert!(!w.comments_only);
        assert!(wake(&w.seen, &detail(v)).lines.is_empty(), "told once");

        let mut v = base();
        v["statusCheckRollup"] =
            json!([{"name": "lint", "status": "COMPLETED", "conclusion": "SUCCESS"}]);
        assert_eq!(wake(&w.seen, &detail(v)).lines, ["All checks passed."]);
    }

    #[test]
    fn others_comments_wake_and_mine_dont() {
        let seen = observe(&detail(base()));
        let mut v = base();
        v["comments"] = json!([
            {"id": "c1", "author": {"login": "rev"}, "body": "old"},
            {"id": "c2", "author": {"login": "me"}, "body": "my reply"},
        ]);
        v["reviews"] = json!([
            {"id": "r1", "author": {"login": "rev"}, "state": "COMMENTED", "body": ""},
            {"id": "r2", "author": {"login": "rev"}, "state": "CHANGES_REQUESTED", "body": "see\n  inline"},
        ]);
        v["reviewThreads"] = json!([{"id": "T1", "path": "a.rs", "line": 3, "diffSide": "RIGHT",
            "comments": [{"id": "t1", "author": {"login": "bot"}, "body": "nit"}]}]);
        let w = wake(&seen, &detail(v));
        assert_eq!(
            w.lines,
            [
                "@rev reviewed (changes requested): «see inline»",
                "@bot on a.rs:3 (thread T1): «nit»",
            ]
        );
        assert!(w.comments_only);
    }

    #[test]
    fn conflicts_and_merge() {
        let seen = observe(&detail(base()));
        let mut v = base();
        v["mergeable"] = json!("CONFLICTING");
        assert_eq!(
            wake(&seen, &detail(v)).lines,
            ["It has merge conflicts with main."]
        );
        let mut v = base();
        v["state"] = json!("MERGED");
        let w = wake(&seen, &detail(v.clone()));
        assert!(w.done);
        assert_eq!(w.lines, ["It was merged; the watch ended."]);
        // A merged PR can't be watched.
        let dir = tempfile::tempdir().unwrap();
        let store = PrWatches::open(dir.path()).unwrap();
        assert!(store.watch("c", "u", &detail(v)).is_err());
    }

    #[test]
    fn watches_persist_per_chat() {
        let dir = tempfile::tempdir().unwrap();
        let store = PrWatches::open(dir.path()).unwrap();
        store.watch("a", "u1", &detail(base())).unwrap();
        store.watch("a", "u1", &detail(base())).unwrap();
        store.watch("b", "u2", &detail(base())).unwrap();
        assert_eq!(store.watching("a"), ["u1"], "watching again replaces");
        let reopened = PrWatches::open(dir.path()).unwrap();
        assert_eq!(reopened.watching("b"), ["u2"]);
        assert!(reopened.unwatch("a", "u1"));
        assert!(!reopened.unwatch("a", "u1"));
        assert!(reopened.watching("a").is_empty());
    }
}
