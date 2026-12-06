//! The desktop's Files panel on a phone, read-only: a chat's (or project's)
//! checkout folder by folder (`ListWorkspaceDirectory`), one file's text
//! (`ReadWorkspaceFile`) as syntax-coloured lines the diff screens already
//! paint, and its pictures (`ReadWorkspaceImage`).

use commutator_proto::{
    ListWorkspaceDirectoryRequest, ReadWorkspaceFileRequest, WorkspaceDirectoryPage, WorkspaceEntryKind,
    WorkspaceFileText, WorkspaceTarget, WorkspaceTextEncoding,
};
use commutator_rpc::methods;

use super::pull_request_detail::{
    PullRequestDiffFile, PullRequestDiffLineKind, PullRequestFileStatus, highlight, is_previewable_image_path, push,
};
use super::types::{CoreError, CoreResult};
use super::{CoreClient, on_runtime};

/// Whose checkout the files come from.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FilesScope {
    /// The chat's working directory (its worktree, if it has one).
    Chat { chat_id: String },
    /// A project's own folder.
    Project { space_id: String },
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct WorkspaceItem {
    /// From the checkout's root, `/`-separated.
    pub path: String,
    pub name: String,
    pub is_dir: bool,
    /// Bytes, for files the host measured.
    pub size: Option<u64>,
    /// Gitignored: listed dimmed, as on the desktop.
    pub ignored: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct WorkspaceFolder {
    /// Folders first, then files, each by name.
    pub entries: Vec<WorkspaceItem>,
    /// The host stopped listing at its cap.
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct WorkspaceFile {
    /// Lines as diff context (new-side numbers), coloured by the path's
    /// language; `image` set for a picture the phone draws, `binary` for
    /// anything else without text.
    pub file: PullRequestDiffFile,
    /// For [`CoreClient::workspace_image`].
    pub checkout_id: String,
    pub size: u64,
}

impl CoreClient {
    fn files_target(&self, scope: &FilesScope) -> CoreResult<(String, WorkspaceTarget)> {
        let workspace = self.client.workspace();
        let gone = |what: &str| CoreError::NotFound { message: format!("This {what} is gone.") };
        Ok(match scope {
            FilesScope::Chat { chat_id } => (
                workspace.session(chat_id).ok_or_else(|| gone("chat"))?.device_id.clone(),
                WorkspaceTarget { chat_id: Some(chat_id.clone()), space_id: None, checkout_path: None },
            ),
            FilesScope::Project { space_id } => (
                workspace.project(space_id).ok_or_else(|| gone("project"))?.device_id.clone(),
                WorkspaceTarget { chat_id: None, space_id: Some(space_id.clone()), checkout_path: None },
            ),
        })
    }
}

#[uniffi::export]
impl CoreClient {
    /// One folder (`""` is the root), every page of it.
    pub async fn workspace_folder(&self, scope: FilesScope, directory: String) -> CoreResult<WorkspaceFolder> {
        let (device_id, target) = self.files_target(&scope)?;
        let client = self.client.clone();
        on_runtime(async move {
            let mut request = ListWorkspaceDirectoryRequest { target: target.clone(), directory, include_ignored: true, cursor: None };
            let mut folder = WorkspaceFolder { entries: Vec::new(), truncated: false };
            loop {
                let page: WorkspaceDirectoryPage = client
                    .workspace_request(&device_id, methods::LIST_WORKSPACE_DIRECTORY, &target, serde_json::to_value(&request).unwrap_or_default())
                    .await?;
                folder.truncated |= page.truncated;
                folder.entries.extend(page.entries.into_iter().map(|e| WorkspaceItem {
                    is_dir: e.kind == WorkspaceEntryKind::Directory,
                    path: e.path,
                    name: e.name,
                    size: e.size,
                    ignored: e.ignored,
                }));
                match page.next_cursor {
                    Some(cursor) => request.cursor = Some(cursor),
                    None => break,
                }
            }
            folder.entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
            Ok(folder)
        })
        .await
    }

    /// One file as it is on disk now.
    pub async fn workspace_file(&self, scope: FilesScope, path: String) -> CoreResult<WorkspaceFile> {
        let (device_id, target) = self.files_target(&scope)?;
        let client = self.client.clone();
        on_runtime(async move {
            let request = ReadWorkspaceFileRequest { target: target.clone(), path };
            let read: WorkspaceFileText = client
                .workspace_request(&device_id, methods::READ_WORKSPACE_FILE, &target, serde_json::to_value(&request).unwrap_or_default())
                .await?;
            Ok(file_lines(read))
        })
        .await
    }

    /// Files and folders matching `query` anywhere in the checkout (the
    /// composer's `@` search, gitignore-aware).
    pub async fn workspace_search(&self, scope: FilesScope, query: String) -> CoreResult<Vec<WorkspaceItem>> {
        let (device_id, target) = self.files_target(&scope)?;
        let client = self.client.clone();
        let found = on_runtime(async move { client.search_files(&device_id, target.chat_id, target.space_id, &query).await }).await?;
        Ok(found
            .into_iter()
            .map(|f| WorkspaceItem {
                name: f.path.trim_end_matches('/').rsplit('/').next().unwrap_or(&f.path).to_owned(),
                path: f.path,
                is_dir: f.is_dir,
                size: None,
                ignored: false,
            })
            .collect())
    }

    /// A picture in the checkout, by the `checkout_id` its [`WorkspaceFile`] named.
    pub async fn workspace_image(&self, scope: FilesScope, checkout_id: String, path: String) -> CoreResult<Vec<u8>> {
        let (device_id, target) = self.files_target(&scope)?;
        let client = self.client.clone();
        on_runtime(async move { client.checkout_image(&device_id, &target, &checkout_id, &path).await }).await
    }
}

/// The icon asset a file or folder shows (as the transcript's file chips).
#[uniffi::export]
pub fn file_icon_name(path: String, is_dir: bool) -> String {
    if is_dir { "fileicon-folders-folder".to_owned() } else { crate::layout::file_icons::file_icon_asset(&path) }
}

fn file_lines(read: WorkspaceFileText) -> WorkspaceFile {
    let image = is_previewable_image_path(&read.path);
    let text = read.text.filter(|_| matches!(read.encoding, WorkspaceTextEncoding::Utf8 | WorkspaceTextEncoding::Utf8Bom));
    let mut file = PullRequestDiffFile {
        old_path: String::new(),
        status: PullRequestFileStatus::Modified,
        additions: 0,
        deletions: 0,
        binary: text.is_none() && !image,
        image,
        lines: Vec::new(),
        truncated: read.truncated,
        path: read.path,
    };
    if !image && let Some(text) = text {
        for (n, line) in text.lines().enumerate() {
            push(&mut file, PullRequestDiffLineKind::Context, None, Some(n as u32 + 1), line);
        }
        highlight(&mut file);
    }
    WorkspaceFile { file, checkout_id: read.checkout_id, size: read.size }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(path: &str, text: Option<&str>, encoding: WorkspaceTextEncoding) -> WorkspaceFileText {
        WorkspaceFileText {
            checkout_id: "c1".into(),
            path: path.into(),
            text: text.map(str::to_owned),
            content_hash: None,
            size: 0,
            modified_at: None,
            encoding,
            line_ending: None,
            read_only_reason: None,
            truncated: false,
        }
    }

    #[test]
    fn a_file_reads_as_numbered_coloured_context_lines() {
        let f = file_lines(read("src/lib.rs", Some("fn main() {\n\tlet x = 1;\n}\n"), WorkspaceTextEncoding::Utf8));
        assert_eq!(f.checkout_id, "c1");
        assert_eq!(f.file.lines.len(), 3);
        assert_eq!(f.file.lines[1].new_line, Some(2));
        assert_eq!(f.file.lines[1].old_line, None);
        assert_eq!(f.file.lines[1].text, "    let x = 1;");
        assert!(f.file.lines.iter().all(|l| l.kind == PullRequestDiffLineKind::Context));
        assert!(!f.file.lines[0].spans.is_empty(), "rust is coloured");
        assert!(!f.file.binary && !f.file.image);
    }

    #[test]
    fn pictures_and_binaries_carry_no_lines() {
        let png = file_lines(read("a.png", None, WorkspaceTextEncoding::Binary));
        assert!(png.file.image && !png.file.binary && png.file.lines.is_empty());
        let bin = file_lines(read("a.bin", None, WorkspaceTextEncoding::Binary));
        assert!(bin.file.binary && bin.file.lines.is_empty());
    }
}
