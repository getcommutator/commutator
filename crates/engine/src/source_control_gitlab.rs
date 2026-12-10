//! GitLab merge requests for the pull request lists, through `glab api`
//! (the GitLab CLI, signed in on this device) — GitHub's `gh` counterpart.

use chrono::{DateTime, Utc};
use commutator_proto::change_request_assessment::{ChangeRequestCi, CiState};
use commutator_proto::{
    ChangeRequestActor, ChangeRequestAutoMerge, ChangeRequestCheck, ChangeRequestComment,
    ChangeRequestCommit, ChangeRequestDetail, ChangeRequestFile, ChangeRequestFilter,
    ChangeRequestLabel, ChangeRequestListItem, ChangeRequestMergeability, ChangeRequestPage,
    ChangeRequestReviewDecision, ChangeRequestReviewThread, ChangeRequestSignals,
    ChangeRequestState, ChangeRequestStateFilter, ChangeRequestSummary,
};
use serde::Deserialize;

use super::{
    ChangeRequestError, GITHUB_OUTPUT_LIMIT, GITHUB_TIMEOUT, GitHubCli, ProcessRequest,
    classify_run_error, host_from_authority,
};

/// A GitLab project: its host and full path (`group/sub/project`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitLabProject {
    pub host: String,
    pub path: String,
}

/// The project behind a non-GitHub remote, nested groups included.
pub fn parse_remote(remote_url: &str) -> Option<GitLabProject> {
    let remote_url = remote_url.trim();
    let (authority, path) = match remote_url.split_once("://") {
        Some((scheme, rest)) => {
            if !matches!(
                scheme.to_ascii_lowercase().as_str(),
                "ssh" | "http" | "https"
            ) {
                return None;
            }
            rest.split_once('/')?
        }
        None => {
            let (authority, path) = remote_url.split_once(':')?;
            if authority.contains('/') || path.starts_with('/') {
                return None;
            }
            (authority, path)
        }
    };
    let host = host_from_authority(authority)?.to_ascii_lowercase();
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let valid = path.split('/').count() >= 2
        && path.split('/').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        });
    (valid && host != "github.com").then(|| GitLabProject {
        host,
        path: path.to_owned(),
    })
}

/// One page of a project's merge requests in `$state`, most recently updated
/// first, with what the board shows of each — as Shepherd's list asks it.
const MERGE_REQUESTS: &str = "query($path: ID!, $state: MergeRequestState, $after: String, $author: String, $reviewer: String) {
  currentUser { username }
  project(fullPath: $path) {
    mergeRequests(state: $state, first: 50, after: $after, sort: UPDATED_DESC, authorUsername: $author, reviewerUsername: $reviewer) {
      count
      pageInfo { hasNextPage endCursor }
      nodes {
        iid title webUrl state draft createdAt updatedAt approved conflicts detailedMergeStatus diffHeadSha sourceBranch
        author { username name avatarUrl }
        labels { nodes { title color } }
        reviewers { nodes { username mergeRequestInteraction { reviewState } } }
        headPipeline { status jobs { count } }
        diffStatsSummary { additions deletions fileCount }
      }
    }
  }
}";

/// A branch's merge requests, newest first: the checkout watch's question
/// (`gh pr list --head`'s counterpart).
const BRANCH_MERGE_REQUESTS: &str = "query($path: ID!, $branch: String!) {
  currentUser { username }
  project(fullPath: $path) {
    mergeRequests(sourceBranches: [$branch], state: all, first: 5, sort: UPDATED_DESC) {
      nodes {
        iid title webUrl state draft createdAt updatedAt approved conflicts detailedMergeStatus diffHeadSha sourceBranch targetBranch
        author { username name avatarUrl }
        reviewers { nodes { username mergeRequestInteraction { reviewState } } }
        headPipeline { status jobs { count } }
        diffStatsSummary { additions deletions fileCount }
      }
    }
  }
}";

#[derive(Deserialize)]
struct Graphql<T> {
    data: Option<T>,
    #[serde(default)]
    errors: Vec<serde_json::Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListData {
    current_user: Option<User>,
    project: Option<Project>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Project {
    merge_requests: Connection<MergeRequest>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Connection<T> {
    #[serde(default)]
    count: Option<u64>,
    #[serde(default)]
    page_info: Option<PageInfo>,
    nodes: Vec<T>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageInfo {
    has_next_page: bool,
    end_cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MergeRequest {
    iid: String,
    title: String,
    web_url: String,
    #[serde(default)]
    state: String,
    #[serde(default)]
    source_branch: String,
    #[serde(default)]
    target_branch: String,
    #[serde(default)]
    labels: Option<Connection<Label>>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    author: Option<User>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    #[serde(default)]
    approved: bool,
    #[serde(default)]
    conflicts: bool,
    #[serde(default)]
    detailed_merge_status: Option<String>,
    #[serde(default)]
    diff_head_sha: Option<String>,
    #[serde(default)]
    reviewers: Option<Connection<Reviewer>>,
    #[serde(default)]
    head_pipeline: Option<Pipeline>,
    #[serde(default)]
    diff_stats_summary: Option<Stats>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct User {
    username: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    avatar_url: Option<String>,
}

#[derive(Deserialize)]
struct Label {
    title: String,
    #[serde(default)]
    color: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Reviewer {
    username: String,
    #[serde(default)]
    merge_request_interaction: Option<Interaction>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Interaction {
    #[serde(default)]
    review_state: Option<String>,
}

#[derive(Deserialize)]
struct Pipeline {
    status: String,
    #[serde(default)]
    jobs: Option<Count>,
}

#[derive(Deserialize)]
struct Count {
    #[serde(default)]
    count: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stats {
    additions: u64,
    deletions: u64,
    #[serde(default)]
    file_count: u64,
}

impl GitHubCli {
    /// Whether `project`'s host is a GitLab this device can reach: named so,
    /// or signed in to with `glab`.
    /// The `glab auth status` answer is kept with the list requests (5 min).
    pub async fn is_gitlab(&self, project: &GitLabProject) -> bool {
        if project.host.contains("gitlab") {
            return true;
        }
        let request = glab_request(vec![
            "auth".into(),
            "status".into(),
            "--hostname".into(),
            project.host.clone(),
        ]);
        let runner = self.runner.clone();
        self.cached_pr_request(format!("gitlab:auth:{}", project.host), false, async move {
            let signed_in = runner.run(request).await.is_ok_and(|output| output.success);
            Ok(serde_json::Value::Bool(signed_in))
        })
        .await
        .is_ok_and(|value| value == serde_json::Value::Bool(true))
    }

    /// The open merge requests of `project`, cached as GitHub's list is: in
    /// memory (shared in-flight reads, 5 min; 15 s after a refresh) and the
    /// first page on disk, which `cached` answers whatever its age.
    pub async fn list_gitlab_page(
        &self,
        project: &GitLabProject,
        filter: ChangeRequestFilter,
        state: ChangeRequestStateFilter,
        after: Option<&str>,
        refresh: bool,
        cached: bool,
    ) -> Result<ChangeRequestPage, ChangeRequestError> {
        if after.is_some_and(|cursor| !super::valid_page_cursor(cursor)) {
            return Err(ChangeRequestError::Decode);
        }
        // ponytail: stored per host, not per glab account; key by the viewer if accounts get switched.
        let account = format!("gitlab:{}", project.host);
        let store = self.store.clone().filter(|_| after.is_none());
        if cached
            && !refresh
            && let Some(store) = &store
            && let Some(page) = store.load(&account, &project.path, filter, state).await
        {
            return Ok(page);
        }
        let github = self.clone();
        let fetched = project.clone();
        let cursor = after.map(str::to_owned);
        // ponytail: a GitLab 429 also pauses GitHub reads for 15 min (one shared rate-limit flag).
        let value = self
            .cached_pr_request(
                format!(
                    "gitlab:list:{}/{}:{filter:?}:{state:?}:{}",
                    project.host,
                    project.path.to_ascii_lowercase(),
                    after.unwrap_or_default()
                ),
                refresh,
                async move {
                    let page = github
                        .fetch_gitlab_page(&fetched, filter, state, cursor.as_deref())
                        .await?;
                    serde_json::to_value(page).map_err(|_| ChangeRequestError::Decode)
                },
            )
            .await?;
        let page: ChangeRequestPage =
            serde_json::from_value(value).map_err(|_| ChangeRequestError::Decode)?;
        if let Some(store) = store {
            store
                .save(&account, &project.path, filter, state, &page)
                .await;
        }
        Ok(page)
    }

    /// The signed-in `glab` user on `project`'s host, which Mine and
    /// Reviewing filter by; kept with the list requests (5 min).
    async fn gitlab_viewer(&self, project: &GitLabProject) -> Result<String, ChangeRequestError> {
        let github = self.clone();
        let project = project.clone();
        let key = format!("gitlab:viewer:{}", project.host);
        let value = self
            .cached_pr_request(key, false, async move {
                let data: ListData = github
                    .glab_graphql(&project, "query { currentUser { username } }", &[])
                    .await?;
                let me = data
                    .current_user
                    .ok_or(ChangeRequestError::Authentication)?;
                Ok(serde_json::Value::String(me.username))
            })
            .await?;
        value
            .as_str()
            .map(str::to_owned)
            .ok_or(ChangeRequestError::Decode)
    }

    async fn fetch_gitlab_page(
        &self,
        project: &GitLabProject,
        filter: ChangeRequestFilter,
        state: ChangeRequestStateFilter,
        after: Option<&str>,
    ) -> Result<ChangeRequestPage, ChangeRequestError> {
        let state = match state {
            ChangeRequestStateFilter::Open => "opened",
            ChangeRequestStateFilter::Merged => "merged",
            ChangeRequestStateFilter::Closed => "closed",
            ChangeRequestStateFilter::All => "all",
        };
        let mut vars = vec![("path", project.path.clone()), ("state", state.to_owned())];
        if let Some(after) = after {
            vars.push(("after", after.to_owned()));
        }
        match filter {
            ChangeRequestFilter::Authored => {
                vars.push(("author", self.gitlab_viewer(project).await?))
            }
            ChangeRequestFilter::Reviewing => {
                vars.push(("reviewer", self.gitlab_viewer(project).await?))
            }
            ChangeRequestFilter::All => {}
        }
        let data: ListData = self.glab_graphql(project, MERGE_REQUESTS, &vars).await?;
        page(project, data)
    }

    /// The merge request of a checkout's branch: the open one, else the
    /// latest. Asked fresh each time; the checkout watch keeps its own TTL.
    pub async fn find_gitlab_for_branch(
        &self,
        project: &GitLabProject,
        branches: &[String],
    ) -> Result<Option<ChangeRequestSummary>, ChangeRequestError> {
        for branch in branches {
            let vars = [("path", project.path.clone()), ("branch", branch.clone())];
            let data: ListData = self
                .glab_graphql(project, BRANCH_MERGE_REQUESTS, &vars)
                .await?;
            if let Some(found) = branch_summary(project, data)? {
                return Ok(Some(found));
            }
        }
        Ok(None)
    }

    async fn glab_graphql<T: serde::de::DeserializeOwned>(
        &self,
        project: &GitLabProject,
        query: &str,
        vars: &[(&str, String)],
    ) -> Result<T, ChangeRequestError> {
        let mut args: Vec<String> = vec![
            "api".into(),
            "graphql".into(),
            "--hostname".into(),
            project.host.clone(),
            "-f".into(),
            format!("query={query}"),
        ];
        for (name, value) in vars {
            args.extend(["-f".into(), format!("{name}={value}")]);
        }
        let response: Graphql<T> = self.glab_json(args).await?;
        if !response.errors.is_empty() {
            return Err(ChangeRequestError::CommandFailed);
        }
        response.data.ok_or(ChangeRequestError::Decode)
    }

    async fn glab_json<T: serde::de::DeserializeOwned>(
        &self,
        args: Vec<String>,
    ) -> Result<T, ChangeRequestError> {
        let request = glab_request(args);
        let output = self.runner.run(request).await.map_err(classify_run_error)?;
        if !output.success {
            return Err(classify_failure(&output.stderr));
        }
        if output.stdout_truncated {
            return Err(ChangeRequestError::Decode);
        }
        serde_json::from_slice(&output.stdout).map_err(|_| ChangeRequestError::Decode)
    }
}

fn glab_request(args: Vec<String>) -> ProcessRequest {
    ProcessRequest {
        program: "glab".into(),
        args,
        stdin: None,
        cwd: None,
        env: vec![("NO_PROMPT".into(), "1".into())],
        timeout: GITHUB_TIMEOUT,
        output_limit: GITHUB_OUTPUT_LIMIT,
    }
}

fn classify_failure(stderr: &[u8]) -> ChangeRequestError {
    let stderr = String::from_utf8_lossy(stderr).to_ascii_lowercase();
    if stderr.contains("429") || stderr.contains("rate limit") {
        ChangeRequestError::RateLimited
    } else if stderr.contains("401")
        || stderr.contains("unauthorized")
        || stderr.contains("glab auth login")
        || stderr.contains("not logged")
    {
        ChangeRequestError::Authentication
    } else {
        ChangeRequestError::CommandFailed
    }
}

/// The board's page from a `MERGE_REQUESTS` answer.
fn page(project: &GitLabProject, data: ListData) -> Result<ChangeRequestPage, ChangeRequestError> {
    // No project: it doesn't exist, or this account can't see it.
    let requests = data
        .project
        .ok_or(ChangeRequestError::UnsupportedRepository)?
        .merge_requests;
    let me = data.current_user.map(|user| user.username);
    let next_cursor = requests
        .page_info
        .filter(|info| info.has_next_page)
        .and_then(|info| info.end_cursor);
    Ok(ChangeRequestPage {
        items: requests
            .nodes
            .into_iter()
            .filter_map(|mr| item(project, me.as_deref(), mr))
            .collect(),
        next_cursor,
        total_count: requests.count,
        fetched_at: Some(Utc::now()),
    })
}

/// The open merge request of a `BRANCH_MERGE_REQUESTS` answer, else its
/// latest, as a checkout's summary.
fn branch_summary(
    project: &GitLabProject,
    data: ListData,
) -> Result<Option<ChangeRequestSummary>, ChangeRequestError> {
    let mut nodes = data
        .project
        .ok_or(ChangeRequestError::UnsupportedRepository)?
        .merge_requests
        .nodes;
    let me = data.current_user.map(|user| user.username);
    let pick = nodes
        .iter()
        .position(|mr| mr.state == "opened")
        .unwrap_or(0);
    if nodes.is_empty() {
        return Ok(None);
    }
    let mr = nodes.swap_remove(pick);
    let base_ref = mr.target_branch.clone();
    let Some(item) = item(project, me.as_deref(), mr) else {
        return Ok(None);
    };
    let open = item.state == ChangeRequestState::Open;
    Ok(Some(ChangeRequestSummary {
        provider: item.provider,
        number: item.number,
        title: item.title,
        url: item.url,
        state: item.state,
        base_ref,
        head_ref: item.head_ref_name,
        signals: open.then(|| ChangeRequestSignals {
            review_decision: item.review_decision,
            review_requested_of_viewer: item.viewer_review_requested,
            ci: item.ci.state,
            additions: item.additions,
            deletions: item.deletions,
            changed_files: item.changed_files,
        }),
    }))
}

fn item(
    project: &GitLabProject,
    me: Option<&str>,
    mr: MergeRequest,
) -> Option<ChangeRequestListItem> {
    let (author, author_name, avatar) = mr
        .author
        .map(|a| {
            (
                a.username,
                a.name.unwrap_or_default(),
                a.avatar_url.unwrap_or_default(),
            )
        })
        .unwrap_or_default();
    // A self-hosted GitLab gives its own avatars as a path.
    let avatar = if avatar.starts_with('/') {
        format!("https://{}{avatar}", project.host)
    } else {
        avatar
    };
    let reviewers = mr.reviewers.map(|r| r.nodes).unwrap_or_default();
    let changes_requested = reviewers.iter().any(|r| {
        r.merge_request_interaction
            .as_ref()
            .and_then(|i| i.review_state.as_deref())
            == Some("REQUESTED_CHANGES")
    });
    let review_decision = if changes_requested {
        ChangeRequestReviewDecision::ChangesRequested
    } else if mr.approved {
        ChangeRequestReviewDecision::Approved
    } else if !reviewers.is_empty() {
        ChangeRequestReviewDecision::ReviewRequired
    } else {
        ChangeRequestReviewDecision::Unknown
    };
    let ci = match mr.head_pipeline {
        None => ChangeRequestCi {
            state: CiState::NoChecks,
            total_count: 0,
        },
        Some(pipeline) => ChangeRequestCi {
            state: match pipeline.status.as_str() {
                "SUCCESS" => CiState::Passed,
                "FAILED" | "CANCELED" => CiState::Failed,
                "SKIPPED" => CiState::Skipped,
                "RUNNING"
                | "PENDING"
                | "CREATED"
                | "PREPARING"
                | "WAITING_FOR_RESOURCE"
                | "SCHEDULED"
                | "MANUAL" => CiState::Pending,
                _ => CiState::Unknown,
            },
            total_count: pipeline.jobs.map_or(0, |jobs| jobs.count),
        },
    };
    let stats = mr.diff_stats_summary;
    Some(ChangeRequestListItem {
        provider: "gitlab".into(),
        viewer_did_author: me.map(|me| me == author),
        viewer_review_requested: me.map(|me| reviewers.iter().any(|r| r.username == me)),
        author: ChangeRequestActor {
            login: author,
            avatar_url: avatar,
            name: author_name,
        },
        repository: project.path.clone(),
        head_ref_oid: mr.diff_head_sha.unwrap_or_default(),
        ci,
        number: mr.iid.parse().ok()?,
        title: mr.title.split_whitespace().collect::<Vec<_>>().join(" "),
        url: mr.web_url,
        state: match mr.state.as_str() {
            "merged" => ChangeRequestState::Merged,
            "closed" => ChangeRequestState::Closed,
            _ => ChangeRequestState::Open,
        },
        is_draft: mr.draft,
        review_decision,
        additions: stats.as_ref().map_or(0, |s| s.additions),
        deletions: stats.as_ref().map_or(0, |s| s.deletions),
        changed_files: stats.as_ref().map_or(0, |s| s.file_count),
        // `conflicts` is the last check; the detailed status says CONFLICT once the target moves on.
        mergeability: if mr.conflicts || mr.detailed_merge_status.as_deref() == Some("CONFLICT") {
            ChangeRequestMergeability::Conflicting
        } else if mr.detailed_merge_status.as_deref() == Some("MERGEABLE") {
            ChangeRequestMergeability::Mergeable
        } else {
            ChangeRequestMergeability::Unknown
        },
        created_at: mr.created_at,
        updated_at: mr.updated_at,
        labels: mr
            .labels
            .map(|l| l.nodes)
            .unwrap_or_default()
            .into_iter()
            .map(|l| ChangeRequestLabel {
                name: l.title,
                color: l
                    .color
                    .unwrap_or_default()
                    .trim_start_matches('#')
                    .to_owned(),
            })
            .collect(),
        head_ref_name: mr.source_branch,
    })
}

// ---- one merge request: the detail page --------------------------------------

/// The project and number of a merge request page
/// (`https://host/group/sub/project/-/merge_requests/7`, maybe with a tab).
pub fn merge_request_url(raw: &str) -> Option<(GitLabProject, u64)> {
    let url = reqwest::Url::parse(raw).ok()?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
    {
        return None;
    }
    let host = url.host_str()?.to_ascii_lowercase();
    let (project, rest) = url
        .path()
        .trim_matches('/')
        .split_once("/-/merge_requests/")?;
    let iid = rest
        .split('/')
        .next()?
        .parse::<u64>()
        .ok()
        .filter(|n| *n > 0)?;
    Some((parse_remote(&format!("https://{host}/{project}"))?, iid))
}

const MERGE_REQUEST: &str = "query($path: ID!, $iid: String!) {
  currentUser { username }
  project(fullPath: $path) {
    mergeRequest(iid: $iid) {
      iid title description titleHtml descriptionHtml webUrl state draft createdAt updatedAt mergedAt
      sourceBranch targetBranch diffHeadSha approved conflicts detailedMergeStatus autoMergeEnabled
      diffRefs { baseSha headSha }
      author { username name avatarUrl }
      labels { nodes { title color } }
      reviewers { nodes { username name avatarUrl mergeRequestInteraction { reviewState approved } } }
      approvedBy { nodes { username name avatarUrl } }
      assignees { nodes { username name avatarUrl } }
      diffStatsSummary { additions deletions }
      diffStats { path additions deletions }
      headPipeline { status jobs(first: 100) { nodes { name status webPath } } }
      commits(first: 100) { nodes { sha title committedDate authorName author { username name avatarUrl } } }
      discussions(first: 100) { nodes { id resolved notes { nodes { id body system url createdAt author { username name avatarUrl } position { filePath newLine oldLine } } } } }
    }
  }
}";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DetailData {
    current_user: Option<User>,
    project: Option<DetailProject>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DetailProject {
    merge_request: Option<FullMergeRequest>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FullMergeRequest {
    iid: String,
    title: String,
    #[serde(default)]
    description: Option<String>,
    /// Title and description as GitLab renders them, its Jira integration's
    /// links included.
    #[serde(default)]
    title_html: Option<String>,
    #[serde(default)]
    description_html: Option<String>,
    web_url: String,
    state: String,
    #[serde(default)]
    draft: bool,
    created_at: String,
    updated_at: String,
    #[serde(default)]
    merged_at: Option<String>,
    #[serde(default)]
    source_branch: String,
    #[serde(default)]
    target_branch: String,
    #[serde(default)]
    diff_head_sha: Option<String>,
    #[serde(default)]
    approved: bool,
    #[serde(default)]
    conflicts: bool,
    #[serde(default)]
    detailed_merge_status: Option<String>,
    #[serde(default)]
    auto_merge_enabled: bool,
    #[serde(default)]
    diff_refs: Option<DiffRefs>,
    #[serde(default)]
    author: Option<User>,
    #[serde(default)]
    labels: Option<Connection<Label>>,
    #[serde(default)]
    reviewers: Option<Connection<FullReviewer>>,
    #[serde(default)]
    approved_by: Option<Connection<User>>,
    #[serde(default)]
    assignees: Option<Connection<User>>,
    #[serde(default)]
    diff_stats_summary: Option<Stats>,
    #[serde(default)]
    diff_stats: Option<Vec<FileStat>>,
    #[serde(default)]
    head_pipeline: Option<FullPipeline>,
    #[serde(default)]
    commits: Option<Connection<Commit>>,
    #[serde(default)]
    discussions: Option<Connection<Discussion>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DiffRefs {
    #[serde(default)]
    base_sha: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FullReviewer {
    username: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    avatar_url: Option<String>,
    #[serde(default)]
    merge_request_interaction: Option<Interaction>,
}

#[derive(Deserialize)]
struct FileStat {
    path: String,
    #[serde(default)]
    additions: u64,
    #[serde(default)]
    deletions: u64,
}

#[derive(Deserialize)]
struct FullPipeline {
    #[serde(default)]
    jobs: Option<Connection<Job>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Job {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    web_path: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Commit {
    #[serde(default)]
    sha: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    committed_date: Option<String>,
    #[serde(default)]
    author_name: Option<String>,
    #[serde(default)]
    author: Option<User>,
}

#[derive(Deserialize)]
struct Discussion {
    id: String,
    #[serde(default)]
    resolved: bool,
    notes: Connection<Note>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Note {
    id: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    system: bool,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    created_at: String,
    #[serde(default)]
    author: Option<User>,
    #[serde(default)]
    position: Option<Position>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Position {
    #[serde(default)]
    file_path: String,
    #[serde(default)]
    new_line: Option<u64>,
    #[serde(default)]
    old_line: Option<u64>,
}

fn actor(project: &GitLabProject, user: Option<User>) -> ChangeRequestActor {
    let Some(user) = user else {
        return ChangeRequestActor::default();
    };
    let avatar = user.avatar_url.unwrap_or_default();
    ChangeRequestActor {
        login: user.username,
        avatar_url: if avatar.starts_with('/') {
            format!("https://{}{avatar}", project.host)
        } else {
            avatar
        },
        name: user.name.unwrap_or_default(),
    }
}

/// The trailing id of a GitLab global id (`gid://gitlab/Discussion/abc` → `abc`),
/// which the REST endpoints take and the thread RPCs accept.
fn local_id(gid: &str) -> String {
    gid.rsplit('/').next().unwrap_or(gid).to_owned()
}

/// A job as GitHub's check run reads, so checks render and roll up alike.
fn job_check(project: &GitLabProject, job: Job) -> ChangeRequestCheck {
    let status = job.status.unwrap_or_default().to_ascii_uppercase();
    let (state, conclusion) = match status.as_str() {
        "SUCCESS" => ("COMPLETED", "SUCCESS"),
        "FAILED" => ("COMPLETED", "FAILURE"),
        "CANCELED" | "CANCELING" => ("COMPLETED", "CANCELLED"),
        "SKIPPED" => ("COMPLETED", "SKIPPED"),
        // A manual job waits for a person, not for the pipeline.
        "MANUAL" => ("COMPLETED", "NEUTRAL"),
        "RUNNING" => ("IN_PROGRESS", ""),
        _ => ("QUEUED", ""),
    };
    let link = job
        .web_path
        .map(|path| format!("https://{}{path}", project.host))
        .unwrap_or_default();
    ChangeRequestCheck {
        name: job.name.unwrap_or_default(),
        status: state.into(),
        conclusion: conclusion.into(),
        details_url: link,
        ..Default::default()
    }
}

fn note_comment(project: &GitLabProject, me: Option<&str>, note: Note) -> ChangeRequestComment {
    let author = actor(project, note.author);
    ChangeRequestComment {
        viewer_did_author: me.is_some_and(|me| me == author.login),
        id: local_id(&note.id),
        url: note.url.unwrap_or_default(),
        author,
        body: note.body,
        created_at: note.created_at.clone(),
        submitted_at: note.created_at,
        ..Default::default()
    }
}

/// A merge request as the detail page reads a pull request.
fn detail(
    project: &GitLabProject,
    data: DetailData,
) -> Result<ChangeRequestDetail, ChangeRequestError> {
    let mr = data
        .project
        .and_then(|p| p.merge_request)
        .ok_or(ChangeRequestError::UnsupportedRepository)?;
    let me = data.current_user.map(|user| user.username);
    let me = me.as_deref();
    let author = actor(project, mr.author);
    let reviewers = mr.reviewers.map(|r| r.nodes).unwrap_or_default();
    let state_of = |r: &FullReviewer| {
        r.merge_request_interaction
            .as_ref()
            .and_then(|i| i.review_state.clone())
            .unwrap_or_default()
    };
    let review_decision = if reviewers.iter().any(|r| state_of(r) == "REQUESTED_CHANGES") {
        "CHANGES_REQUESTED"
    } else if mr.approved {
        "APPROVED"
    } else if !reviewers.is_empty() {
        "REVIEW_REQUIRED"
    } else {
        ""
    };
    let review_requests = reviewers
        .iter()
        .filter(|r| {
            !matches!(
                state_of(r).as_str(),
                "REVIEWED" | "APPROVED" | "REQUESTED_CHANGES"
            )
        })
        .map(|r| ChangeRequestActor {
            login: r.username.clone(),
            avatar_url: r.avatar_url.clone().unwrap_or_default(),
            name: r.name.clone().unwrap_or_default(),
        })
        .collect();
    let reviews = mr
        .approved_by
        .map(|a| a.nodes)
        .unwrap_or_default()
        .into_iter()
        .map(|user| {
            let author = actor(project, Some(user));
            ChangeRequestComment {
                viewer_did_author: me.is_some_and(|me| me == author.login),
                author,
                state: "APPROVED".into(),
                ..Default::default()
            }
        })
        .collect();
    let mut comments = Vec::new();
    let mut threads = Vec::new();
    for discussion in mr.discussions.map(|d| d.nodes).unwrap_or_default() {
        let mut notes = discussion
            .notes
            .nodes
            .into_iter()
            .filter(|note| !note.system)
            .peekable();
        let Some(first) = notes.peek() else { continue };
        match first.position.as_ref().filter(|p| !p.file_path.is_empty()) {
            Some(position) => {
                let (line, side) = match (position.new_line, position.old_line) {
                    (Some(line), _) => (Some(line), "RIGHT"),
                    (None, line) => (line, "LEFT"),
                };
                let path = position.file_path.clone();
                threads.push(ChangeRequestReviewThread {
                    id: local_id(&discussion.id),
                    is_resolved: discussion.resolved,
                    path,
                    line,
                    original_line: line,
                    diff_side: side.into(),
                    comments: notes.map(|note| note_comment(project, me, note)).collect(),
                    ..Default::default()
                });
            }
            None => comments.extend(notes.map(|note| note_comment(project, me, note))),
        }
    }
    let checks: Vec<ChangeRequestCheck> = mr
        .head_pipeline
        .and_then(|p| p.jobs)
        .map(|jobs| jobs.nodes)
        .unwrap_or_default()
        .into_iter()
        .map(|job| job_check(project, job))
        .collect();
    let stats = mr.diff_stats_summary;
    let conflicting = mr.conflicts || mr.detailed_merge_status.as_deref() == Some("CONFLICT");
    let references = commutator_proto::change_request_references(
        &format!(
            "{}{}",
            mr.title_html.as_deref().unwrap_or_default(),
            mr.description_html.as_deref().unwrap_or_default()
        ),
        &format!("https://{}", project.host),
    );
    Ok(ChangeRequestDetail {
        references,
        title: mr.title,
        body: mr.description.unwrap_or_default(),
        url: mr.web_url,
        number: mr.iid.parse().map_err(|_| ChangeRequestError::Decode)?,
        viewer_did_author: me.map(|me| me == author.login),
        viewer_review_requested: me.map(|me| reviewers.iter().any(|r| r.username == me)),
        author,
        base_ref_name: mr.target_branch,
        base_ref_oid: mr.diff_refs.and_then(|r| r.base_sha).unwrap_or_default(),
        head_ref_name: mr.source_branch,
        head_ref_oid: mr.diff_head_sha.unwrap_or_default(),
        ci: ChangeRequestCi::from_checks(&checks),
        status_check_rollup: checks,
        state: match mr.state.as_str() {
            "merged" => "MERGED",
            "closed" | "locked" => "CLOSED",
            _ => "OPEN",
        }
        .into(),
        is_draft: mr.draft,
        review_decision: review_decision.into(),
        mergeable: if conflicting {
            "CONFLICTING"
        } else if mr.detailed_merge_status.as_deref() == Some("MERGEABLE") {
            "MERGEABLE"
        } else {
            "UNKNOWN"
        }
        .into(),
        additions: stats.as_ref().map_or(0, |s| s.additions),
        deletions: stats.as_ref().map_or(0, |s| s.deletions),
        comments,
        reviews,
        review_threads: Some(threads),
        files: mr
            .diff_stats
            .unwrap_or_default()
            .into_iter()
            .map(|f| ChangeRequestFile {
                path: f.path,
                additions: f.additions,
                deletions: f.deletions,
            })
            .collect(),
        viewer_login: me.map(str::to_owned),
        labels: mr
            .labels
            .map(|l| l.nodes)
            .unwrap_or_default()
            .into_iter()
            .map(|l| ChangeRequestLabel {
                name: l.title,
                color: l
                    .color
                    .unwrap_or_default()
                    .trim_start_matches('#')
                    .to_owned(),
            })
            .collect(),
        review_requests,
        assignees: mr
            .assignees
            .map(|a| a.nodes)
            .unwrap_or_default()
            .into_iter()
            .map(|u| ChangeRequestActor {
                login: u.username,
                avatar_url: u.avatar_url.unwrap_or_default(),
                name: u.name.unwrap_or_default(),
            })
            .collect(),
        commits: mr
            .commits
            .map(|c| c.nodes)
            .unwrap_or_default()
            .into_iter()
            .map(|c| {
                let mut who = actor(project, c.author);
                if who.login.is_empty() {
                    who.name = c.author_name.unwrap_or_default();
                }
                ChangeRequestCommit {
                    oid: c.sha,
                    message_headline: c.title.unwrap_or_default(),
                    committed_date: c.committed_date.unwrap_or_default(),
                    authors: vec![who],
                }
            })
            .collect(),
        created_at: mr.created_at,
        updated_at: mr.updated_at,
        merged_at: mr.merged_at.unwrap_or_default(),
        closed_at: String::new(),
        auto_merge_request: mr.auto_merge_enabled.then(|| ChangeRequestAutoMerge {
            merge_method: "MERGE".into(),
        }),
    })
}

/// Older glab (1.112 on Debian/Ubuntu) prints `glab mr diff` as bare
/// `--- path` / `+++ path` sections, with no `diff --git` line and no `a/`
/// `b/` prefixes; clients split files on `diff --git`, so give it one.
// ponytail: a file starts at `--- `, `+++ `, `@@` in a row; a removed `-- x`
// line right before an added `++ y` and a new hunk would be misread.
fn with_git_headers(patch: &str) -> String {
    if patch.starts_with("diff --git ") || patch.contains("\ndiff --git ") {
        return patch.to_owned();
    }
    let lines: Vec<&str> = patch.split_inclusive('\n').collect();
    let mut out = String::with_capacity(patch.len() + lines.len());
    let mut i = 0;
    while i < lines.len() {
        let header = lines[i].strip_prefix("--- ").zip(
            lines
                .get(i + 1)
                .and_then(|l| l.strip_prefix("+++ "))
                .filter(|_| lines.get(i + 2).is_some_and(|l| l.starts_with("@@"))),
        );
        let Some((old, new)) = header else {
            out.push_str(lines[i]);
            i += 1;
            continue;
        };
        let (old, new) = (old.trim_end(), new.trim_end());
        let side = |p: &str, prefix: &str| {
            if p == "/dev/null" { p.to_owned() } else { format!("{prefix}{p}") }
        };
        let (a, b) = match (old, new) {
            ("/dev/null", n) => (n, n),
            (o, "/dev/null") => (o, o),
            (o, n) => (o, n),
        };
        out.push_str(&format!("diff --git a/{a} b/{b}\n"));
        if old == "/dev/null" {
            out.push_str("new file mode 100644\n");
        } else if new == "/dev/null" {
            out.push_str("deleted file mode 100644\n");
        }
        out.push_str(&format!("--- {}\n+++ {}\n", side(old, "a/"), side(new, "b/")));
        i += 2;
    }
    out
}

/// A note as the REST API returns one.
fn rest_note(
    project: &GitLabProject,
    value: &serde_json::Value,
    url: &str,
) -> ChangeRequestComment {
    let author = &value["author"];
    let avatar = author["avatar_url"].as_str().unwrap_or_default();
    let created = value["created_at"].as_str().unwrap_or_default().to_owned();
    let id = value["id"]
        .as_u64()
        .map(|id| id.to_string())
        .unwrap_or_default();
    ChangeRequestComment {
        url: format!("{url}#note_{id}"),
        id,
        viewer_did_author: true,
        author: ChangeRequestActor {
            login: author["username"].as_str().unwrap_or_default().into(),
            avatar_url: if avatar.starts_with('/') {
                format!("https://{}{avatar}", project.host)
            } else {
                avatar.into()
            },
            name: author["name"].as_str().unwrap_or_default().into(),
        },
        body: value["body"].as_str().unwrap_or_default().into(),
        created_at: created.clone(),
        submitted_at: created,
        ..Default::default()
    }
}

impl GitHubCli {
    pub(crate) async fn gitlab_detail(
        &self,
        project: &GitLabProject,
        iid: u64,
    ) -> Result<serde_json::Value, ChangeRequestError> {
        let vars = [("path", project.path.clone()), ("iid", iid.to_string())];
        let data: DetailData = self.glab_graphql(project, MERGE_REQUEST, &vars).await?;
        serde_json::to_value(detail(project, data)?).map_err(|_| ChangeRequestError::Decode)
    }

    /// The merge request's changes as one unified patch. `glab mr diff`
    /// assembles it from the API (older servers have no `raw_diffs`).
    pub(crate) async fn gitlab_diff(
        &self,
        project: &GitLabProject,
        iid: u64,
    ) -> Result<serde_json::Value, ChangeRequestError> {
        let output = self
            .runner
            .run(ProcessRequest {
                output_limit: GITLAB_DIFF_LIMIT,
                timeout: GITLAB_DIFF_TIMEOUT,
                ..glab_request(vec![
                    "mr".into(),
                    "diff".into(),
                    iid.to_string(),
                    "--repo".into(),
                    format!("{}/{}", project.host, project.path),
                    "--color=never".into(),
                ])
            })
            .await
            .map_err(classify_run_error)?;
        if !output.success {
            return Err(classify_failure(&output.stderr));
        }
        if output.stdout_truncated {
            return Err(ChangeRequestError::Decode);
        }
        Ok(serde_json::Value::String(with_git_headers(
            &String::from_utf8_lossy(&output.stdout),
        )))
    }

    fn gitlab_endpoint(project: &GitLabProject, iid: u64, rest: &str) -> String {
        format!(
            "projects/{}/merge_requests/{iid}{rest}",
            project.path.replace('/', "%2F")
        )
    }

    /// One REST write; its JSON answer. Never retried.
    async fn gitlab_write(
        &self,
        project: &GitLabProject,
        method: &str,
        endpoint: String,
        fields: &[(&str, String)],
    ) -> Result<serde_json::Value, ChangeRequestError> {
        let mut args = vec![
            "api".into(),
            "--hostname".into(),
            project.host.clone(),
            "--method".into(),
            method.into(),
            endpoint,
        ];
        for (name, value) in fields {
            // `-f` is a raw string: a body starting with `@` stays text.
            args.extend(["-f".into(), format!("{name}={value}")]);
        }
        self.glab_json(args).await
    }

    pub(crate) async fn gitlab_comment(
        &self,
        project: &GitLabProject,
        iid: u64,
        url: &str,
        body: &str,
    ) -> Result<ChangeRequestComment, ChangeRequestError> {
        let value = self
            .gitlab_write(
                project,
                "POST",
                Self::gitlab_endpoint(project, iid, "/notes"),
                &[("body", body.into())],
            )
            .await?;
        Ok(rest_note(project, &value, url))
    }

    /// A comment on one line: a new diff discussion at that position.
    pub(crate) async fn gitlab_line_comment(
        &self,
        project: &GitLabProject,
        iid: u64,
        url: &str,
        line: &super::ReviewLine,
        body: &str,
        base: &str,
    ) -> Result<ChangeRequestComment, ChangeRequestError> {
        let side = if line.side == "LEFT" { "old" } else { "new" };
        let fields = [
            ("body", body.to_owned()),
            ("position[position_type]", "text".into()),
            ("position[base_sha]", base.into()),
            ("position[start_sha]", base.into()),
            ("position[head_sha]", line.commit_id.clone()),
            ("position[old_path]", line.path.clone()),
            ("position[new_path]", line.path.clone()),
            (
                if side == "old" {
                    "position[old_line]"
                } else {
                    "position[new_line]"
                },
                line.line.to_string(),
            ),
        ];
        let value = self
            .gitlab_write(
                project,
                "POST",
                Self::gitlab_endpoint(project, iid, "/discussions"),
                &fields,
            )
            .await?;
        let note = value["notes"].get(0).cloned().unwrap_or_default();
        Ok(rest_note(project, &note, url))
    }

    pub(crate) async fn gitlab_reply(
        &self,
        project: &GitLabProject,
        iid: u64,
        url: &str,
        thread: &str,
        body: &str,
    ) -> Result<ChangeRequestComment, ChangeRequestError> {
        let endpoint = Self::gitlab_endpoint(project, iid, &format!("/discussions/{thread}/notes"));
        let value = self
            .gitlab_write(project, "POST", endpoint, &[("body", body.into())])
            .await?;
        Ok(rest_note(project, &value, url))
    }

    pub(crate) async fn gitlab_resolve(
        &self,
        project: &GitLabProject,
        iid: u64,
        thread: &str,
        resolved: bool,
    ) -> Result<bool, ChangeRequestError> {
        let endpoint = Self::gitlab_endpoint(project, iid, &format!("/discussions/{thread}"));
        let value = self
            .gitlab_write(
                project,
                "PUT",
                endpoint,
                &[("resolved", resolved.to_string())],
            )
            .await?;
        Ok(value["notes"]
            .as_array()
            .and_then(|notes| {
                notes
                    .iter()
                    .find(|n| n["resolvable"].as_bool() == Some(true))
            })
            .and_then(|n| n["resolved"].as_bool())
            .unwrap_or(resolved))
    }

    /// Approve, merge, mark ready or draft, close or reopen, with `glab`.
    /// The first line `glab` printed on refusal comes back as the reason.
    pub(crate) async fn gitlab_act(
        &self,
        project: &GitLabProject,
        iid: u64,
        action: &super::ChangeRequestAction,
    ) -> Result<(), super::ActError> {
        use super::{ActError, ChangeRequestAction as A, MergeMethod};
        let repo = format!("{}/{}", project.host, project.path);
        let mr = |verb: &str, extra: &[&str]| {
            let mut args: Vec<String> = vec![
                "mr".into(),
                verb.into(),
                iid.to_string(),
                "--repo".into(),
                repo.clone(),
            ];
            args.extend(extra.iter().map(|s| (*s).to_owned()));
            args
        };
        let args = match action {
            A::Approve => mr("approve", &[]),
            A::Ready => mr("update", &["--ready"]),
            A::Draft => mr("update", &["--draft"]),
            A::Close => mr("close", &[]),
            A::Reopen => mr("reopen", &[]),
            // GitLab keeps Viewed marks in the reader's browser: nothing to write.
            A::Viewed { .. } => return Ok(()),
            A::DisableAutoMerge => {
                let endpoint =
                    Self::gitlab_endpoint(project, iid, "/cancel_merge_when_pipeline_succeeds");
                return self
                    .gitlab_write(project, "POST", endpoint, &[])
                    .await
                    .map(|_| ())
                    .map_err(ActError::Request);
            }
            A::Merge { method, auto } => {
                let mut extra = vec!["--yes"];
                match method {
                    MergeMethod::Squash => extra.push("--squash"),
                    MergeMethod::Rebase => extra.push("--rebase"),
                    MergeMethod::Merge => {}
                }
                extra.push(if *auto {
                    "--auto-merge=true"
                } else {
                    "--auto-merge=false"
                });
                mr("merge", &extra)
            }
        };
        let output = self
            .runner
            .run(glab_request(args))
            .await
            .map_err(|e| ActError::Request(classify_run_error(e)))?;
        if output.success {
            return Ok(());
        }
        let said = String::from_utf8_lossy(&output.stderr);
        let line = said
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty() && *l != "ERROR")
            .unwrap_or_default();
        if line.is_empty() {
            Err(ActError::Request(classify_failure(&output.stderr)))
        } else {
            Err(ActError::Refused(line.chars().take(300).collect()))
        }
    }
}

/// A big merge request's patch runs to megabytes; `gh`'s 1 MB cap would cut it.
const GITLAB_DIFF_LIMIT: usize = 32 * 1024 * 1024;
const GITLAB_DIFF_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(90);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bare_glab_diffs_get_git_headers() {
        let bare = "--- a.md\n+++ a.md\n@@ -1,2 +1,2 @@\n--- x\n+++ y\n same\n--- /dev/null\n+++ b.md\n@@ -0,0 +1 @@\n+new\n";
        assert_eq!(
            with_git_headers(bare),
            "diff --git a/a.md b/a.md\n--- a/a.md\n+++ b/a.md\n@@ -1,2 +1,2 @@\n--- x\n+++ y\n same\n\
             diff --git a/b.md b/b.md\nnew file mode 100644\n--- /dev/null\n+++ b/b.md\n@@ -0,0 +1 @@\n+new\n"
        );
        let git = "diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1 +1 @@\n-old\n+new\n";
        assert_eq!(with_git_headers(git), git);
    }

    #[test]
    fn remotes_keep_nested_groups_and_skip_github() {
        let want = Some(GitLabProject {
            host: "gitlab.com".into(),
            path: "acme/platform/app".into(),
        });
        assert_eq!(parse_remote("git@gitlab.com:acme/platform/app.git"), want);
        assert_eq!(
            parse_remote("https://oauth2:t@gitlab.com/acme/platform/app/"),
            want
        );
        assert_eq!(parse_remote("https://github.com/acme/app"), None);
        assert_eq!(parse_remote("https://gitlab.com/app"), None);
    }

    #[test]
    fn merge_requests_become_list_items() {
        let data: ListData = serde_json::from_value(serde_json::json!({
            "currentUser": { "username": "me" },
            "project": { "mergeRequests": {
                "count": 51,
                "pageInfo": { "hasNextPage": true, "endCursor": "eyJpZCI6IjEifQ" },
                "nodes": [{
                    "iid": "7", "title": "Fix  it", "webUrl": "https://gitlab.com/a/b/-/merge_requests/7",
                    "state": "merged", "sourceBranch": "fix", "labels": { "nodes": [{ "title": "bug", "color": "#d9534f" }] },
                    "draft": false, "author": { "username": "ann", "avatarUrl": "/uploads/a.png" },
                    "createdAt": "2026-01-01T00:00:00Z", "updatedAt": "2026-01-02T00:00:00.000+03:00",
                    "approved": true, "conflicts": false, "detailedMergeStatus": "CONFLICT", "diffHeadSha": "abc",
                    "reviewers": { "nodes": [
                        { "username": "me", "mergeRequestInteraction": { "reviewState": "REQUESTED_CHANGES" } }
                    ] },
                    "headPipeline": { "status": "RUNNING", "jobs": { "count": 17 } },
                    "diffStatsSummary": { "additions": 3, "deletions": 1, "fileCount": 2 }
                }]
            } }
        }))
        .unwrap();
        let project = parse_remote("git@gitlab.com:a/b.git").unwrap();
        let page = page(&project, data).unwrap();
        assert_eq!(
            (page.next_cursor.as_deref(), page.total_count),
            (Some("eyJpZCI6IjEifQ"), Some(51))
        );
        let item = &page.items[0];
        assert_eq!(
            (
                item.number,
                item.title.as_str(),
                item.author.login.as_str(),
                item.repository.as_str()
            ),
            (7, "Fix it", "ann", "a/b")
        );
        assert_eq!(
            (item.viewer_did_author, item.viewer_review_requested),
            (Some(false), Some(true))
        );
        assert_eq!(item.mergeability, ChangeRequestMergeability::Conflicting);
        assert_eq!(
            item.review_decision,
            ChangeRequestReviewDecision::ChangesRequested
        );
        assert_eq!((item.ci.state, item.ci.total_count), (CiState::Pending, 17));
        assert_eq!(item.changed_files, 2);
        assert_eq!(
            (item.additions, item.deletions, item.head_ref_oid.as_str()),
            (3, 1, "abc")
        );
        assert_eq!(
            (item.state, item.head_ref_name.as_str()),
            (ChangeRequestState::Merged, "fix")
        );
        assert_eq!(
            item.labels,
            [ChangeRequestLabel {
                name: "bug".into(),
                color: "d9534f".into()
            }]
        );
        assert_eq!(item.author.avatar_url, "https://gitlab.com/uploads/a.png");
    }

    #[test]
    fn a_branch_resolves_to_its_open_merge_request() {
        let project = GitLabProject {
            host: "gitlab.com".into(),
            path: "a/b/c".into(),
        };
        let mr = |iid: &str, state: &str| {
            serde_json::json!({
                "iid": iid, "title": "T", "webUrl": format!("https://gitlab.com/a/b/c/-/merge_requests/{iid}"),
                "state": state, "createdAt": "2026-01-01T00:00:00Z", "updatedAt": "2026-01-01T00:00:00Z",
                "sourceBranch": "feat", "targetBranch": "main", "headPipeline": { "status": "FAILED" }
            })
        };
        let data: ListData = serde_json::from_value(serde_json::json!({
            "currentUser": { "username": "me" },
            "project": { "mergeRequests": { "nodes": [mr("9", "closed"), mr("4", "opened")] } }
        }))
        .unwrap();
        let found = branch_summary(&project, data).unwrap().unwrap();
        assert_eq!(
            (
                found.provider.as_str(),
                found.number,
                found.base_ref.as_str()
            ),
            ("gitlab", 4, "main")
        );
        assert_eq!(found.signals.unwrap().ci, CiState::Failed);
        let none: ListData = serde_json::from_value(serde_json::json!({
            "project": { "mergeRequests": { "nodes": [] } }
        }))
        .unwrap();
        assert_eq!(branch_summary(&project, none).unwrap(), None);
    }

    #[test]
    fn merge_request_links_name_their_project_and_number() {
        let (project, iid) =
            merge_request_url("https://ci.example.net/team/sub/app/-/merge_requests/12/diffs")
                .unwrap();
        assert_eq!(
            (project.host.as_str(), project.path.as_str(), iid),
            ("ci.example.net", "team/sub/app", 12)
        );
        assert!(merge_request_url("https://github.com/a/b/pull/1").is_none());
        assert!(merge_request_url("http://gitlab.com/a/b/-/merge_requests/1").is_none());
        assert!(merge_request_url("https://gitlab.com/a/b/-/merge_requests/0").is_none());
    }

    #[test]
    fn a_merge_request_reads_as_a_pull_request() {
        let project = GitLabProject {
            host: "ci.example.net".into(),
            path: "a/b".into(),
        };
        let data: DetailData = serde_json::from_str(r#"{
            "currentUser": { "username": "me" },
            "project": { "mergeRequest": {
                "iid": "7", "title": "T", "description": "D", "webUrl": "https://ci.example.net/a/b/-/merge_requests/7",
                "state": "opened", "draft": false, "createdAt": "c", "updatedAt": "u", "mergedAt": null,
                "sourceBranch": "feat", "targetBranch": "main", "diffHeadSha": "h", "approved": true,
                "conflicts": true, "detailedMergeStatus": "CONFLICT", "autoMergeEnabled": false,
                "diffRefs": { "baseSha": "b" },
                "author": { "username": "me", "name": "Me", "avatarUrl": "/u/1.png" },
                "reviewers": { "nodes": [{ "username": "ann", "mergeRequestInteraction": { "reviewState": "UNREVIEWED" } }] },
                "diffStats": [{ "path": "x.rs", "additions": 2, "deletions": 1 }],
                "headPipeline": { "status": "FAILED", "jobs": { "nodes": [
                    { "name": "test", "status": "FAILED", "webPath": "/a/b/-/jobs/1" },
                    { "name": "deploy", "status": "MANUAL" }
                ] } },
                "discussions": { "nodes": [
                    { "id": "gid://gitlab/Discussion/abc", "resolved": false, "notes": { "nodes": [
                        { "id": "gid://gitlab/Note/1", "body": "Why?", "system": false, "createdAt": "t",
                          "author": { "username": "ann" }, "position": { "filePath": "x.rs", "newLine": 3 } }
                    ] } },
                    { "id": "gid://gitlab/Discussion/def", "notes": { "nodes": [
                        { "id": "gid://gitlab/Note/2", "body": "added 1 commit", "system": true },
                        { "id": "gid://gitlab/Note/3", "body": "LGTM", "system": false, "author": { "username": "me" } }
                    ] } }
                ] }
            } }
        }"#)
        .unwrap();
        let d = detail(&project, data).unwrap();
        assert_eq!(
            (d.number, d.state.as_str(), d.mergeable.as_str()),
            (7, "OPEN", "CONFLICTING")
        );
        assert_eq!(
            (d.base_ref_oid.as_str(), d.review_decision.as_str()),
            ("b", "APPROVED")
        );
        assert_eq!(d.author.avatar_url, "https://ci.example.net/u/1.png");
        assert_eq!(d.ci.state, CiState::Failed);
        assert_eq!(
            d.status_check_rollup[0].details_url,
            "https://ci.example.net/a/b/-/jobs/1"
        );
        let threads = d.review_threads.unwrap();
        assert_eq!(
            (
                threads[0].id.as_str(),
                threads[0].line,
                threads[0].diff_side.as_str()
            ),
            ("abc", Some(3), "RIGHT")
        );
        assert_eq!(d.comments.len(), 1);
        assert!(d.comments[0].viewer_did_author);
        assert_eq!(d.review_requests[0].login, "ann");
        assert_eq!(d.viewer_did_author, Some(true));
    }
}
