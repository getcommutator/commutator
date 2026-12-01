//! Pull requests of every repository the account's projects live in, read
//! from GitHub by the devices that hold them (`ListChangeRequestPage`), on
//! one list: the phone's Pull requests page.

use std::collections::HashSet;

use commutator_proto::{
    ChangeRequestDetail, ChangeRequestFilter, ChangeRequestListItem, ChangeRequestPage, ChangeRequestStateFilter,
};
use commutator_rpc::methods;

use crate::Client;
use crate::error::ClientError;

/// A repository whose pull requests couldn't be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestFailure {
    pub repository: String,
    pub device_id: String,
    pub error: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PullRequestListing {
    /// Every repository's first page, most recently updated first.
    pub items: Vec<ChangeRequestListItem>,
    /// The device that listed each item, by its url: the one to ask for its detail.
    pub devices: std::collections::HashMap<String, String>,
    /// The project (its `group_key`) each item was listed for, by its url.
    pub projects: std::collections::HashMap<String, String>,
    pub failures: Vec<PullRequestFailure>,
    /// No project repository on an online device that GitHub or GitLab knows.
    pub no_repositories: bool,
}

impl Client {
    /// First page of `filter`'s pull requests in `state` in each GitHub repository with a
    /// project on an online device, asked of that device. `refresh` reaches
    /// GitHub; otherwise the device's stored copy answers when it has one.
    // ponytail: first page per repository only; paging when someone has 50+ open in one repo.
    pub async fn pull_requests(
        &self,
        filter: ChangeRequestFilter,
        state: ChangeRequestStateFilter,
        refresh: bool,
    ) -> PullRequestListing {
        if self.inner.is_demo() {
            return PullRequestListing::default();
        }
        // A GitHub repository by name; any other remote (GitLab) by one of
        // its checkouts, which that device resolves.
        let mut seen = HashSet::new();
        let targets: Vec<(Target, String, String)> = self
            .workspace()
            .projects
            .iter()
            .filter(|p| p.device_online && p.git_detected)
            .map(|p| {
                let target = match &p.github_repo {
                    Some(repo) => Target::Repository(repo.clone()),
                    None => Target::Checkout(p.path.clone(), p.group_key.clone()),
                };
                (target, p.device_id.clone(), p.group_key.clone())
            })
            .filter(|(target, _, _)| seen.insert(target.key()))
            .collect();
        let pages = futures::future::join_all(targets.iter().map(|(target, device, _)| {
            let mut params = serde_json::json!({
                "targetDeviceId": device,
                "filter": filter,
                "state": state,
                "refresh": refresh,
                "cached": !refresh,
            });
            match target {
                Target::Repository(repo) => params["repository"] = repo.as_str().into(),
                Target::Checkout(path, _) => params["cwd"] = path.as_str().into(),
            }
            async move {
                let value = self
                    .inner
                    .host_rpc(device, methods::LIST_CHANGE_REQUEST_PAGE, params)
                    .await?;
                serde_json::from_value::<ChangeRequestPage>(value)
                    .map_err(|e| ClientError::HostError(e.to_string()))
            }
        }))
        .await;

        let mut listing = PullRequestListing {
            no_repositories: true,
            ..Default::default()
        };
        for ((target, device_id, project), page) in targets.into_iter().zip(pages) {
            let error = match page {
                Ok(page) => {
                    listing.no_repositories = false;
                    for item in &page.items {
                        listing.devices.insert(item.url.clone(), device_id.clone());
                        listing.projects.insert(item.url.clone(), project.clone());
                    }
                    listing.items.extend(page.items);
                    continue;
                }
                Err(error) => error.to_string(),
            };
            // A checkout on neither GitHub nor GitLab (or an engine that
            // predates `cwd`): nothing to list, not a failure.
            let silent =
                error.contains("pull_requests.unsupported") || error.contains("repository must be");
            if matches!(target, Target::Checkout(..)) && silent {
                continue;
            }
            listing.no_repositories = false;
            listing.failures.push(PullRequestFailure {
                repository: target.label(),
                device_id,
                error,
            });
        }
        listing
            .items
            .sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        listing
    }
}

impl Client {
    async fn change_request_call(
        &self,
        device_id: &str,
        method: &str,
        mut params: serde_json::Value,
    ) -> Result<serde_json::Value, ClientError> {
        if self.inner.is_demo() {
            return Err(ClientError::Unsupported("pull requests in Demo mode".into()));
        }
        params["targetDeviceId"] = device_id.into();
        self.inner.host_rpc(device_id, method, params).await
    }

    /// `GetChangeRequest`: one pull request with its description, activity,
    /// files and checks, read by `device_id`.
    pub async fn pull_request(
        &self,
        device_id: &str,
        url: &str,
        refresh: bool,
    ) -> Result<ChangeRequestDetail, ClientError> {
        let value = self
            .change_request_call(
                device_id,
                methods::GET_CHANGE_REQUEST,
                serde_json::json!({ "url": url, "refresh": refresh }),
            )
            .await?;
        serde_json::from_value(value).map_err(|e| ClientError::HostError(e.to_string()))
    }

    /// `GetChangeRequestDiff`: the unified patch between the two revisions
    /// the detail named.
    pub async fn pull_request_diff(
        &self,
        device_id: &str,
        url: &str,
        base_ref_oid: &str,
        head_ref_oid: &str,
        refresh: bool,
    ) -> Result<String, ClientError> {
        let mut params = serde_json::json!({ "url": url, "refresh": refresh });
        if !base_ref_oid.is_empty() {
            params["baseRefOid"] = base_ref_oid.into();
        }
        if !head_ref_oid.is_empty() {
            params["headRefOid"] = head_ref_oid.into();
        }
        let value = self
            .change_request_call(device_id, methods::GET_CHANGE_REQUEST_DIFF, params)
            .await?;
        serde_json::from_value(value).map_err(|e| ClientError::HostError(e.to_string()))
    }

    /// `GetChangeRequestFile`: one file of the request at `rev`, raw (an
    /// image's preview in the diff).
    pub async fn pull_request_file(&self, device_id: &str, url: &str, path: &str, rev: &str) -> Result<Vec<u8>, ClientError> {
        let value = self
            .change_request_call(device_id, methods::GET_CHANGE_REQUEST_FILE, serde_json::json!({ "url": url, "path": path, "ref": rev }))
            .await
            // An engine from before the call: say what fixes it.
            .map_err(|e| match e {
                ClientError::Unsupported(_) => ClientError::Unsupported(
                    "Update Commutator on the computer that reads this pull request to preview its images.".into(),
                ),
                e => e,
            })?;
        use base64::Engine as _;
        let data = value["data"].as_str().ok_or_else(|| ClientError::HostError("no file data".into()))?;
        base64::engine::general_purpose::STANDARD
            .decode(data)
            .map_err(|e| ClientError::HostError(e.to_string()))
    }

    /// `ActOnChangeRequest`: `{action, method?, auto?}` (approve, merge,
    /// ready, close, reopen, disableAutoMerge).
    pub async fn act_on_pull_request(
        &self,
        device_id: &str,
        url: &str,
        mut action: serde_json::Value,
    ) -> Result<(), ClientError> {
        action["url"] = url.into();
        self.change_request_call(device_id, methods::ACT_ON_CHANGE_REQUEST, action)
            .await
            .map(|_| ())
    }

    /// `PostChangeRequestComment`: a comment on the conversation.
    pub async fn comment_on_pull_request(
        &self,
        device_id: &str,
        url: &str,
        body: &str,
    ) -> Result<(), ClientError> {
        self.change_request_call(
            device_id,
            methods::POST_CHANGE_REQUEST_COMMENT,
            serde_json::json!({ "url": url, "body": body }),
        )
        .await
        .map(|_| ())
    }

    /// `PostChangeRequestReviewComment`: a comment on one line of the diff
    /// at `commit_id`, posted at once (GitHub; no pending review).
    pub async fn comment_on_pull_request_line(
        &self,
        device_id: &str,
        url: &str,
        commit_id: &str,
        path: &str,
        line: u32,
        side: &str,
        body: &str,
    ) -> Result<(), ClientError> {
        self.change_request_call(
            device_id,
            methods::POST_CHANGE_REQUEST_REVIEW_COMMENT,
            serde_json::json!({ "url": url, "commitId": commit_id, "path": path, "line": line, "side": side, "body": body }),
        )
        .await
        .map(|_| ())
    }
}

enum Target {
    /// GitHub `owner/repo`.
    Repository(String),
    /// A checkout's path and its repository group.
    Checkout(String, String),
}

impl Target {
    fn key(&self) -> String {
        match self {
            Self::Repository(repo) => repo.to_ascii_lowercase(),
            Self::Checkout(_, group) => format!("group:{group}"),
        }
    }

    fn label(&self) -> String {
        match self {
            Self::Repository(repo) => repo.clone(),
            Self::Checkout(path, _) => path.rsplit('/').next().unwrap_or(path).to_owned(),
        }
    }
}
