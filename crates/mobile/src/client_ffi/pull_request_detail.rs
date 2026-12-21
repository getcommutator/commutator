//! The phone's pull request screen: one pull (GitHub) or merge (GitLab)
//! request read by the device that listed it (`GetChangeRequest`), its patch
//! (`GetChangeRequestDiff`) parsed into rows, and the desktop page's actions
//! (`ActOnChangeRequest`, `PostChangeRequestComment`). Both platforms only
//! paint what comes out of here: Overview, Timeline, Code and Checks.

use commutator_proto::ChangeRequestDetail;
use commutator_proto::change_request_assessment::{
    ChangeRequestCi, CiState, check_failed, check_status,
};
use commutator_proto::checkpoints::{ListCheckpointsResponse, prompt_ix, turn_ranges};
use commutator_rpc::methods;

use super::pull_requests::{PullRequestCi, PullRequestLabel, PullRequestReview};
use super::types::{CoreError, CoreResult, PullRequestState};
use super::{CoreClient, on_runtime};
use crate::layout::display::ColorRole;

/// Whether the request can merge as it stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PullRequestMergeable {
    Mergeable,
    Conflicting,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PullRequestPerson {
    pub login: String,
    /// Display name, or a team's name; empty when unknown.
    pub name: String,
    pub avatar_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PullRequestFileStat {
    pub path: String,
    pub additions: u64,
    pub deletions: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PullRequestCheckState {
    Passed,
    Failed,
    Pending,
    /// Skipped or neutral.
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PullRequestCheck {
    pub name: String,
    pub state: PullRequestCheckState,
    /// The provider's word for it ("SUCCESS", "IN_PROGRESS", …), for a subtitle.
    pub status: String,
    /// Where the run's log lives; empty when the host gave none.
    pub url: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PullRequestEventKind {
    /// A comment on the conversation.
    Comment,
    Approved,
    ChangesRequested,
    /// A review that only comments (its body, when it has one).
    Reviewed,
    Commit,
    /// A review thread on a line of the changes, with its replies.
    Thread,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PullRequestReply {
    pub author: PullRequestPerson,
    /// Markdown.
    pub body: String,
    pub at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PullRequestEvent {
    pub kind: PullRequestEventKind,
    pub author: PullRequestPerson,
    /// Markdown; a commit's headline.
    pub body: String,
    pub at_ms: i64,
    /// The comment or commit on the web; empty when the host gave none.
    pub url: String,
    /// A commit's short id, or a thread's `path:line`.
    pub detail: String,
    /// A thread's state.
    pub resolved: bool,
    pub outdated: bool,
    /// A thread's later comments.
    pub replies: Vec<PullRequestReply>,
    /// Written by the signed-in account.
    pub mine: bool,
}

/// What the screen may offer, mirroring the desktop page's menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct PullRequestActions {
    pub approve: bool,
    pub merge: bool,
    pub enable_auto_merge: bool,
    pub disable_auto_merge: bool,
    pub ready: bool,
    pub draft: bool,
    pub close: bool,
    pub reopen: bool,
    pub comment: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PullRequestDetail {
    pub url: String,
    /// `owner/repo`, from the url.
    pub repository: String,
    /// `github` · `gitlab`.
    pub provider: String,
    pub number: u64,
    pub title: String,
    /// Markdown; empty when the author wrote none.
    pub body: String,
    pub author: PullRequestPerson,
    pub state: PullRequestState,
    pub is_draft: bool,
    pub base_branch: String,
    pub head_branch: String,
    /// The revisions [`CoreClient::pull_request_diff`] takes.
    pub base_ref_oid: String,
    pub head_ref_oid: String,
    pub additions: u64,
    pub deletions: u64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub merged_at_ms: Option<i64>,
    pub closed_at_ms: Option<i64>,
    pub review: PullRequestReview,
    pub mergeable: PullRequestMergeable,
    pub ci: PullRequestCi,
    /// "Merge conflicts · CI failing"; empty when nothing blocks or asks.
    pub status: String,
    pub labels: Vec<PullRequestLabel>,
    /// Asked to review and haven't yet.
    pub reviewers: Vec<PullRequestPerson>,
    /// Everyone on the review: who's asked (and hasn't answered since), then
    /// who answered, each at their latest verdict.
    pub review_people: Vec<PullRequestReviewer>,
    pub assignees: Vec<PullRequestPerson>,
    pub files: Vec<PullRequestFileStat>,
    pub checks: Vec<PullRequestCheck>,
    /// Oldest first.
    pub timeline: Vec<PullRequestEvent>,
    pub commit_count: u64,
    /// Merges by itself once the checks pass.
    pub auto_merge: bool,
    pub actions: PullRequestActions,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PullRequestReviewerState {
    Requested,
    Approved,
    ChangesRequested,
    Commented,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PullRequestReviewer {
    pub person: PullRequestPerson,
    pub state: PullRequestReviewerState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PullRequestMergeMethod {
    Merge,
    Squash,
    Rebase,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PullRequestAction {
    Approve,
    Merge { method: PullRequestMergeMethod },
    /// Squash-merge once the checks pass.
    EnableAutoMerge,
    DisableAutoMerge,
    Ready,
    Draft,
    Close,
    Reopen,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PullRequestFileStatus {
    Added,
    Deleted,
    Renamed,
    Modified,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PullRequestDiffLineKind {
    /// `@@ -a,b +c,d @@ section`.
    Hunk,
    Added,
    Removed,
    Context,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PullRequestDiffLine {
    pub kind: PullRequestDiffLineKind,
    pub old_line: Option<u32>,
    pub new_line: Option<u32>,
    /// Without the leading `+`/`-`/space; tabs as 4 spaces.
    pub text: String,
    /// Syntax colours over `text`, in UTF-16 offsets; the rest is plain text.
    pub spans: Vec<PullRequestDiffSpan>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PullRequestDiffSpan {
    pub start: u32,
    pub end: u32,
    pub color: ColorRole,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PullRequestDiffFile {
    pub path: String,
    /// The name before a rename; empty otherwise.
    pub old_path: String,
    pub status: PullRequestFileStatus,
    pub additions: u64,
    pub deletions: u64,
    pub binary: bool,
    /// A picture the phone can draw (by its extension): previewed instead of its lines.
    pub image: bool,
    pub lines: Vec<PullRequestDiffLine>,
    /// Lines past [`MAX_FILE_LINES`] were left out.
    pub truncated: bool,
}

/// A chat's checkout diff, parsed as a pull request's is.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ChatChanges {
    pub files: Vec<PullRequestDiffFile>,
    pub additions: u32,
    pub deletions: u32,
    /// The host cut the patch at its size cap.
    pub truncated: bool,
    /// Branch changes: the branch compared with.
    pub base: Option<String>,
    /// The checkout the diff was read from, for [`CoreClient::chat_changes_image`].
    pub checkout_id: String,
}

/// The desktop Changes panel's scopes a phone offers.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum ChatChangesScope {
    Uncommitted,
    Branch,
    LatestTurn,
    /// One finished turn, as [`CoreClient::chat_turns`] listed it.
    Turn { from: u64, to: u64 },
    /// One commit, as [`CoreClient::chat_commits`] listed it.
    Commit { sha: String },
}

/// A finished turn that changed something: the scope menu's Turns row.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ChatTurn {
    pub turn: u32,
    pub from: u64,
    pub to: u64,
    /// The first line of the message that started it, else "Turn N".
    pub label: String,
    pub ended_ms: i64,
}

/// A recent commit of the chat's checkout: the scope menu's Commits row.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ChatCommit {
    pub sha: String,
    pub subject: String,
    /// Epoch millis; 0 when the host's date doesn't parse.
    pub authored_ms: i64,
}

/// The desktop's Commits submenu length.
const MENU_COMMITS: usize = 30;

/// A user message's text as it was typed (attachment markup stripped).
fn user_text(parts: &[commutator_client::MessagePart]) -> String {
    let joined = parts
        .iter()
        .filter_map(|p| match p {
            commutator_client::MessagePart::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    commutator_client::attachments::parse_user_message(&joined).text
}

impl CoreClient {
    /// The device a chat runs on.
    fn chat_device(&self, chat_id: &str) -> CoreResult<String> {
        self.client
            .workspace()
            .session(chat_id)
            .map(|row| row.device_id.clone())
            .ok_or_else(|| CoreError::NotFound { message: "This chat is gone.".into() })
    }
}

/// The desktop's preselected base (`ui::changes::default_base_ref`): the
/// default branch, listed first, unless it's the chat's own branch (a repo
/// without `origin/HEAD` lists the checked-out one first); then main/master.
fn default_base_ref(branches: &[String], current: Option<&str>) -> Option<String> {
    let first = branches.first()?;
    if current != Some(first.as_str()) {
        return Some(first.clone());
    }
    ["main", "master"]
        .into_iter()
        .find(|c| branches.iter().any(|b| b == c))
        .map(str::to_owned)
        .or_else(|| branches.iter().find(|b| current != Some(b.as_str())).cloned())
        .or(Some(first.clone()))
}

/// A phone screen doesn't need more of one file; the web has the rest.
// ponytail: fixed cap per file, paging when someone reads 2000-line files on a phone.
const MAX_FILE_LINES: usize = 2000;

#[uniffi::export]
impl CoreClient {
    /// One pull request, asked of `device_id` (the list item's). `refresh`
    /// reaches GitHub; otherwise the device's stored copy may answer.
    pub async fn pull_request(
        &self,
        device_id: String,
        url: String,
        refresh: bool,
    ) -> CoreResult<PullRequestDetail> {
        let client = self.client.clone();
        on_runtime(async move { client.pull_request(&device_id, &url, refresh).await })
            .await
            .map(|d| detail(&d))
    }

    /// The patch between the detail's two revisions, file by file.
    pub async fn pull_request_diff(
        &self,
        device_id: String,
        url: String,
        base_ref_oid: String,
        head_ref_oid: String,
        refresh: bool,
    ) -> CoreResult<Vec<PullRequestDiffFile>> {
        let client = self.client.clone();
        on_runtime(async move {
            client
                .pull_request_diff(&device_id, &url, &base_ref_oid, &head_ref_oid, refresh)
                .await
        })
        .await
        .map(|patch| {
            let mut files = parse_patch(&patch);
            files.iter_mut().for_each(highlight);
            files
        })
    }

    /// A chat's changes on its host, as the desktop's Changes panel reads
    /// them in `scope`. Branch changes compare with the repository's default
    /// branch (the desktop's preselected base).
    pub async fn chat_changes(&self, chat_id: String, scope: ChatChangesScope) -> CoreResult<ChatChanges> {
        let workspace = self.client.workspace();
        let row = workspace
            .session(&chat_id)
            .ok_or_else(|| CoreError::NotFound { message: "This chat is gone.".into() })?;
        let cwd = row
            .cwd
            .clone()
            .filter(|c| !c.is_empty())
            .ok_or_else(|| CoreError::InvalidArgument { message: "This chat has no folder.".into() })?;
        let (device_id, branch) = (row.device_id.clone(), row.branch.clone());
        drop(workspace);
        let client = self.client.clone();
        on_runtime(async move {
            let (mode, base) = match &scope {
                ChatChangesScope::Uncommitted => ("workingTree", None),
                ChatChangesScope::LatestTurn => ("turn", None),
                ChatChangesScope::Turn { .. } | ChatChangesScope::Commit { .. } => ("", None),
                ChatChangesScope::Branch => {
                    let branches = client.list_branches(&device_id, &cwd).await?;
                    let base = default_base_ref(&branches, branch.as_deref()).ok_or_else(|| {
                        commutator_client::ClientError::HostError("This repository has no branch to compare with.".into())
                    })?;
                    ("branch", Some(base))
                }
            };
            let diff: commutator_proto::CheckoutDiff = match scope {
                ChatChangesScope::Turn { from, to } => {
                    let params = serde_json::to_value(commutator_proto::checkpoints::GetCheckpointDiffRequest {
                        chat_id: chat_id.clone(),
                        from,
                        to: Some(to),
                    })
                    .unwrap_or_default();
                    client.host_request(&device_id, methods::GET_CHECKPOINT_DIFF, params).await?
                }
                ChatChangesScope::Commit { sha } => {
                    let params = serde_json::json!({ "cwd": cwd, "mode": "commit", "chatId": chat_id, "commitSha": sha });
                    client.host_request(&device_id, methods::GET_CHECKOUT_DIFF, params).await?
                }
                _ => client.checkout_diff(&device_id, &cwd, mode, &chat_id, base.as_deref()).await?,
            };
            let mut files = parse_patch(&diff.patch);
            merge_checkout_file_summaries(&mut files, &diff.files);
            files.iter_mut().for_each(highlight);
            Ok(ChatChanges {
                files,
                additions: diff.additions,
                deletions: diff.deletions,
                truncated: diff.truncated,
                base,
                checkout_id: diff.checkout_id,
            })
        })
        .await
    }

    /// The chat's finished turns that changed something, newest first (the
    /// desktop's Turns › submenu). A chat outside git, or an older host, has none.
    pub async fn chat_turns(&self, chat_id: String) -> CoreResult<Vec<ChatTurn>> {
        let device_id = self.chat_device(&chat_id)?;
        // Each turn reads as the message that started it, when the chat is open.
        let (sent_ms, prompts): (Vec<i64>, Vec<String>) = self
            .client
            .session(&chat_id)
            .map(|session| {
                let snap = session.snapshot();
                snap.entries[..snap.transcript_len]
                    .iter()
                    .filter(|e| e.message.role == commutator_client::MessageRole::User)
                    .map(|e| (e.message.created_at, user_text(&e.message.parts)))
                    .unzip()
            })
            .unwrap_or_default();
        let client = self.client.clone();
        let params = serde_json::json!({ "chatId": chat_id });
        let response: Option<ListCheckpointsResponse> = on_runtime(async move {
            Ok(client.host_request(&device_id, methods::LIST_CHECKPOINTS, params).await.ok())
        })
        .await?;
        let mut turns = turn_ranges(&response.map(|r| r.checkpoints).unwrap_or_default());
        turns.retain(|t| !t.unchanged);
        turns.reverse();
        Ok(turns
            .into_iter()
            .map(|t| ChatTurn {
                label: prompt_ix(&t, &sent_ms)
                    .and_then(|ix| prompts[ix].lines().find(|l| !l.trim().is_empty()))
                    .map(|l| l.trim().to_owned())
                    .unwrap_or_else(|| format!("Turn {}", t.turn)),
                turn: t.turn,
                from: t.from,
                to: t.to,
                ended_ms: t.ended_ms,
            })
            .collect())
    }

    /// The chat checkout's latest commits, newest first (the desktop's Commits › submenu).
    pub async fn chat_commits(&self, chat_id: String) -> CoreResult<Vec<ChatCommit>> {
        let device_id = self.chat_device(&chat_id)?;
        let cwd = self
            .client
            .workspace()
            .session(&chat_id)
            .and_then(|row| row.cwd.clone())
            .filter(|c| !c.is_empty())
            .ok_or_else(|| CoreError::InvalidArgument { message: "This chat has no folder.".into() })?;
        let client = self.client.clone();
        let params = serde_json::json!({ "cwd": cwd, "cursor": 0, "limit": MENU_COMMITS });
        let page: commutator_proto::GitHistoryPage =
            on_runtime(async move { client.host_request(&device_id, methods::LIST_GIT_HISTORY, params).await }).await?;
        Ok(page
            .commits
            .into_iter()
            .map(|c| ChatCommit {
                authored_ms: chrono::DateTime::parse_from_rfc3339(&c.authored_at)
                    .map(|at| at.timestamp_millis())
                    .unwrap_or(0),
                sha: c.sha,
                subject: c.subject,
            })
            .collect())
    }

    /// Approve, merge, mark ready, close or reopen. A refusal is a
    /// `HostError` carrying GitHub's reason; read the detail again after.
    pub async fn act_on_pull_request(
        &self,
        device_id: String,
        url: String,
        action: PullRequestAction,
    ) -> CoreResult<()> {
        let client = self.client.clone();
        let params = action_params(action);
        on_runtime(async move { client.act_on_pull_request(&device_id, &url, params).await }).await
    }

    /// A comment on the conversation.
    pub async fn comment_on_pull_request(
        &self,
        device_id: String,
        url: String,
        body: String,
    ) -> CoreResult<()> {
        let client = self.client.clone();
        on_runtime(async move { client.comment_on_pull_request(&device_id, &url, &body).await })
            .await
    }

    /// One file of the pull request at `rev` (its head for a new image, its
    /// base for a deleted one), raw: an image's preview in the diff.
    pub async fn pull_request_file(&self, device_id: String, url: String, path: String, rev: String) -> CoreResult<Vec<u8>> {
        let client = self.client.clone();
        on_runtime(async move { client.pull_request_file(&device_id, &url, &path, &rev).await }).await
    }

    /// An image in a chat's checkout as it is now (its diff's new side), by
    /// the `checkout_id` its [`ChatChanges`] named.
    pub async fn chat_changes_image(&self, chat_id: String, checkout_id: String, path: String) -> CoreResult<Vec<u8>> {
        let workspace = self.client.workspace();
        let device_id = workspace
            .session(&chat_id)
            .ok_or_else(|| CoreError::NotFound { message: "This chat is gone.".into() })?
            .device_id
            .clone();
        drop(workspace);
        let client = self.client.clone();
        let target = commutator_proto::WorkspaceTarget { chat_id: Some(chat_id), space_id: None, checkout_path: None };
        on_runtime(async move { client.checkout_image(&device_id, &target, &checkout_id, &path).await }).await
    }

    /// A review comment on one line of `path` in the patch read at
    /// `head_ref_oid`: a removed line on the old side, any other on the new.
    pub async fn comment_on_pull_request_line(
        &self,
        device_id: String,
        url: String,
        head_ref_oid: String,
        path: String,
        line: PullRequestDiffLine,
        body: String,
    ) -> CoreResult<()> {
        let (number, side) = match line.kind {
            PullRequestDiffLineKind::Removed => (line.old_line, "LEFT"),
            _ => (line.new_line, "RIGHT"),
        };
        let number = number.ok_or_else(|| CoreError::InvalidArgument { message: "That line can't take a comment.".into() })?;
        let client = self.client.clone();
        on_runtime(async move {
            client
                .comment_on_pull_request_line(&device_id, &url, &head_ref_oid, &path, number, side, &body)
                .await
        })
        .await
    }
}

fn action_params(action: PullRequestAction) -> serde_json::Value {
    use serde_json::json;
    match action {
        PullRequestAction::Approve => json!({"action": "approve"}),
        PullRequestAction::Merge { method } => json!({"action": "merge", "method": match method {
            PullRequestMergeMethod::Merge => "merge",
            PullRequestMergeMethod::Squash => "squash",
            PullRequestMergeMethod::Rebase => "rebase",
        }}),
        PullRequestAction::EnableAutoMerge => {
            json!({"action": "merge", "method": "squash", "auto": true})
        }
        PullRequestAction::DisableAutoMerge => json!({"action": "disableAutoMerge"}),
        PullRequestAction::Ready => json!({"action": "ready"}),
        PullRequestAction::Draft => json!({"action": "draft"}),
        PullRequestAction::Close => json!({"action": "close"}),
        PullRequestAction::Reopen => json!({"action": "reopen"}),
    }
}

/// RFC 3339 to epoch ms; 0 when absent or unreadable.
fn ms(at: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(at).map_or(0, |t| t.timestamp_millis())
}

fn person(actor: &commutator_proto::ChangeRequestActor, provider: &str) -> PullRequestPerson {
    PullRequestPerson {
        login: actor.login.clone(),
        name: actor.name.clone(),
        avatar_url: actor.avatar(provider),
    }
}

/// `owner/repo` (GitLab: `group/sub/project`) from the request's url.
fn repository(url: &str) -> String {
    let path = url
        .split_once("://")
        .map_or(url, |(_, rest)| rest)
        .split_once('/')
        .map_or("", |(_, path)| path);
    let end = ["/-/merge_requests/", "/pull/", "/merge_requests/"]
        .iter()
        .find_map(|marker| path.find(marker))
        .unwrap_or(path.len());
    path[..end].to_owned()
}

fn detail(d: &ChangeRequestDetail) -> PullRequestDetail {
    let provider = if d.url.contains("/-/merge_requests/") || d.url.contains("gitlab") {
        "gitlab"
    } else {
        "github"
    };
    let state = match d.state.to_ascii_uppercase().as_str() {
        "MERGED" => PullRequestState::Merged,
        "CLOSED" => PullRequestState::Closed,
        _ => PullRequestState::Open,
    };
    let review = match d.review_decision.to_ascii_uppercase().as_str() {
        "APPROVED" => PullRequestReview::Approved,
        "CHANGES_REQUESTED" => PullRequestReview::ChangesRequested,
        "REVIEW_REQUIRED" => PullRequestReview::ReviewRequired,
        _ => PullRequestReview::None,
    };
    let mergeable = match d.mergeable.to_ascii_uppercase().as_str() {
        "MERGEABLE" => PullRequestMergeable::Mergeable,
        "CONFLICTING" => PullRequestMergeable::Conflicting,
        _ => PullRequestMergeable::Unknown,
    };
    // The rollup, else the host's own count (older engines send no rollup).
    let ci_state = if d.status_check_rollup.is_empty() {
        d.ci.state
    } else {
        ChangeRequestCi::from_checks(&d.status_check_rollup).state
    };
    let assessment = commutator_proto::change_request_assessment::Facts::from_detail(d).assess();
    let status = assessment
        .blockers
        .iter()
        .map(|b| b.label())
        .chain(assessment.attention.iter().map(|r| r.label()))
        .collect::<Vec<_>>()
        .join(" · ");
    let open = state == PullRequestState::Open;
    let authored = d.viewer_did_author == Some(true);
    let conflicting = mergeable == PullRequestMergeable::Conflicting;
    let auto_merge = d.auto_merge_request.is_some();
    PullRequestDetail {
        url: d.url.clone(),
        repository: repository(&d.url),
        provider: provider.into(),
        number: d.number,
        title: d.title.split_whitespace().collect::<Vec<_>>().join(" "),
        body: d.body.trim().to_owned(),
        author: person(&d.author, provider),
        state,
        is_draft: d.is_draft,
        base_branch: d.base_ref_name.clone(),
        head_branch: d.head_ref_name.clone(),
        base_ref_oid: d.base_ref_oid.clone(),
        head_ref_oid: d.head_ref_oid.clone(),
        additions: d.additions,
        deletions: d.deletions,
        created_at_ms: ms(&d.created_at),
        updated_at_ms: ms(&d.updated_at),
        merged_at_ms: (!d.merged_at.is_empty()).then(|| ms(&d.merged_at)),
        closed_at_ms: (!d.closed_at.is_empty()).then(|| ms(&d.closed_at)),
        review,
        mergeable,
        ci: match ci_state {
            CiState::Passed => PullRequestCi::Passed,
            CiState::Pending => PullRequestCi::Pending,
            CiState::Failed => PullRequestCi::Failed,
            CiState::NoChecks | CiState::Skipped | CiState::Unknown => PullRequestCi::None,
        },
        status,
        labels: d
            .labels
            .iter()
            .map(|l| PullRequestLabel {
                name: l.name.clone(),
                color: l.color.clone(),
            })
            .collect(),
        reviewers: d.review_requests.iter().map(|a| person(a, provider)).collect(),
        review_people: review_people(d, provider),
        assignees: d.assignees.iter().map(|a| person(a, provider)).collect(),
        files: d
            .files
            .iter()
            .map(|f| PullRequestFileStat {
                path: f.path.clone(),
                additions: f.additions,
                deletions: f.deletions,
            })
            .collect(),
        checks: d
            .status_check_rollup
            .iter()
            .map(|c| {
                let status = check_status(c);
                PullRequestCheck {
                    name: if c.name.is_empty() { c.context.clone() } else { c.name.clone() },
                    state: if check_failed(&status) {
                        PullRequestCheckState::Failed
                    } else if status == "SUCCESS" {
                        PullRequestCheckState::Passed
                    } else if matches!(status.as_str(), "SKIPPED" | "NEUTRAL") {
                        PullRequestCheckState::Skipped
                    } else {
                        PullRequestCheckState::Pending
                    },
                    status,
                    url: if c.details_url.is_empty() {
                        c.target_url.clone()
                    } else {
                        c.details_url.clone()
                    },
                }
            })
            .collect(),
        timeline: timeline(d, provider),
        commit_count: d.commits.len() as u64,
        auto_merge,
        actions: PullRequestActions {
            approve: open && !d.is_draft && !authored,
            merge: open && !d.is_draft && !conflicting,
            enable_auto_merge: open && !d.is_draft && !auto_merge,
            disable_auto_merge: open && auto_merge,
            ready: open && d.is_draft,
            draft: open && !d.is_draft,
            close: open,
            reopen: state == PullRequestState::Closed,
            comment: true,
        },
    }
}

/// Comments, reviews, threads and commits on one line of time, oldest first.
/// Requested reviewers first (a re-request outranks an older verdict), then
/// each other reviewer's latest approval, change request or comment; the
/// author's own replies aren't verdicts.
fn review_people(d: &ChangeRequestDetail, provider: &str) -> Vec<PullRequestReviewer> {
    use PullRequestReviewerState as S;
    let mut out: Vec<PullRequestReviewer> = d
        .review_requests
        .iter()
        .map(|a| PullRequestReviewer { person: person(a, provider), state: S::Requested })
        .collect();
    let mut reviews: Vec<_> = d.reviews.iter().filter(|r| r.author.login != d.author.login).collect();
    reviews.sort_by(|a, b| a.submitted_at.cmp(&b.submitted_at));
    for r in reviews {
        let state = match r.state.as_str() {
            "APPROVED" => S::Approved,
            "CHANGES_REQUESTED" => S::ChangesRequested,
            "COMMENTED" => S::Commented,
            _ => continue,
        };
        match out.iter_mut().find(|p| p.person.login == r.author.login) {
            Some(p) if p.state == S::Requested => {}
            // A comment doesn't take back an approval or a change request.
            Some(p) if state == S::Commented && p.state != S::Commented => {}
            Some(p) => p.state = state,
            None => out.push(PullRequestReviewer { person: person(&r.author, provider), state }),
        }
    }
    out
}

fn timeline(d: &ChangeRequestDetail, provider: &str) -> Vec<PullRequestEvent> {
    let viewer = d.viewer_login.as_deref().unwrap_or("");
    let mine = |c: &commutator_proto::ChangeRequestComment| {
        c.viewer_did_author || (!viewer.is_empty() && c.author.login == viewer)
    };
    let event = |kind, c: &commutator_proto::ChangeRequestComment| PullRequestEvent {
        kind,
        author: person(&c.author, provider),
        body: c.body.trim().to_owned(),
        at_ms: ms(if c.submitted_at.is_empty() { &c.created_at } else { &c.submitted_at }),
        url: c.url.clone(),
        detail: String::new(),
        resolved: false,
        outdated: false,
        replies: Vec::new(),
        mine: mine(c),
    };
    let mut events: Vec<PullRequestEvent> = Vec::new();
    events.extend(d.comments.iter().map(|c| event(PullRequestEventKind::Comment, c)));
    for review in &d.reviews {
        let kind = match review.state.to_ascii_uppercase().as_str() {
            "APPROVED" => PullRequestEventKind::Approved,
            "CHANGES_REQUESTED" => PullRequestEventKind::ChangesRequested,
            // A review that only carries its line comments shows as its threads.
            _ if review.body.trim().is_empty() => continue,
            _ => PullRequestEventKind::Reviewed,
        };
        events.push(event(kind, review));
    }
    for thread in d.review_threads.iter().flatten() {
        let Some((first, rest)) = thread.comments.split_first() else {
            continue;
        };
        let mut e = event(PullRequestEventKind::Thread, first);
        let line = thread.line.or(thread.original_line);
        e.detail = match line {
            Some(line) => format!("{}:{line}", thread.path),
            None => thread.path.clone(),
        };
        e.resolved = thread.is_resolved;
        e.outdated = thread.is_outdated;
        e.replies = rest
            .iter()
            .map(|c| PullRequestReply {
                author: person(&c.author, provider),
                body: c.body.trim().to_owned(),
                at_ms: ms(if c.submitted_at.is_empty() { &c.created_at } else { &c.submitted_at }),
            })
            .collect();
        events.push(e);
    }
    for commit in &d.commits {
        let author = commit.authors.first().cloned().unwrap_or_default();
        events.push(PullRequestEvent {
            kind: PullRequestEventKind::Commit,
            mine: !viewer.is_empty() && author.login == viewer,
            author: person(&author, provider),
            body: commit.message_headline.clone(),
            at_ms: ms(&commit.committed_date),
            url: String::new(),
            detail: commit.oid.chars().take(7).collect(),
            resolved: false,
            outdated: false,
            replies: Vec::new(),
        });
    }
    // Stable: same-instant events keep comments, reviews, threads, commits order.
    events.sort_by_key(|e| e.at_ms);
    events
}

/// `git diff`'s unified output, file by file.
fn parse_patch(patch: &str) -> Vec<PullRequestDiffFile> {
    let mut files: Vec<PullRequestDiffFile> = Vec::new();
    let (mut old_no, mut new_no) = (0u32, 0u32);
    // Inside a hunk: `---`/`+++` are lines then, not headers.
    let mut in_hunk = false;
    for line in patch.lines() {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            in_hunk = false;
            let path = rest
                .rsplit_once(" b/")
                .map_or(rest, |(_, b)| b)
                .to_owned();
            files.push(PullRequestDiffFile {
                path,
                old_path: String::new(),
                status: PullRequestFileStatus::Modified,
                additions: 0,
                deletions: 0,
                binary: false,
                image: false,
                lines: Vec::new(),
                truncated: false,
            });
            continue;
        }
        let Some(file) = files.last_mut() else { continue };
        if let Some(header) = line.strip_prefix("@@") {
            in_hunk = true;
            // `@@ -a,b +c,d @@ …`
            let mut parts = header.split_whitespace();
            let start = |p: Option<&str>, sign: char| {
                p.and_then(|p| p.strip_prefix(sign))
                    .and_then(|p| p.split(',').next())
                    .and_then(|n| n.parse().ok())
                    .unwrap_or(0)
            };
            old_no = start(parts.next(), '-');
            new_no = start(parts.next(), '+');
            push(file, PullRequestDiffLineKind::Hunk, None, None, line);
            continue;
        }
        if !in_hunk {
            if line.starts_with("new file mode") {
                file.status = PullRequestFileStatus::Added;
            } else if line.starts_with("deleted file mode") {
                file.status = PullRequestFileStatus::Deleted;
            } else if let Some(from) = line.strip_prefix("rename from ") {
                file.status = PullRequestFileStatus::Renamed;
                file.old_path = from.to_owned();
            } else if let Some(to) = line.strip_prefix("rename to ") {
                file.path = to.to_owned();
            } else if line.starts_with("Binary files ") || line == "GIT binary patch" {
                file.binary = true;
            } else if let Some(to) = line.strip_prefix("+++ b/") {
                file.path = to.to_owned();
            }
            continue;
        }
        match line.as_bytes().first() {
            Some(b'+') => {
                file.additions += 1;
                push(file, PullRequestDiffLineKind::Added, None, Some(new_no), &line[1..]);
                new_no += 1;
            }
            Some(b'-') => {
                file.deletions += 1;
                push(file, PullRequestDiffLineKind::Removed, Some(old_no), None, &line[1..]);
                old_no += 1;
            }
            Some(b'\\') => {} // "\ No newline at end of file"
            _ => {
                let text = line.strip_prefix(' ').unwrap_or(line);
                push(file, PullRequestDiffLineKind::Context, Some(old_no), Some(new_no), text);
                old_no += 1;
                new_no += 1;
            }
        }
    }
    for file in &mut files {
        file.image = is_previewable_image_path(&file.path);
    }
    files
}

pub(super) fn is_previewable_image_path(path: &str) -> bool {
    let ext = path
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .unwrap_or_default();
    matches!(
        ext.as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "heic" | "ico" | "tif" | "tiff"
    )
}

/// The textual patch omits binary files, so include the checkout's summaries
/// when presenting Chat Changes on mobile as well.
fn merge_checkout_file_summaries(
    files: &mut Vec<PullRequestDiffFile>,
    summaries: &[commutator_proto::DiffFileSummary],
) {
    for summary in summaries {
        let status = match summary.status.as_str() {
            "added" => PullRequestFileStatus::Added,
            "deleted" => PullRequestFileStatus::Deleted,
            "renamed" | "copied" => PullRequestFileStatus::Renamed,
            _ => PullRequestFileStatus::Modified,
        };
        if let Some(file) = files.iter_mut().find(|file| file.path == summary.path) {
            file.old_path = summary.old_path.clone().unwrap_or_else(|| file.old_path.clone());
            file.status = status;
            file.additions = u64::from(summary.additions);
            file.deletions = u64::from(summary.deletions);
            file.binary |= summary.binary;
            file.image = is_previewable_image_path(&file.path);
        } else {
            files.push(PullRequestDiffFile {
                path: summary.path.clone(),
                old_path: summary.old_path.clone().unwrap_or_default(),
                status,
                additions: u64::from(summary.additions),
                deletions: u64::from(summary.deletions),
                binary: summary.binary,
                image: is_previewable_image_path(&summary.path),
                lines: Vec::new(),
                truncated: false,
            });
        }
    }
}

pub(super) fn push(
    file: &mut PullRequestDiffFile,
    kind: PullRequestDiffLineKind,
    old_line: Option<u32>,
    new_line: Option<u32>,
    text: &str,
) {
    if file.lines.len() >= MAX_FILE_LINES {
        file.truncated = true;
        return;
    }
    file.lines.push(PullRequestDiffLine {
        kind,
        old_line,
        new_line,
        text: text.replace('\t', "    "),
        spans: Vec::new(),
    });
}

/// Colours a file's lines by its path's language: the new side (context and
/// added lines) as one source, the old side (context and removed) as another,
/// so each reads as code tree-sitter can parse.
// ponytail: hunks are glued together, so a gap between them can confuse a
// multi-line construct; reading the whole file is the upgrade.
pub(super) fn highlight(file: &mut PullRequestDiffFile) {
    use PullRequestDiffLineKind as K;
    if commutator_syntax::language_for_path(&file.path).is_none() {
        return;
    }
    for side in [K::Added, K::Removed] {
        let rows: Vec<usize> = (0..file.lines.len())
            .filter(|&i| matches!(file.lines[i].kind, K::Context) || file.lines[i].kind == side)
            .collect();
        if side == K::Removed && rows.iter().all(|&i| file.lines[i].kind == K::Context) {
            continue; // Nothing removed: the new side coloured the context.
        }
        let source = rows.iter().map(|&i| file.lines[i].text.as_str()).collect::<Vec<_>>().join("\n");
        let Ok(doc) = commutator_syntax::highlight(commutator_syntax::HighlightRequest {
            source: &source,
            path: Some(&file.path),
            fence_tag: None,
        }) else {
            return;
        };
        for (&i, spans) in rows.iter().zip(&doc.lines) {
            let line = &mut file.lines[i];
            // Context lines take the new side's colours only.
            if side == K::Removed && line.kind == K::Context {
                continue;
            }
            let text = &line.text;
            let utf16 = |b: usize| text.get(..b).map(|t| t.encode_utf16().count() as u32);
            let mut cursor = 0usize;
            for span in spans {
                // Nested captures: the parent already covers them.
                if span.range.start < cursor {
                    continue;
                }
                let (Some(start), Some(end)) = (utf16(span.range.start), utf16(span.range.end)) else { continue };
                cursor = span.range.end;
                line.spans.push(PullRequestDiffSpan { start, end, color: crate::layout::syntax_color(span.kind) });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_patch_parses_into_files_with_numbered_lines() {
        let patch = "\
diff --git a/src/a.rs b/src/a.rs
index 1..2 100644
--- a/src/a.rs
+++ b/src/a.rs
@@ -10,3 +10,3 @@ fn main() {
 keep
-old
+new
--- not a header
\\ No newline at end of file
diff --git a/old.txt b/new.txt
similarity index 90%
rename from old.txt
rename to new.txt
diff --git a/img.png b/img.png
new file mode 100644
Binary files /dev/null and b/img.png differ
";
        let files = parse_patch(patch);
        assert_eq!(files.len(), 3);
        let a = &files[0];
        assert_eq!((a.path.as_str(), a.additions, a.deletions), ("src/a.rs", 1, 2));
        assert_eq!(a.lines[0].kind, PullRequestDiffLineKind::Hunk);
        assert_eq!((a.lines[1].old_line, a.lines[1].new_line), (Some(10), Some(10)));
        assert_eq!((a.lines[2].kind, a.lines[2].old_line), (PullRequestDiffLineKind::Removed, Some(11)));
        assert_eq!((a.lines[3].kind, a.lines[3].new_line), (PullRequestDiffLineKind::Added, Some(11)));
        assert_eq!(a.lines[4].text, "-- not a header");
        assert_eq!(files[1].status, PullRequestFileStatus::Renamed);
        assert_eq!((files[1].old_path.as_str(), files[1].path.as_str()), ("old.txt", "new.txt"));
        assert!(files[2].binary && files[2].image);
        assert!(!files[0].image);
        assert_eq!(files[2].status, PullRequestFileStatus::Added);
    }

    #[test]
    fn diff_lines_carry_syntax_colours_in_utf16() {
        let patch = "diff --git a/a.ts b/a.ts\n@@ -1,1 +1,1 @@\n-let a = 1;\n+const é = \"x\";\n";
        let mut files = parse_patch(patch);
        highlight(&mut files[0]);
        let added = &files[0].lines[2];
        assert!(added.spans.iter().any(|s| (s.start, s.end, s.color) == (0, 5, ColorRole::SyntaxKeyword)));
        // "é" is one UTF-16 unit, two UTF-8 bytes: the string starts at 10.
        assert!(added.spans.iter().any(|s| (s.start, s.end, s.color) == (10, 13, ColorRole::SyntaxString)));
        assert!(files[0].lines[1].spans.iter().any(|s| s.color == ColorRole::SyntaxKeyword));
    }

    #[test]
    fn reviewers_keep_their_latest_verdict() {
        let d: ChangeRequestDetail = serde_json::from_value(serde_json::json!({
            "url": "https://github.com/o/r/pull/7", "author": {"login": "me"},
            "reviewRequests": [{"login": "ann"}],
            "assignees": [{"login": "me"}],
            "reviews": [
                {"author": {"login": "bob"}, "state": "CHANGES_REQUESTED", "submittedAt": "2026-01-01T00:00:00Z"},
                {"author": {"login": "bob"}, "state": "APPROVED", "submittedAt": "2026-01-02T00:00:00Z"},
                {"author": {"login": "bob"}, "state": "COMMENTED", "submittedAt": "2026-01-03T00:00:00Z"},
                {"author": {"login": "ann"}, "state": "APPROVED", "submittedAt": "2026-01-01T00:00:00Z"},
                {"author": {"login": "me"}, "state": "COMMENTED", "submittedAt": "2026-01-01T00:00:00Z"},
            ],
        }))
        .unwrap();
        let people: Vec<_> = review_people(&d, "github").into_iter().map(|r| (r.person.login, r.state)).collect();
        assert_eq!(
            people,
            vec![("ann".into(), PullRequestReviewerState::Requested), ("bob".into(), PullRequestReviewerState::Approved)]
        );
        assert_eq!(detail(&d).assignees[0].login, "me");
    }

    #[test]
    fn the_detail_offers_what_the_desktop_menu_does() {
        let d: ChangeRequestDetail = serde_json::from_value(serde_json::json!({
            "url": "https://github.com/o/r/pull/7", "number": 7, "title": "T",
            "state": "OPEN", "isDraft": true, "mergeable": "MERGEABLE",
            "viewerDidAuthor": true, "createdAt": "2026-01-01T00:00:00Z",
            "comments": [{"author": {"login": "a"}, "body": "late", "createdAt": "2026-01-03T00:00:00Z"}],
            "reviews": [
                {"author": {"login": "b"}, "state": "APPROVED", "submittedAt": "2026-01-02T00:00:00Z"},
                {"author": {"login": "b"}, "state": "COMMENTED", "body": " ", "submittedAt": "2026-01-02T00:00:00Z"}
            ],
        }))
        .unwrap();
        let p = detail(&d);
        assert_eq!(p.repository, "o/r");
        assert!(p.actions.ready && !p.actions.approve && !p.actions.merge && p.actions.close);
        let kinds: Vec<_> = p.timeline.iter().map(|e| e.kind).collect();
        assert_eq!(kinds, [PullRequestEventKind::Approved, PullRequestEventKind::Comment]);
    }
}
