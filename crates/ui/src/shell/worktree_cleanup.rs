//! The Projects sidebar's project and worktree rows' context menu (New chat,
//! Create worktree…, Reveal in Finder, Delete worktree…), the Create worktree
//! dialog, and removing a linked worktree once nothing active runs in it:
//! offered after its last active chat is deleted, and from its row's menu.
//! Archiving never asks — an archived chat can come back.
use super::workspace_dialog::{workspace_mark, workspace_tone};
use super::*;
use crate::composer::{ComposerInput, ComposerInputEvent};
use commutator_proto::{ChangeRequestState, Chat};

/// A project or worktree row's context menu.
#[derive(Clone, Debug)]
pub(super) struct RowMenu {
    pub space_id: String,
    pub device_id: String,
    /// What Reveal in Finder opens: the project's folder or the worktree's.
    pub folder: String,
    /// A worktree row: the branch its New chat runs on (when known) and what
    /// Delete removes.
    pub worktree: Option<(Option<String>, WorktreeTarget)>,
    /// A worktree row's sidebar name, what its Rename… starts from.
    pub label: String,
    /// A project row, not one of its devices': Create worktree… offers each
    /// device holding the project.
    pub any_device: bool,
}

/// The Create worktree dialog, off a project row's menu.
pub(super) struct NewWorktree {
    space_id: String,
    device_id: String,
    repo_path: String,
    /// The project's checkouts on its devices, (space, device, path), when
    /// there's more than one to pick from.
    choices: Vec<(String, String, String)>,
    name: Entity<ComposerInput>,
    creating: bool,
    error: Option<SharedString>,
    focus_pending: bool,
    _events: gpui::Subscription,
}

/// A project row's menu, for its space.
pub(super) fn space_row_menu(space: &commutator_proto::Space) -> RowMenu {
    RowMenu {
        space_id: space.id.clone(),
        device_id: space.device_id.clone(),
        folder: space.path.clone(),
        worktree: None,
        label: String::new(),
        any_device: false,
    }
}

/// What the dialog's field becomes: its leading `commutator/` branch
/// prefix is dropped, then spaces to dashes, so "login fix" works.
fn worktree_name(text: &str) -> String {
    let typed = text.trim();
    let typed = typed.strip_prefix("commutator/").unwrap_or(typed);
    typed.split_whitespace().collect::<Vec<_>>().join("-")
}

/// A linked worktree of `repo_path` on `device_id`.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct WorktreeTarget {
    pub device_id: String,
    pub repo_path: String,
    pub worktree_path: String,
    /// Known from the sidebar's ref list; `None` until `ListRefs` names it.
    pub branch: Option<String>,
}

pub(super) struct WorktreeCleanup {
    target: WorktreeTarget,
    branch: String,
    /// Files with uncommitted changes; `None` when the check failed.
    dirty_files: Option<usize>,
    archived_chats: Vec<String>,
    /// Chats still active in it (the sidebar's open worktree): archived once
    /// it's gone, so none is left in a folder that isn't there.
    active_chats: Vec<String>,
    delete_archived: bool,
    error: Option<SharedString>,
}

/// A worktree being deleted on its host right now: its rows dim with a
/// spinner until the RPC answers.
impl Shell {
    pub(super) fn is_creating_worktree(&self, device_id: &str, repo_path: &str) -> bool {
        self.creating_worktrees.iter().any(|(device, path)| {
            device == device_id && same_path(path, repo_path)
        })
    }

    pub(super) fn is_deleting_worktree(&self, device_id: &str, path: &str) -> bool {
        self.deleting_worktrees.iter().any(|target| {
            target.device_id == device_id && same_path(&target.worktree_path, path)
        })
    }
}

fn trim_path(path: &str) -> &str {
    path.trim().trim_end_matches(['/', '\\'])
}

fn same_path(a: &str, b: &str) -> bool {
    trim_path(a) == trim_path(b)
}

/// The worktree `deleted` leaves with no active chat: its cwd when that is
/// not the project's own folder and no other unarchived chat on its device
/// runs there. Whether the folder is a linked worktree at all is `ListRefs`'
/// call.
fn orphaned_worktree<'a>(chats: &[Chat], deleted: &'a Chat, space_path: &str) -> Option<&'a str> {
    if deleted.archived {
        return None;
    }
    let cwd = deleted
        .cwd
        .as_deref()
        .filter(|cwd| !trim_path(cwd).is_empty())?;
    if same_path(cwd, space_path) {
        return None;
    }
    let busy = chats.iter().any(|chat| {
        chat.id != deleted.id
            && !chat.archived
            && chat.device_id == deleted.device_id
            && chat
                .cwd
                .as_deref()
                .is_some_and(|other| same_path(other, cwd))
    });
    (!busy).then_some(cwd)
}

impl Shell {
    /// A project row's menu: its space, when it has one (not "No project").
    pub(super) fn project_row_menu(&self, chat: &Chat, cx: &App) -> Option<RowMenu> {
        Some(space_row_menu(self.state.read(cx).space_for_chat(chat)?))
    }

    /// Start a chat in `space_id`, in the worktree that has `branch` checked
    /// out at `path` when given (the session runs in that folder, not the
    /// project's).
    fn new_chat_in(
        &mut self,
        space_id: String,
        worktree: Option<(String, String)>,
        cx: &mut Context<Self>,
    ) {
        self.worktree_menu = None;
        self.open_new_session(Some(space_id.clone()), cx);
        if let Some((branch, path)) = worktree {
            let pickers = self.composer.read(cx).pickers().clone();
            pickers.update(cx, |pickers, cx| {
                pickers.use_worktree(space_id, branch, path, cx)
            });
        }
        cx.notify();
    }

    fn open_new_worktree(&mut self, menu: RowMenu, cx: &mut Context<Self>) {
        self.worktree_menu = None;
        let name = cx.new(|cx| ComposerInput::new("Name (optional)", cx));
        // The field shows the whole branch name — `commutator/` then a
        // generated adjective-noun — all of it selected, so typing
        // replaces it wholesale; emptied, the host picks its own.
        name.update(cx, |input, cx| {
            let suggested = commutator_engine::repos::suggested_worktree_name();
            input.set_text(format!("commutator/{suggested}"), cx);
            input.select_all_text(cx);
        });
        let events = cx.subscribe(&name, |this: &mut Shell, _, event, cx| match event {
            ComposerInputEvent::Submitted => this.create_new_worktree(cx),
            ComposerInputEvent::Edited => {
                if let Some(dialog) = this.new_worktree.as_mut() {
                    dialog.error = None;
                }
                cx.notify();
            }
            _ => {}
        });
        let choices = menu
            .any_device
            .then(|| {
                let state = self.state.read(cx);
                let space = state.spaces.iter().find(|s| s.id == menu.space_id)?;
                let members = state.project_members(space);
                Some(
                    members
                        .into_iter()
                        .map(|s| (s.id.clone(), s.device_id.clone(), s.path.clone()))
                        .collect::<Vec<_>>(),
                )
            })
            .flatten()
            .filter(|choices| {
                choices.iter().any(|(_, device, _)| device != &menu.device_id)
            })
            .unwrap_or_default();
        self.new_worktree_device = Default::default();
        self.new_worktree = Some(NewWorktree {
            choices,
            space_id: menu.space_id,
            device_id: menu.device_id,
            repo_path: menu.folder,
            name,
            creating: false,
            error: None,
            focus_pending: true,
            _events: events,
        });
        cx.notify();
    }

    /// `CreateWorktree` off the project's current checkout, then a new chat
    /// in it, as its faint row's click starts. An empty name lets the host
    /// pick one.
    fn create_new_worktree(&mut self, cx: &mut Context<Self>) {
        let (engine, local) = {
            let state = self.state.read(cx);
            (state.engine().cloned(), state.local_device_id.clone())
        };
        let Some(dialog) = self.new_worktree.as_mut().filter(|d| !d.creating) else {
            return;
        };
        let Some(engine) = engine else {
            dialog.error = Some("Engine not connected".into());
            cx.notify();
            return;
        };
        let name = worktree_name(dialog.name.read(cx).text());
        let mut params = serde_json::Map::new();
        params.insert("repoPath".into(), dialog.repo_path.clone().into());
        params.insert("branch".into(), "HEAD".into());
        params.insert("spaceId".into(), dialog.space_id.clone().into());
        if !name.is_empty() {
            params.insert("name".into(), name.into());
        }
        if local.as_deref() != Some(dialog.device_id.as_str()) {
            params.insert("targetDeviceId".into(), dialog.device_id.clone().into());
        }
        dialog.creating = true;
        dialog.error = None;
        let space_id = dialog.space_id.clone();
        let device_id = dialog.device_id.clone();
        let repo_path = dialog.repo_path.clone();
        self.new_worktree = None;
        self.creating_worktrees
            .push((device_id.clone(), repo_path.clone()));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(methods::CREATE_WORKTREE, serde_json::Value::Object(params))
                .await
                .map_err(|error| error.to_string())
                .and_then(|value| {
                    serde_json::from_value::<commutator_proto::CreateWorktreeOutcome>(value)
                        .map_err(|error| error.to_string())
                });
            this.update(cx, |this, cx| {
                let outcome = match result {
                    Ok(outcome) => outcome,
                    Err(error) => {
                        this.creating_worktrees.retain(|(device, path)| {
                            device != &device_id || !same_path(path, &repo_path)
                        });
                        this.show_notice(
                            crate::toast::ToastKind::Error,
                            format!("Couldn’t create the worktree: {error}"),
                            cx,
                        );
                        cx.notify();
                        return;
                    }
                };
                this.creating_worktrees.retain(|(device, path)| {
                    device != &device_id || !same_path(path, &repo_path)
                });
                // Re-list the project's worktrees so its row shows up.
                this.sidebar_worktrees_for = None;
                this.new_chat_in(
                    space_id,
                    Some((outcome.worktree.branch, outcome.worktree.path)),
                    cx,
                );
                // The engine already started the setup Action: show its
                // terminal (or its error) on the new chat's canvas.
                let canvas = this.panel_key(cx);
                let target = (local.as_deref() != Some(device_id.as_str())).then(|| device_id.clone());
                this.attach_worktree_setup(
                    canvas,
                    outcome.setup_action,
                    outcome.setup_error,
                    target,
                    cx,
                );
            })
            .ok();
        })
        .detach();
    }

    /// Cancel or Escape: the dialog closes unless it's mid-create.
    pub(super) fn dismiss_new_worktree(&mut self, cx: &mut Context<Self>) {
        if self.new_worktree.as_ref().is_some_and(|d| !d.creating) {
            self.new_worktree = None;
            cx.notify();
        }
    }

    /// After a chat is deleted: offer its worktree if that was its last
    /// active chat.
    pub(super) fn offer_worktree_cleanup(&mut self, deleted: &Chat, cx: &mut Context<Self>) {
        let target = {
            let state = self.state.read(cx);
            let Some(space) = state.space_for_chat(deleted).filter(|s| s.git_detected) else {
                return;
            };
            let Some(path) = orphaned_worktree(&state.chats, deleted, &space.path) else {
                return;
            };
            WorktreeTarget {
                device_id: deleted.device_id.clone(),
                repo_path: space.path.clone(),
                worktree_path: path.to_string(),
                branch: None,
            }
        };
        self.begin_worktree_cleanup(target, false, cx);
    }

    /// The faint row's target: a worktree of `space_id` the sidebar listed.
    pub(super) fn closed_worktree_target(
        &self,
        space_id: &str,
        worktree_path: &str,
        branch: &str,
        cx: &App,
    ) -> Option<WorktreeTarget> {
        if trim_path(worktree_path).is_empty() {
            return None;
        }
        let space = self
            .state
            .read(cx)
            .spaces
            .iter()
            .find(|s| s.id == space_id)?;
        Some(WorktreeTarget {
            device_id: space.device_id.clone(),
            repo_path: space.path.clone(),
            worktree_path: worktree_path.to_string(),
            branch: Some(branch.to_string()),
        })
    }

    /// A merged pull request from one of the worktree's chats: the safest
    /// sign it has served its purpose.
    pub(super) fn worktree_merged(&self, target: &WorktreeTarget, cx: &App) -> bool {
        let state = self.state.read(cx);
        state.chats.iter().any(|chat| {
            chat.device_id == target.device_id
                && chat
                    .cwd
                    .as_deref()
                    .is_some_and(|cwd| same_path(cwd, &target.worktree_path))
                && state
                    .change_request_for_chat(chat)
                    .is_some_and(|pr| pr.state == ChangeRequestState::Merged)
        })
    }

    /// Confirm the worktree is a linked one (when the branch is unknown),
    /// count its uncommitted files, then show the dialog. `archive_if_gone`:
    /// a worktree row's Delete worktree…, where a worktree already deleted
    /// (its chats still listed) has its chats archived with no dialog.
    pub(super) fn begin_worktree_cleanup(
        &mut self,
        target: WorktreeTarget,
        archive_if_gone: bool,
        cx: &mut Context<Self>,
    ) {
        self.worktree_menu = None;
        if self.worktree_cleanup.is_some()
            || self.is_deleting_worktree(&target.device_id, &target.worktree_path)
        {
            return;
        }
        let (engine, local) = {
            let state = self.state.read(cx);
            (state.engine().cloned(), state.local_device_id.clone())
        };
        let Some(engine) = engine else {
            return;
        };
        let remote =
            (local.as_deref() != Some(target.device_id.as_str())).then(|| target.device_id.clone());
        cx.spawn(async move |this, cx| {
            let with_target = |mut params: serde_json::Map<String, serde_json::Value>| {
                if let Some(device) = &remote {
                    params.insert("targetDeviceId".into(), device.clone().into());
                }
                serde_json::Value::Object(params)
            };
            let branch = match target.branch.clone() {
                Some(branch) => branch,
                None => {
                    let mut params = serde_json::Map::new();
                    params.insert("repoPath".into(), target.repo_path.clone().into());
                    let Ok(value) = engine
                        .client()
                        .call(methods::LIST_REFS, with_target(params))
                        .await
                    else {
                        return;
                    };
                    let Ok(refs) = serde_json::from_value::<Vec<commutator_proto::RepoRef>>(value)
                    else {
                        return;
                    };
                    // Not a linked worktree: a subfolder or the main checkout
                    // (nothing to offer), or one already deleted.
                    let Some(found) = refs.into_iter().find(|r| {
                        r.worktree_path
                            .as_deref()
                            .is_some_and(|path| same_path(path, &target.worktree_path))
                    }) else {
                        let in_checkout = std::path::Path::new(trim_path(&target.worktree_path))
                            .starts_with(trim_path(&target.repo_path));
                        if archive_if_gone && !in_checkout {
                            this.update(cx, |this, cx| {
                                let ids: Vec<String> = this
                                    .state
                                    .read(cx)
                                    .chats
                                    .iter()
                                    .filter(|chat| {
                                        !chat.archived
                                            && chat.device_id == target.device_id
                                            && chat.cwd.as_deref().is_some_and(|cwd| {
                                                same_path(cwd, &target.worktree_path)
                                            })
                                    })
                                    .map(|chat| chat.id.clone())
                                    .collect();
                                for id in ids {
                                    this.set_chat_archived(id, true, cx);
                                }
                            })
                            .ok();
                        }
                        return;
                    };
                    found.name
                }
            };
            let mut params = serde_json::Map::new();
            params.insert("cwd".into(), target.worktree_path.clone().into());
            let dirty_files = engine
                .client()
                .call(methods::GET_CHECKOUT_DIFF, with_target(params))
                .await
                .ok()
                .and_then(|value| {
                    serde_json::from_value::<commutator_proto::CheckoutDiff>(value).ok()
                })
                .map(|diff| diff.files.len());
            this.update(cx, |this, cx| {
                if this.worktree_cleanup.is_some() {
                    return;
                }
                let (archived_chats, active_chats): (Vec<_>, Vec<_>) = this
                    .state
                    .read(cx)
                    .chats
                    .iter()
                    .filter(|chat| {
                        chat.device_id == target.device_id
                            && chat
                                .cwd
                                .as_deref()
                                .is_some_and(|cwd| same_path(cwd, &target.worktree_path))
                    })
                    .partition(|chat| chat.archived);
                let ids = |chats: Vec<&Chat>| chats.into_iter().map(|c| c.id.clone()).collect();
                let (archived_chats, active_chats) = (ids(archived_chats), ids(active_chats));
                this.worktree_cleanup = Some(WorktreeCleanup {
                    target,
                    branch,
                    dirty_files,
                    archived_chats,
                    active_chats,
                    delete_archived: false,
                    error: None,
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The dialog closes at once: the worktree's row dims with a spinner
    /// until the host answers, then drops with the refreshed refs (or the
    /// row comes back with an error toast).
    fn confirm_worktree_cleanup(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.worktree_cleanup.take() else {
            return;
        };
        let (engine, local) = {
            let state = self.state.read(cx);
            (state.engine().cloned(), state.local_device_id.clone())
        };
        let Some(engine) = engine else {
            self.show_notice(crate::toast::ToastKind::Error, "Engine not connected", cx);
            return;
        };
        let target = dialog.target.clone();
        // Stop every live chat in the checkout and archive it before the
        // folder is removed. The host may still be writing to that directory;
        // waiting until the delete RPC returns can leave those sessions
        // visible (or running against a missing cwd).
        let (archived_chats, active_chats): (Vec<_>, Vec<_>) = self
            .state
            .read(cx)
            .chats
            .iter()
            .filter(|chat| {
                chat.device_id == target.device_id
                    && chat
                        .cwd
                        .as_deref()
                        .is_some_and(|cwd| same_path(cwd, &target.worktree_path))
            })
            .partition(|chat| chat.archived);
        let ids = |chats: Vec<&Chat>| chats.into_iter().map(|chat| chat.id.clone()).collect();
        let (archived_chats, active_chats): (Vec<String>, Vec<String>) =
            (ids(archived_chats), ids(active_chats));
        let mut chats_to_stop = active_chats.clone();
        chats_to_stop.extend(archived_chats.iter().cloned());
        for chat_id in &active_chats {
            self.set_chat_archived(chat_id.clone(), true, cx);
        }
        self.deleting_worktrees.push(target.clone());
        let mut params = serde_json::Map::new();
        params.insert("repoPath".into(), target.repo_path.clone().into());
        params.insert("worktreePath".into(), target.worktree_path.clone().into());
        if local.as_deref() != Some(target.device_id.as_str()) {
            params.insert("targetDeviceId".into(), target.device_id.clone().into());
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            // Send stop commands to the host before removing the checkout.
            // Some chats may have become idle since the cleanup dialog opened,
            // so a rejected/no-op interrupt must not block the deletion.
            for chat_id in &chats_to_stop {
                let _ = engine
                    .client()
                    .call(methods::QUEUE_COMMAND, crate::composer::interrupt_params(chat_id))
                    .await;
            }
            let result = engine
                .client()
                .call(methods::DELETE_WORKTREE, serde_json::Value::Object(params))
                .await;
            this.update(cx, |this, cx| {
                this.deleting_worktrees.retain(|deleting| {
                    deleting.device_id != target.device_id
                        || !same_path(&deleting.worktree_path, &target.worktree_path)
                });
                if let Err(error) = result {
                    this.show_notice(
                        crate::toast::ToastKind::Error,
                        format!("Couldn’t delete the worktree: {error}"),
                        cx,
                    );
                    cx.notify();
                    return;
                }
                if dialog.delete_archived {
                    for chat_id in archived_chats {
                        this.delete_chat(chat_id, cx);
                    }
                }
                // Drop its faint row now and re-list the project's worktrees.
                for refs in this.sidebar_worktrees.values_mut() {
                    refs.retain(|r| {
                        r.worktree_path
                            .as_deref()
                            .is_none_or(|path| !same_path(path, &target.worktree_path))
                    });
                }
                this.sidebar_worktrees_for = None;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn render_row_menu(&self, menu: RowMenu, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let item = |id: &'static str, glyph: &'static str, label: &'static str| {
            popover::menu_row_nav(theme, false, false, id)
                .id(id)
                .child(icon(glyph).size(px(14.0)).text_color(theme.text_muted))
                .child(label)
        };
        let local = self.state.read(cx).local_device_id.as_deref() == Some(menu.device_id.as_str());
        let reveal_label = if cfg!(target_os = "macos") {
            "Reveal in Finder"
        } else {
            "Show in File Manager"
        };
        // A worktree whose branch isn't known yet can't be picked for a chat.
        let new_chat = match &menu.worktree {
            Some((None, _)) => None,
            Some((Some(branch), target)) => {
                Some(Some((branch.clone(), target.worktree_path.clone())))
            }
            None => Some(None),
        };
        let mut card = popover::popover_card(theme)
            .w(px(200.0))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.worktree_menu = None;
                cx.notify();
            }));
        if let Some(worktree) = new_chat {
            let space_id = menu.space_id.clone();
            card = card.child(item("row-menu-new-chat", icons::PEN_NEW_SQUARE, "New chat").on_click(
                cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.new_chat_in(space_id.clone(), worktree.clone(), cx);
                }),
            ));
        }
        if menu.worktree.is_none() {
            let open = menu.clone();
            card = card.child(
                item("row-menu-new-worktree", icons::WORKTREE, "Create worktree…").on_click(
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.open_new_worktree(open.clone(), cx);
                    }),
                ),
            );
        }
        // Finder opens this Mac's folders only.
        if local {
            let folder = menu.folder.clone();
            card = card.child(item("row-menu-reveal", icons::FOLDER, reveal_label).on_click(
                cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.worktree_menu = None;
                    cx.reveal_path(std::path::Path::new(&folder));
                    cx.notify();
                }),
            ));
        }
        if let Some((_, target)) = &menu.worktree {
            let key = format!("{}:{}", target.device_id, trim_path(&target.worktree_path));
            let label = menu.label.clone();
            card = card.child(item("row-menu-rename", icons::PEN, "Rename…").on_click(
                cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.worktree_menu = None;
                    this.open_rename_worktree(key.clone(), label.clone(), cx);
                }),
            ));
        }
        if let Some((_, target)) = menu.worktree {
            card = card.child(popover::menu_separator()).child(
                popover::menu_row_nav(theme, false, false, "row-menu-delete")
                    .id("row-menu-delete")
                    .text_color(theme.danger)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.begin_worktree_cleanup(target.clone(), true, cx);
                        cx.notify();
                    }))
                    .child(
                        icon(icons::TRASH_BIN_MINIMALISTIC)
                            .size(px(14.0))
                            .text_color(theme.danger),
                    )
                    .child("Delete worktree…"),
            );
        } else {
            // A project goes to another workspace whole, so any of its rows
            // offers it.
            let here = self.workspace_ix_of(Some(&menu.space_id), cx);
            let workspaces = &self.settings.sidebar_workspaces;
            card = card.child(popover::menu_separator());
            for (ix, workspace) in workspaces.iter().enumerate().filter(|(ix, _)| *ix != here) {
                let space_id = menu.space_id.clone();
                let id = SharedString::from(format!("row-menu-workspace-{}", workspace.id));
                card = card.child(
                    popover::menu_row_nav(theme, false, false, id.clone())
                        .id(id)
                        .child(
                            div().w(px(14.0)).flex().justify_center().child(workspace_mark(
                                workspace.icon.as_deref(),
                                &workspace.name,
                                14.0,
                                workspace_tone(workspace.color, theme),
                            )),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .child(format!("Move to {}", workspace.name)),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.worktree_menu = None;
                            let ids = this.project_space_ids(&space_id, cx);
                            this.move_to_workspace(ids, ix, cx);
                        })),
                );
            }
            let space_id = menu.space_id.clone();
            card = card.child(
                popover::menu_row_nav(theme, false, false, "row-menu-new-workspace")
                    .id("row-menu-new-workspace")
                    .child(icon(icons::PLUS).size(px(14.0)).text_color(theme.text_muted))
                    .child("Move to new workspace…")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.worktree_menu = None;
                        this.open_workspace_dialog(None, Some(&space_id), cx);
                    })),
            );
            // A project row: the same confirm as the space menu's Remove….
            let space_id = menu.space_id.clone();
            card = card.child(popover::menu_separator()).child(
                popover::menu_row_nav(theme, false, false, "row-menu-remove-project")
                    .id("row-menu-remove-project")
                    .text_color(theme.danger)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.worktree_menu = None;
                        this.delete_space_confirm = Some(space_id.clone());
                        cx.notify();
                    }))
                    .child(
                        icon(icons::TRASH_BIN_MINIMALISTIC)
                            .size(px(14.0))
                            .text_color(theme.danger),
                    )
                    .child("Remove project…"),
            );
        }
        card.into_any_element()
    }

    fn render_new_worktree_dialog(
        &mut self,
        viewport: gpui::Size<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let dialog = self.new_worktree.as_mut()?;
        if std::mem::take(&mut dialog.focus_pending) {
            window.focus(&dialog.name.focus_handle(cx), cx);
        }
        let theme = Theme::of(cx).for_popup();
        let creating = dialog.creating;
        let error = dialog.error.clone();
        let name = dialog.name.clone();
        let device_select = (!dialog.choices.is_empty()).then(|| {
            let selected = dialog
                .choices
                .iter()
                .position(|(space, _, _)| space == &dialog.space_id)
                .unwrap_or(0);
            let state = self.state.read(cx);
            let now = Utc::now();
            let options: Vec<_> = dialog
                .choices
                .iter()
                .map(|(_, device, path)| {
                    let name = state.device_name(device).unwrap_or("Unknown device");
                    let option = crate::settings::widgets::SelectOption::new(name.to_string());
                    // Two checkouts on one device tell apart by folder.
                    if dialog.choices.iter().filter(|(_, d, _)| d == device).count() > 1 {
                        option.detail(path.clone())
                    } else if !state.device_online(device, now) {
                        option.detail("Offline")
                    } else {
                        option
                    }
                })
                .collect();
            (options, selected)
        });
        let project = trim_path(&dialog.repo_path)
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or_default()
            .to_string();
        let card = popover::dialog_card(&theme)
            .w(px(400.0))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.dismiss_new_worktree(cx);
                }
            }))
            .child(popover::dialog_title(&theme, "Create worktree"))
            .child(div().mt(px(6.0)).child(popover::dialog_body(
                &theme,
                format!(
                    "A new checkout of \u{201C}{project}\u{201D} on its own commutator/<name> branch, off the current one. Leave the name empty for a generated one."
                ),
            )))
            .children(device_select.map(|(options, selected)| {
                div()
                    .mt(px(12.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(crate::typography::ui_rems(13.0))
                            .text_color(theme.text)
                            .child("Device"),
                    )
                    .child(
                        crate::settings::widgets::select(
                            "new-worktree-device",
                            "Device",
                            &theme,
                            |this: &mut Shell| &mut this.new_worktree_device,
                        )
                        .options(options, selected)
                        .width(220.0)
                        .in_dialog()
                        .on_select(|this, ix, _, cx| {
                            if let Some(dialog) = this.new_worktree.as_mut()
                                && let Some((space, device, path)) = dialog.choices.get(ix).cloned()
                            {
                                (dialog.space_id, dialog.device_id, dialog.repo_path) =
                                    (space, device, path);
                            }
                            cx.notify();
                        })
                        .render(&self.new_worktree_device, cx),
                    )
            }))
            .child(
                div()
                    .mt(px(12.0))
                    .child(popover::dialog_field(name.into_any_element())),
            )
            .children(error.map(|error| {
                div()
                    .mt(px(10.0))
                    .text_size(crate::typography::ui_rems(12.0))
                    .text_color(theme.danger)
                    .child(error)
            }))
            .child(
                div()
                    .mt(px(16.0))
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap(px(8.0))
                    .child(
                        popover::btn_ghost(&theme, "Cancel", "new-worktree-cancel")
                            .id("new-worktree-cancel")
                            .on_click(cx.listener(|this, _, _, cx| this.dismiss_new_worktree(cx))),
                    )
                    .child(
                        popover::btn_primary(&theme, if creating { "Creating…" } else { "Create" })
                            .id("new-worktree-create")
                            .opacity(if creating { 0.6 } else { 1.0 })
                            .on_click(cx.listener(|this, _, _, cx| this.create_new_worktree(cx))),
                    ),
            )
            .into_any_element();
        Some(popover::modal("new-worktree-dialog", viewport, card))
    }

    pub(super) fn render_worktree_cleanup_overlays(
        &mut self,
        viewport: gpui::Size<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = Theme::of(cx).for_popup();
        let mut overlays = Vec::new();
        if let Some((menu, position)) = self.worktree_menu.clone() {
            let card = self.render_row_menu(menu, &theme, cx);
            overlays.push(popover::menu_at("worktree-context-menu", position, card, None));
        }
        overlays.extend(self.render_new_worktree_dialog(viewport, window, cx));
        let Some(dialog) = self.worktree_cleanup.as_ref() else {
            return overlays;
        };
        let folder = trim_path(&dialog.target.worktree_path)
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or_default()
            .to_string();
        let branch_line = if dialog.branch.starts_with("commutator/") {
            format!("Its branch {} is deleted too.", dialog.branch)
        } else {
            format!("The branch {} stays.", dialog.branch)
        };
        let chats_line = match dialog.active_chats.len() {
            0 => String::new(),
            1 => " Its chat is archived.".to_string(),
            n => format!(" Its {n} chats are archived."),
        };
        let body = format!(
            "\u{201C}{folder}\u{201D} is removed from disk ({}). {branch_line}{chats_line}",
            dialog.target.worktree_path
        );
        let warning: Option<SharedString> = match dialog.dirty_files {
            Some(0) => None,
            Some(1) => Some("1 file with uncommitted changes will be lost.".into()),
            Some(n) => Some(format!("{n} files with uncommitted changes will be lost.").into()),
            None => Some("Couldn’t check for uncommitted changes.".into()),
        };
        let archived = dialog.archived_chats.len();
        let delete_archived = dialog.delete_archived;
        let error = dialog.error.clone();
        let checkbox = (archived > 0).then(|| {
            div()
                .id("worktree-cleanup-archived")
                .mt(px(14.0))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .cursor_pointer()
                .role(gpui::Role::CheckBox)
                .aria_toggled(if delete_archived {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(dialog) = this.worktree_cleanup.as_mut() {
                        dialog.delete_archived = !dialog.delete_archived;
                    }
                    cx.notify();
                }))
                .child(
                    div()
                        .size(px(14.0))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(4.0))
                        .border_1()
                        .border_color(if delete_archived {
                            theme.accent
                        } else {
                            theme.border_strong
                        })
                        .when(delete_archived, |el| {
                            el.bg(theme.accent)
                                .child(icon(icons::CHECK).size(px(10.0)).text_color(theme.surface))
                        }),
                )
                .child(
                    div()
                        .text_size(crate::typography::ui_rems(13.0))
                        .text_color(theme.text)
                        .child(if archived == 1 {
                            "Also delete its archived chat".to_string()
                        } else {
                            format!("Also delete its {archived} archived chats")
                        }),
                )
        });
        let card = popover::dialog_card(&theme)
            .child(popover::dialog_title(&theme, "Delete worktree?"))
            .child(div().mt(px(6.0)).child(popover::dialog_body(&theme, body)))
            .children(warning.map(|warning| {
                div()
                    .mt(px(10.0))
                    .text_size(crate::typography::ui_rems(13.0))
                    .text_color(theme.danger)
                    .child(warning)
            }))
            .children(checkbox)
            .children(error.map(|error| {
                div()
                    .mt(px(10.0))
                    .text_size(crate::typography::ui_rems(12.0))
                    .text_color(theme.danger)
                    .child(error)
            }))
            .child(
                div()
                    .mt(px(16.0))
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap(px(8.0))
                    .child(
                        popover::btn_ghost(&theme, "Keep", "worktree-cleanup-keep")
                            .id("worktree-cleanup-keep")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.worktree_cleanup = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        popover::btn_danger(&theme, "Delete worktree")
                            .id("worktree-cleanup-confirm")
                            .on_click(cx.listener(|this, _, _, cx| this.confirm_worktree_cleanup(cx))),
                    ),
            )
            .into_any_element();
        overlays.push(popover::modal("worktree-cleanup-dialog", viewport, card));
        overlays
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat(id: &str, cwd: &str, archived: bool) -> Chat {
        serde_json::from_value(serde_json::json!({
            "id": id, "title": id, "deviceId": "mac", "archived": archived,
            "cwd": cwd, "createdAt": "2026-11-25T00:00:00Z"
        }))
        .unwrap()
    }

    #[gpui::test]
    fn a_project_row_on_two_devices_asks_which_device(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            gpui_base::init(cx);
            cx.set_global(Theme::default());
            crate::app_menus::init(cx);
            crate::history::init(
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
                cx,
            );
        });
        let window = cx.add_window(|_, cx| {
            let state = cx.new(|_| crate::state::AppState::new());
            Shell::new(
                state,
                EngineBootConfig {
                    data_dir: dir.path().into(),
                    ipc_port: 0,
                    default_harness: commutator_proto::HarnessId::Mock,
                },
                cx,
            )
        });
        window
            .update(cx, |shell, _, cx| {
                shell.state.update(cx, |state, _| {
                    state.local_device_id = Some("local".into());
                    state.spaces = [("l", "local"), ("r", "remote")]
                        .into_iter()
                        .map(|(id, device)| {
                            serde_json::from_value(serde_json::json!({
                                "id": id, "deviceId": device, "path": format!("/{device}/app"),
                                "repositoryId": "github.com/o/app", "createdAt": "2026-11-25T00:00:00Z"
                            }))
                            .unwrap()
                        })
                        .collect();
                });
                let local = space_row_menu(&shell.state.read(cx).spaces[0]);
                // A device's row knows its device.
                shell.open_new_worktree(local.clone(), cx);
                assert!(shell.new_worktree.as_ref().unwrap().choices.is_empty());
                // The project's row offers both.
                shell.open_new_worktree(RowMenu { any_device: true, ..local }, cx);
                let devices: Vec<_> = shell.new_worktree.as_ref().unwrap().choices.iter()
                    .map(|(_, device, _)| device.as_str())
                    .collect();
                assert_eq!(devices, ["local", "remote"]);
                shell.dismiss_new_worktree(cx);
            })
            .unwrap();
        cx.run_until_parked();
    }

    #[test]
    fn a_typed_worktree_name_dashes_its_spaces() {
        assert_eq!(worktree_name("  login  fix "), "login-fix");
        assert_eq!(worktree_name("   "), "");
        // The field's `commutator/` branch prefix doesn't become the name.
        assert_eq!(worktree_name("commutator/login fix"), "login-fix");
        assert_eq!(worktree_name("commutator/"), "");
    }

    #[test]
    fn only_the_last_active_chat_in_a_worktree_orphans_it() {
        let repo = "/src/app";
        let wt = "/wt/app/fix";
        let a = chat("a", wt, false);
        // Another active chat there keeps it busy; an archived one doesn't.
        let chats = vec![a.clone(), chat("b", "/wt/app/fix/", false)];
        assert_eq!(orphaned_worktree(&chats, &a, repo), None);
        let chats = vec![a.clone(), chat("b", wt, true)];
        assert_eq!(orphaned_worktree(&chats, &a, repo), Some(wt));
        // The project's own folder is never offered, nor an archived chat.
        let main = chat("m", "/src/app/", false);
        assert_eq!(orphaned_worktree(&[main.clone()], &main, repo), None);
        let old = chat("o", wt, true);
        assert_eq!(orphaned_worktree(&[old.clone()], &old, repo), None);
    }
}
