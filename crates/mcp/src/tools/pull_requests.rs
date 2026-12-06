//! Pull request tools: what an agent can't do well with `gh` / `glab` alone.
//!
//! Reading a PR's unresolved review threads takes raw GraphQL there, and
//! resolving one has no command at all. Both go through the engine's own
//! source-control layer, the one the PR pane uses (GitHub, and GitLab by URL).
//! Creating, editing, reviewing and merging stay with the CLIs.
// ponytail: create/update/review/merge skipped, `gh pr …` / `glab mr …` cover them.

use anyhow::{Context, bail};
use commutator_proto::ChangeRequestComment;
use commutator_proto::ChangeRequestDetail;
use commutator_proto::change_request_assessment::{check_failed, check_status};
use commutator_rpc::methods;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{ToolDef, Tools};

pub(super) const PULL_REQUEST_READ: &str = "pull_request_read";
pub(super) const PULL_REQUEST_RESPOND: &str = "pull_request_respond";
pub(super) const PULL_REQUEST_WATCH: &str = "pull_request_watch";
pub(super) const PULL_REQUEST_UNWATCH: &str = "pull_request_unwatch";
pub(super) const NAMES: [&str; 4] = [
    PULL_REQUEST_READ,
    PULL_REQUEST_RESPOND,
    PULL_REQUEST_WATCH,
    PULL_REQUEST_UNWATCH,
];
/// Offered only to a chat's agent: a watch wakes that chat.
pub(super) const IN_CHAT: [&str; 2] = [PULL_REQUEST_WATCH, PULL_REQUEST_UNWATCH];

/// A comment's body, at most, in a read: the rest is on the PR's page.
const BODY_CHARS: usize = 2000;
/// The conversation's latest comments and reviews, at most, in a read.
const LATEST: usize = 20;

fn pr_schema() -> Value {
    json!({
        "type": "string",
        "description": "The PR's (or GitLab merge request's) URL, or its number in this chat's GitHub repository. Omit for the PR of this chat's branch."
    })
}

pub(super) fn catalog() -> Vec<ToolDef> {
    vec![
        ToolDef {
            name: PULL_REQUEST_READ,
            description: concat!(
                "Read a pull request (GitHub) or merge request (GitLab), fresh: state, draft, mergeability, review decision, ",
                "head sha, checks (failing ones with their links, pending ones by name, how many passed), ",
                "unresolved review threads with their comments (each thread's id is what pull_request_respond takes), ",
                "and the conversation's latest comments and reviews. ",
                "For the diff use git; to create, edit, review or merge one use gh or glab."
            ),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "pr": pr_schema(),
                    "include_resolved": { "type": "boolean", "default": false, "description": "Also list resolved review threads." }
                }
            }),
        },
        ToolDef {
            name: PULL_REQUEST_RESPOND,
            description: concat!(
                "Answer on a pull request. With `thread` (an id from pull_request_read): reply in that review thread with `body`, ",
                "and/or resolve it (`resolve: true`) or open it again (`false`). Without `thread`: post `body` as a comment on the PR. ",
                "Resolve a thread once its point is addressed (pushed), not before."
            ),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "pr": pr_schema(),
                    "thread": { "type": "string", "description": "A review thread's id, from pull_request_read." },
                    "body": { "type": "string", "description": "Markdown, at most 60000 bytes." },
                    "resolve": { "type": "boolean", "description": "With thread: true resolves it, false opens it again." }
                }
            }),
        },
        ToolDef {
            name: PULL_REQUEST_WATCH,
            description: concat!(
                "Watch a pull request for this chat: Commutator reads it every 2 minutes and wakes this chat with a message when a check fails, ",
                "every check passes, someone else comments or reviews, it gets merge conflicts, and once when it's merged or closed (that ends the watch). ",
                "What's there now never wakes you: handle the open threads first (pull_request_read). ",
                "After this call, end your turn. The watch stays on: don't call this again on a wake. A wake is not a decision to merge."
            ),
            input_schema: json!({ "type": "object", "properties": { "pr": pr_schema() } }),
        },
        ToolDef {
            name: PULL_REQUEST_UNWATCH,
            description: "Stop watching a pull request for this chat. Returns the PRs it still watches.",
            input_schema: json!({ "type": "object", "properties": { "pr": pr_schema() } }),
        },
    ]
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WatchArgs {
    #[serde(default)]
    pr: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadArgs {
    #[serde(default)]
    pr: Option<String>,
    #[serde(default)]
    include_resolved: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RespondArgs {
    #[serde(default)]
    pr: Option<String>,
    #[serde(default)]
    thread: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    resolve: Option<bool>,
}

impl Tools {
    /// [`Self::pull_request_read`] / [`Self::pull_request_respond`], made on
    /// the heap here, so the caller's frame holds only the box.
    #[inline(never)]
    pub(super) fn pull_requests_boxed<'a>(
        &'a self,
        tool: &'a str,
        args: Value,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Value, String>> + Send + 'a>>
    {
        Box::pin(async move {
            let args = if args.is_null() { json!({}) } else { args };
            let invalid = |e: serde_json::Error| format!("invalid arguments: {e}");
            let result = match tool {
                PULL_REQUEST_READ => {
                    self.pull_request_read(serde_json::from_value(args).map_err(invalid)?)
                        .await
                }
                PULL_REQUEST_WATCH | PULL_REQUEST_UNWATCH => {
                    let args: WatchArgs = serde_json::from_value(args).map_err(invalid)?;
                    self.pull_request_watch(args, tool == PULL_REQUEST_WATCH)
                        .await
                }
                _ => {
                    self.pull_request_respond(serde_json::from_value(args).map_err(invalid)?)
                        .await
                }
            };
            result.map_err(|e| format!("{e:#}"))
        })
    }

    async fn pull_request_read(&self, args: ReadArgs) -> anyhow::Result<Value> {
        let url = self.pull_request_url(args.pr.as_deref()).await?;
        let detail = self
            .pr_rpc(
                methods::GET_CHANGE_REQUEST,
                json!({ "url": url, "refresh": true }),
            )
            .await?;
        let detail: ChangeRequestDetail =
            serde_json::from_value(detail).context("the PR's detail: unexpected shape")?;
        Ok(summarize(&detail, args.include_resolved))
    }

    async fn pull_request_respond(&self, args: RespondArgs) -> anyhow::Result<Value> {
        let body = args.body.filter(|b| !b.trim().is_empty());
        let Some(thread) = args.thread else {
            if args.resolve.is_some() {
                bail!("resolve needs a thread: its id, from pull_request_read");
            }
            let body = body.context("body: what to comment on the PR")?;
            let url = self.pull_request_url(args.pr.as_deref()).await?;
            let comment = self
                .pr_rpc(
                    methods::POST_CHANGE_REQUEST_COMMENT,
                    json!({ "url": url, "body": body }),
                )
                .await?;
            return Ok(json!({ "commented": comment["url"] }));
        };
        if body.is_none() && args.resolve.is_none() {
            bail!("with a thread, give a body to reply, resolve, or both");
        }
        let url = self.pull_request_url(args.pr.as_deref()).await?;
        let mut out = json!({});
        if let Some(body) = body {
            let comment = self
                .pr_rpc(
                    methods::REPLY_CHANGE_REQUEST_THREAD,
                    json!({ "url": url, "thread": thread, "body": body }),
                )
                .await?;
            out["replied"] = comment["url"].clone();
        }
        if let Some(resolved) = args.resolve {
            let now = self
                .pr_rpc(
                    methods::RESOLVE_CHANGE_REQUEST_THREAD,
                    json!({ "url": url, "thread": thread, "resolved": resolved }),
                )
                .await?;
            out["resolved"] = now.get("resolved").cloned().unwrap_or(json!(resolved));
        }
        Ok(out)
    }

    async fn pull_request_watch(&self, args: WatchArgs, watch: bool) -> anyhow::Result<Value> {
        let chat_id = self
            .commutator
            .origin()
            .chat_id
            .clone()
            .context("only a chat's agent can watch a PR: the watch wakes that chat")?;
        let url = self.pull_request_url(args.pr.as_deref()).await?;
        let reply = self
            .pr_rpc(
                methods::SET_CHANGE_REQUEST_WATCH,
                json!({ "chatId": chat_id, "url": url, "watch": watch }),
            )
            .await?;
        Ok(json!({ "watching": reply["watching"] }))
    }

    async fn pr_rpc(&self, method: &str, params: Value) -> anyhow::Result<Value> {
        self.commutator
            .call_rpc(method, params)
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))
    }

    /// The PR's URL: as given, from a number in this chat's GitHub
    /// repository, or this chat's branch's own.
    pub(super) async fn pull_request_url(&self, pr: Option<&str>) -> anyhow::Result<String> {
        let pr = pr.map(str::trim).filter(|p| !p.is_empty());
        if let Some(url) = pr.filter(|p| p.starts_with("https://")) {
            return Ok(url.to_owned());
        }
        let number = match pr {
            Some(p) => Some(
                p.trim_start_matches('#')
                    .parse::<u64>()
                    .ok()
                    .context("pr: a PR's URL or number")?,
            ),
            None => None,
        };
        let chat_id =
            self.commutator.origin().chat_id.clone().context(
                "pr: pass the PR's URL (this server isn't a chat's, so it has no branch)",
            )?;
        let cwd = self
            .commutator
            .resolve_chat(&chat_id)
            .await?
            .cwd
            .context("this chat has no folder: pass the PR's URL")?;
        match number {
            Some(number) => {
                let repository = self
                    .pr_rpc(
                        methods::GET_CHANGE_REQUEST_REPOSITORY,
                        json!({ "cwd": cwd }),
                    )
                    .await?;
                let repository = repository
                    .as_str()
                    .context("this chat's checkout has no GitHub remote: pass the PR's URL")?;
                Ok(format!("https://github.com/{repository}/pull/{number}"))
            }
            None => {
                let status = self
                    .commutator
                    .snapshot(
                        methods::WATCH_CHECKOUT_CHANGE_REQUEST,
                        json!({ "cwd": cwd }),
                    )
                    .await?;
                status["changeRequest"]["url"]
                    .as_str()
                    .map(str::to_owned)
                    .context("this chat's branch has no open PR: pass its URL or number")
            }
        }
    }
}

/// What an agent reads of a PR's detail.
fn summarize(d: &ChangeRequestDetail, include_resolved: bool) -> Value {
    let (mut failing, mut pending, mut passed) = (Vec::new(), Vec::new(), 0);
    for check in &d.status_check_rollup {
        let name = if check.name.is_empty() {
            &check.context
        } else {
            &check.name
        };
        let status = check_status(check);
        if check_failed(&status) {
            let link = [&check.details_url, &check.target_url]
                .into_iter()
                .find(|u| !u.is_empty());
            failing.push(json!({ "name": name, "url": link }));
        } else if matches!(status.as_str(), "SUCCESS" | "NEUTRAL" | "SKIPPED") {
            passed += 1;
        } else {
            pending.push(json!(name));
        }
    }
    let latest = |list: &[ChangeRequestComment], keep: &dyn Fn(&ChangeRequestComment) -> bool| {
        let kept: Vec<&ChangeRequestComment> = list.iter().filter(|c| keep(c)).collect();
        kept[kept.len().saturating_sub(LATEST)..]
            .iter()
            .map(|c| comment(c))
            .collect::<Vec<_>>()
    };
    // An empty "commented" review is only its threads' wrapper.
    let reviews = latest(&d.reviews, &|r| {
        !r.body.trim().is_empty() || !matches!(r.state.as_str(), "" | "COMMENTED")
    });
    let threads = d.review_threads.as_ref().map(|threads| {
        threads
            .iter()
            .filter(|t| include_resolved || !t.is_resolved)
            .map(|t| {
                json!({
                    "id": t.id,
                    "path": t.path,
                    "line": t.line.or(t.original_line),
                    "outdated": t.is_outdated,
                    "resolved": t.is_resolved,
                    "comments": t.comments.iter().map(comment).collect::<Vec<_>>(),
                })
            })
            .collect::<Vec<_>>()
    });
    json!({
        "url": d.url,
        "number": d.number,
        "title": d.title,
        "state": d.state,
        "draft": d.is_draft,
        "author": d.author.login,
        "base": d.base_ref_name,
        "head": d.head_ref_name,
        "headSha": d.head_ref_oid,
        "mergeable": d.mergeable,
        "reviewDecision": d.review_decision,
        "checks": { "failing": failing, "pending": pending, "passed": passed },
        // null: the host couldn't say (not "no threads").
        "reviewThreads": threads,
        "comments": latest(&d.comments, &|_| true),
        "reviews": reviews,
    })
}

fn comment(c: &ChangeRequestComment) -> Value {
    let at = [&c.submitted_at, &c.created_at]
        .into_iter()
        .find(|t| !t.is_empty());
    let mut out = json!({ "author": c.author.login, "body": clip(&c.body), "at": at });
    // A review's verdict; a plain comment's state is empty.
    if !c.state.is_empty() {
        out["state"] = json!(c.state);
    }
    out
}

fn clip(body: &str) -> String {
    match body.char_indices().nth(BODY_CHARS) {
        Some((cut, _)) => format!("{}…", &body[..cut]),
        None => body.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_names_match() {
        assert_eq!(catalog().iter().map(|d| d.name).collect::<Vec<_>>(), NAMES);
    }

    #[test]
    fn a_read_keeps_what_needs_doing() {
        let detail: ChangeRequestDetail = serde_json::from_value(json!({
            "url": "https://github.com/o/r/pull/7", "number": 7, "title": "T", "state": "OPEN",
            "author": {"login": "me"}, "headRefOid": "abc",
            "statusCheckRollup": [
                {"name": "lint", "status": "COMPLETED", "conclusion": "FAILURE", "detailsUrl": "https://ci/1"},
                {"name": "test", "status": "IN_PROGRESS"},
                {"context": "deploy", "state": "SUCCESS"},
            ],
            "reviewThreads": [
                {"id": "T1", "isResolved": false, "path": "a.rs", "line": 3, "diffSide": "RIGHT",
                 "comments": [{"author": {"login": "rev"}, "body": "fix", "createdAt": "2026-12-06"}]},
                {"id": "T2", "isResolved": true, "path": "b.rs", "originalLine": 9, "diffSide": "RIGHT", "comments": []},
            ],
            "comments": [{"author": {"login": "rev"}, "body": "x".repeat(BODY_CHARS + 5), "createdAt": "t"}],
            "reviews": [
                {"author": {"login": "rev"}, "state": "COMMENTED", "body": ""},
                {"author": {"login": "rev"}, "state": "CHANGES_REQUESTED", "body": "", "submittedAt": "s"},
            ],
        }))
        .unwrap();
        let out = summarize(&detail, false);
        assert_eq!(
            out["checks"],
            json!({"failing": [{"name": "lint", "url": "https://ci/1"}], "pending": ["test"], "passed": 1})
        );
        let threads = out["reviewThreads"].as_array().unwrap();
        assert_eq!(threads.len(), 1, "resolved threads left out");
        assert_eq!(threads[0]["id"], "T1");
        assert_eq!(threads[0]["comments"][0]["author"], "rev");
        assert!(out["comments"][0]["body"].as_str().unwrap().ends_with('…'));
        // An empty "commented" review says nothing; a verdict does.
        assert_eq!(
            out["reviews"],
            json!([{"author": "rev", "body": "", "at": "s", "state": "CHANGES_REQUESTED"}])
        );

        let all = summarize(&detail, true);
        assert_eq!(
            all["reviewThreads"][1]["line"], 9,
            "an outdated line falls back to the original"
        );
        // Unavailable threads stay null, not "none".
        assert!(summarize(&ChangeRequestDetail::default(), false)["reviewThreads"].is_null());
    }
}
