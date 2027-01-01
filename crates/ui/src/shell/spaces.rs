//! Spaces sidebar: the space-filter dropdown (searchable, with "All projects"),
//! the filtered Sessions list, and the add-space palette (device
//! tabs + filtered folder browser).
//!
//! A space = a synced (device, folder) pair. Spaces stopped being a
//! navigation spine when tabs went device-local: the dropdown only FILTERS
//! the sidebar's session list (never the tab strip) and hosts space
//! management (add via the palette; rename/delete via row context menus).
//! Child module of `shell` so it renders straight off `Shell`'s private state.

use super::*;
use crate::pickers::{
    breadcrumbs, browser_rows, completion_prefix_len, folder_path_key, parent_path,
    same_folder_path,
};
use gpui::{FocusHandle, Window};
use std::collections::{HashMap, HashSet};
use commutator_proto::{
    ChatIndicator, Device, DriveEntry, DriveListing, FolderListing, HomeFolderMatch,
    HomeFolderSearchResult, SearchHomeFoldersRequest, Space,
};

/// Promote the user's ordered pins above the untouched activity projection.
/// Every unpinned id keeps exactly the relative order supplied by recency.
pub(super) fn project_pinned_first(recency_ids: &[String], pinned_ids: &[String]) -> Vec<String> {
    let active: HashSet<&str> = recency_ids.iter().map(String::as_str).collect();
    let pinned: HashSet<&str> = pinned_ids.iter().map(String::as_str).collect();
    let mut seen = HashSet::new();
    pinned_ids
        .iter()
        .filter(|id| active.contains(id.as_str()))
        .chain(
            recency_ids
                .iter()
                .filter(|id| !pinned.contains(id.as_str())),
        )
        .filter(|id| seen.insert(id.as_str()))
        .cloned()
        .collect()
}

/// Move only the dragged pin. Every other pin, including hidden/archived pins,
/// keeps its relative order; no other position needs to be written.
pub(super) fn reorder_visible_pins(
    pinned_ids: &[String],
    visible_ids: &[String],
    from: usize,
    to: usize,
) -> Vec<String> {
    if from >= visible_ids.len() || to >= visible_ids.len() || from == to {
        return pinned_ids.to_vec();
    }

    let moved = &visible_ids[from];
    let anchor = &visible_ids[to];
    let mut result: Vec<_> = pinned_ids
        .iter()
        .filter(|id| *id != moved)
        .cloned()
        .collect();
    let Some(index) = result.iter().position(|id| id == anchor) else {
        return pinned_ids.to_vec();
    };
    result.insert(index + usize::from(from < to), moved.clone());
    result
}

/// Remove only ids absent from the workspace. Archived sessions remain known
/// so unarchiving restores their local pin and position.
pub(super) fn retain_known_pins(
    pinned_ids: &mut Vec<String>,
    known_chat_ids: &HashSet<String>,
) -> bool {
    let before = pinned_ids.len();
    let mut seen = HashSet::new();
    pinned_ids.retain(|id| known_chat_ids.contains(id) && seen.insert(id.clone()));
    pinned_ids.len() != before
}

/// Convert viewport coordinates to the first pinned row, below its disclosure.
fn pinned_session_pointer_y(pointer_y: f32, viewport_top: f32, scroll_top: f32) -> f32 {
    pointer_y - viewport_top + scroll_top
        - super::SIDEBAR_LIST_PAD_TOP
        - SIDEBAR_DISCLOSURE_HEADER_HEIGHT
        - SIDEBAR_DISCLOSURE_BODY_INSET
}

#[cfg(test)]
pub(super) fn pinned_session_drop_index(rel_y: f32, count: usize) -> Option<usize> {
    if count == 0 {
        return None;
    }
    let height = count as f32 * super::SIDEBAR_SESSION_SLOT - super::SIDEBAR_LIST_GAP;
    (rel_y >= 0.0 && rel_y <= height)
        .then(|| ((rel_y / super::SIDEBAR_SESSION_SLOT).floor() as usize).min(count - 1))
}

/// Hit testing shares the exact row metrics used by layout, including mixed PR rows.
pub(super) fn row_drop_index(y: f32, heights: &[f32], clamp: bool) -> Option<usize> {
    if heights.is_empty() {
        return None;
    }
    let total =
        heights.iter().sum::<f32>() + heights.len().saturating_sub(1) as f32 * SIDEBAR_LIST_GAP;
    if !clamp && !(0.0..=total).contains(&y) {
        return None;
    }
    let mut bottom = 0.0;
    for (index, height) in heights.iter().enumerate() {
        bottom += height + SIDEBAR_LIST_GAP;
        if y < bottom {
            return Some(index);
        }
    }
    Some(heights.len() - 1)
}

/// Keep a sidebar-wide drag physically bounded to the pinned section. The
/// strict drop helper above still identifies whether the pointer is actually
/// inside the section; this helper supplies the nearest valid pinned slot
/// while the pointer is over regular sessions.
#[cfg(test)]
pub(super) fn pinned_session_clamped_index(rel_y: f32, count: usize) -> Option<usize> {
    if count == 0 {
        return None;
    }
    Some(((rel_y.max(0.0) / super::SIDEBAR_SESSION_SLOT).floor() as usize).min(count - 1))
}

/// A drop can change pin membership or pinned order, never activity ordering.
fn sidebar_session_drop_pins(
    saved: &[String],
    visible: &[String],
    chat_id: &str,
    target: SidebarSessionDrop,
) -> Vec<String> {
    let mut next = saved.to_vec();
    match target {
        SidebarSessionDrop::Regular => next.retain(|id| id != chat_id),
        SidebarSessionDrop::Pinned(index) => {
            if let Some(from) = visible.iter().position(|id| id == chat_id) {
                return reorder_visible_pins(saved, visible, from, index.min(visible.len() - 1));
            }
            if saved.iter().any(|id| id == chat_id) {
                return next;
            }
            let insertion = visible
                .get(index)
                .and_then(|anchor| next.iter().position(|id| id == anchor))
                .or_else(|| {
                    visible
                        .last()
                        .and_then(|anchor| next.iter().position(|id| id == anchor))
                        .map(|ix| ix + 1)
                })
                .unwrap_or(next.len());
            next.insert(insertion, chat_id.to_owned());
        }
    }
    next
}

/// Preview geometry only: regular ordering is never persisted by a drag.
fn sidebar_gap_offset(row: usize, source: Option<usize>, boundary: usize, height: f32) -> f32 {
    match source {
        Some(source) if row == source => 0.0,
        Some(source) if row < source && row >= boundary => height,
        Some(source) if row > source && row < boundary => -height,
        None if row >= boundary => height,
        _ => 0.0,
    }
}

pub(super) fn pinned_drag_scroll_delta(
    pointer_y: f32,
    viewport_top: f32,
    viewport_bottom: f32,
) -> f32 {
    if viewport_bottom <= viewport_top {
        return 0.0;
    }
    if pointer_y < viewport_top + super::SIDEBAR_DRAG_SCROLL_BAND {
        let penetration = ((viewport_top + super::SIDEBAR_DRAG_SCROLL_BAND - pointer_y)
            / super::SIDEBAR_DRAG_SCROLL_BAND)
            .clamp(0.0, 1.0);
        -super::SIDEBAR_DRAG_SCROLL_MAX * penetration
    } else if pointer_y > viewport_bottom - super::SIDEBAR_DRAG_SCROLL_BAND {
        let penetration = ((pointer_y - (viewport_bottom - super::SIDEBAR_DRAG_SCROLL_BAND))
            / super::SIDEBAR_DRAG_SCROLL_BAND)
            .clamp(0.0, 1.0);
        super::SIDEBAR_DRAG_SCROLL_MAX * penetration
    } else {
        0.0
    }
}

#[cfg(test)]
mod pinned_session_tests {
    fn pin_change(id: &str) -> commutator_proto::SidebarPinChange {
        commutator_proto::SidebarPinChange::Pin {
            session_id: id.into(),
            after: None,
            before: None,
        }
    }
    use super::{
        pinned_drag_scroll_delta, pinned_drag_scroll_step, pinned_drag_snapshot_is_valid,
        pinned_session_clamped_index, pinned_session_drop_index, project_pinned_first,
        reorder_visible_pins, retain_known_pins,
    };
    use std::collections::HashSet;

    fn ids(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_string()).collect()
    }

    fn pin_test_shell(
        cx: &mut gpui::TestAppContext,
        path: &std::path::Path,
    ) -> gpui::WindowHandle<super::Shell> {
        use super::*;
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
        cx.add_window(|_, cx| {
            let state = cx.new(|_| AppState::new());
            Shell::new(
                state,
                EngineBootConfig {
                    data_dir: path.into(),
                    ipc_port: 0,
                    default_harness: commutator_proto::HarnessId::Mock,
                },
                cx,
            )
        })
    }

    fn remote_pin_state(state: &mut super::AppState, synced: bool, initialized: bool) {
        state.workspace_scope = Some(commutator_proto::WorkspaceScope::Synced);
        state.auth = Some(commutator_proto::AuthState::SignedIn {
            user: commutator_proto::UserProfile {
                id: "user".into(),
                email: "test@example.com".into(),
                name: None,
                picture: None,
            },
            org_id: Some("org".into()),
        });
        state.sidebar_preferences.synced = synced;
        state.sidebar_preferences.initialized = initialized;
    }

    fn pin_test_chat(id: &str) -> commutator_proto::Chat {
        serde_json::from_value(serde_json::json!({
            "id": id, "title": id, "deviceId": "local", "archived": false,
            "createdAt": chrono::Utc::now(),
        }))
        .unwrap()
    }

    /// The engine's requests, less the browser-request watch the shell opens
    /// as soon as it has an engine: these tests only follow the pin writes.
    struct PinRequests(tokio::sync::mpsc::Receiver<String>);

    impl PinRequests {
        fn try_recv(&mut self) -> Result<String, tokio::sync::mpsc::error::TryRecvError> {
            loop {
                let request = self.0.try_recv()?;
                if !request.contains("\"WatchBrowserRequests\"") {
                    return Ok(request);
                }
            }
        }
    }

    fn pin_test_engine() -> (
        crate::state::EngineHandle,
        PinRequests,
        tokio::sync::mpsc::Sender<String>,
    ) {
        let (out, requests) = tokio::sync::mpsc::channel(16);
        let (replies, inbound) = tokio::sync::mpsc::channel(16);
        (
            crate::state::EngineHandle::from_test_client(commutator_rpc::RpcClient::new(out, inbound)),
            PinRequests(requests),
            replies,
        )
    }

    fn pin_snapshot(revision: u64, pins: &[&str]) -> commutator_proto::SidebarPreferencesState {
        commutator_proto::SidebarPreferencesState {
            revision,
            synced: true,
            initialized: true,
            pinned_session_ids: ids(pins),
        }
    }

    fn deliver_pin_rpc_reply(
        runtime: &tokio::runtime::Runtime,
        replies: &tokio::sync::mpsc::Sender<String>,
        reply: serde_json::Value,
    ) {
        // The current-thread reactor drains the actual RpcClient reader before
        // GPUI resumes. No wall-clock sleeps or hand-invoked completion handlers.
        runtime.block_on(async {
            replies.send(reply.to_string()).await.unwrap();
            tokio::time::timeout(std::time::Duration::from_secs(1), async {
                while replies.capacity() < replies.max_capacity() {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
        });
    }

    #[gpui::test]
    fn sidebar_rpc_replies_dispatch_each_queued_drop_once_and_recover_rejection(
        cx: &mut gpui::TestAppContext,
    ) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _guard = runtime.enter();
        let (engine, mut requests, replies) = pin_test_engine();
        let dir = tempfile::tempdir().unwrap();
        let window = pin_test_shell(cx, dir.path());
        window
            .update(cx, |shell, _, cx| {
                shell.state.update(cx, |state, _| {
                    remote_pin_state(state, true, true);
                    state.set_test_engine(engine);
                });
                let key = shell.active_sidebar_pin_profile_key(cx).unwrap();
                shell.apply_sidebar_pin_change(key.clone(), pin_change("first"), cx);
                shell.apply_sidebar_pin_change(key, pin_change("second"), cx);
            })
            .unwrap();
        cx.run_until_parked();
        let first: serde_json::Value = serde_json::from_str(&requests.try_recv().unwrap()).unwrap();
        assert_eq!(
            first["params"]["change"],
            serde_json::to_value(pin_change("first")).unwrap()
        );
        assert!(requests.try_recv().is_err());
        deliver_pin_rpc_reply(
            &runtime,
            &replies,
            serde_json::json!({"id": first["id"], "ok": {"ok": true, "sidebarPreferences": pin_snapshot(1, &["first"])}}),
        );
        cx.run_until_parked();
        let second: serde_json::Value =
            serde_json::from_str(&requests.try_recv().unwrap()).unwrap();
        assert_eq!(
            second["params"]["change"],
            serde_json::to_value(pin_change("second")).unwrap()
        );
        assert!(requests.try_recv().is_err());
        window
            .update(cx, |shell, _, cx| {
                assert_eq!(shell.active_sidebar_pins(cx), ids(&["first", "second"]));
                assert_eq!(
                    shell.state.read(cx).sidebar_preferences.pinned_session_ids,
                    ids(&["first"])
                );
                shell.state.update(cx, |state, _| {
                    state.apply_sidebar_preferences(pin_snapshot(3, &["remote"]));
                });
            })
            .unwrap();
        deliver_pin_rpc_reply(
            &runtime,
            &replies,
            serde_json::json!({"id": second["id"], "err": "rejected by test registry"}),
        );
        cx.run_until_parked();
        window
            .update(cx, |shell, _, cx| {
                assert_eq!(shell.active_sidebar_pins(cx), ids(&["remote"]));
                assert!(shell.sidebar_pin_write.is_none());
                assert!(
                    shell
                        .sidebar_notice
                        .as_deref()
                        .unwrap()
                        .contains("rejected by test registry")
                );
            })
            .unwrap();
        assert!(requests.try_recv().is_err());
    }

    #[gpui::test]
    fn sidebar_rpc_timeout_blocks_overtaking_until_the_late_reply_arrives(
        cx: &mut gpui::TestAppContext,
    ) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _guard = runtime.enter();
        let (engine, mut requests, replies) = pin_test_engine();
        let dir = tempfile::tempdir().unwrap();
        let window = pin_test_shell(cx, dir.path());
        window
            .update(cx, |shell, _, cx| {
                shell.state.update(cx, |state, _| {
                    remote_pin_state(state, true, true);
                    state.set_test_engine(engine);
                    state.sidebar_preferences = pin_snapshot(1, &["confirmed"]);
                });
                let key = shell.active_sidebar_pin_profile_key(cx).unwrap();
                shell.apply_sidebar_pin_change(key.clone(), pin_change("slow"), cx);
                shell.apply_sidebar_pin_change(key, pin_change("queued"), cx);
            })
            .unwrap();
        cx.run_until_parked();
        let request: serde_json::Value =
            serde_json::from_str(&requests.try_recv().unwrap()).unwrap();
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(21));
        cx.run_until_parked();
        window
            .update(cx, |shell, _, cx| {
                assert!(shell.sidebar_pin_write.as_ref().unwrap().unconfirmed);
                assert_eq!(shell.active_sidebar_pins(cx), ids(&["confirmed"]));
                let key = shell.active_sidebar_pin_profile_key(cx).unwrap();
                assert!(!shell.apply_sidebar_pin_change(key, pin_change("overtaking"), cx));
            })
            .unwrap();
        assert!(
            requests.try_recv().is_err(),
            "queued and fresh drops must not overtake the slow write"
        );
        deliver_pin_rpc_reply(
            &runtime,
            &replies,
            serde_json::json!({"id": request["id"], "ok": {"ok": true, "sidebarPreferences": pin_snapshot(2, &["slow"])}}),
        );
        cx.run_until_parked();
        window
            .update(cx, |shell, _, cx| {
                assert!(shell.sidebar_pin_write.is_none());
                assert_eq!(shell.active_sidebar_pins(cx), ids(&["slow"]));
                assert!(
                    shell.sidebar_notice.is_none(),
                    "late success must clear the waiting notice"
                );
                let key = shell.active_sidebar_pin_profile_key(cx).unwrap();
                assert!(shell.apply_sidebar_pin_change(key, pin_change("after-confirmation"), cx));
            })
            .unwrap();
        cx.run_until_parked();
        let next: serde_json::Value = serde_json::from_str(&requests.try_recv().unwrap()).unwrap();
        assert_eq!(
            next["params"]["change"],
            serde_json::to_value(pin_change("after-confirmation")).unwrap()
        );
        assert!(requests.try_recv().is_err());
    }

    #[gpui::test]
    fn sidebar_unconfirmed_write_stops_the_queue_without_overwriting_observed_pins(
        cx: &mut gpui::TestAppContext,
    ) {
        // RPC completion (including channel closure during teardown) must wake
        // GPUI on the deterministic test scheduler's owning thread.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _guard = runtime.enter();
        let (engine, _requests, _replies) = pin_test_engine();
        let dir = tempfile::tempdir().unwrap();
        let window = pin_test_shell(cx, dir.path());
        window
            .update(cx, |shell, _, cx| {
                shell.state.update(cx, |state, _| {
                    remote_pin_state(state, true, true);
                    state.set_test_engine(engine);
                    state.sidebar_preferences = pin_snapshot(2, &["confirmed"]);
                });
                let key = shell.active_sidebar_pin_profile_key(cx).unwrap();
                shell.apply_sidebar_pin_change(key.clone(), pin_change("first"), cx);
                shell.apply_sidebar_pin_change(key, pin_change("second"), cx);
                let id = shell.sidebar_pin_write.as_ref().unwrap().id;
                shell.mark_pin_write_unconfirmed(id, cx);
                assert!(shell.sidebar_pin_write.as_ref().unwrap().unconfirmed);
                assert_eq!(shell.active_sidebar_pins(cx), ids(&["confirmed"]));
                let key = shell.active_sidebar_pin_profile_key(cx).unwrap();
                assert!(!shell.apply_sidebar_pin_change(key, pin_change("third"), cx));
                assert_eq!(
                    shell.finish_sidebar_pin_write(id, Err("late error".into()), cx),
                    None
                );
                assert!(shell.sidebar_pin_write.is_none());
                shell.state.update(cx, |state, _| {
                    state.apply_sidebar_preferences(pin_snapshot(3, &["first"]));
                });
                assert_eq!(
                    shell.active_sidebar_pins(cx),
                    ids(&["first"]),
                    "a timed-out request may still commit and must be reconciled via its watch"
                );
            })
            .unwrap();
    }

    #[gpui::test]
    fn back_to_back_archives_both_reach_the_engine(cx: &mut gpui::TestAppContext) {
        // Archiving row after row (the next row slides under the pointer)
        // must not cancel the archive still in flight.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _guard = runtime.enter();
        let (engine, mut requests, _replies) = pin_test_engine();
        let dir = tempfile::tempdir().unwrap();
        let window = pin_test_shell(cx, dir.path());
        window
            .update(cx, |shell, _, cx| {
                shell.state.update(cx, |state, _| state.set_test_engine(engine));
                shell.set_chat_archived("a".into(), true, cx);
                shell.set_chat_archived("b".into(), true, cx);
            })
            .unwrap();
        cx.run_until_parked();
        let mut archived = Vec::new();
        while let Ok(request) = requests.try_recv() {
            let request: serde_json::Value = serde_json::from_str(&request).unwrap();
            archived.push(request["params"]["chatId"].as_str().unwrap().to_string());
        }
        assert_eq!(archived, ids(&["a", "b"]));
    }

    #[gpui::test]
    fn sidebar_optimistic_writes_preserve_newer_edits_and_watch_state_on_failure(
        cx: &mut gpui::TestAppContext,
    ) {
        // RPC completion (including channel closure during teardown) must wake
        // GPUI on the deterministic test scheduler's owning thread.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _guard = runtime.enter();
        let (engine, mut requests, _replies) = pin_test_engine();
        let dir = tempfile::tempdir().unwrap();
        let window = pin_test_shell(cx, dir.path());
        let write_id = window
            .update(cx, |shell, _, cx| {
                shell.state.update(cx, |state, _| {
                    remote_pin_state(state, false, true);
                    state.sidebar_preferences = pin_snapshot(1, &["original"]);
                    state.set_test_engine(engine);
                });
                let key = shell.active_sidebar_pin_profile_key(cx).unwrap();
                assert!(shell.apply_sidebar_pin_change(key.clone(), pin_change("first"), cx));
                assert!(shell.apply_sidebar_pin_change(key, pin_change("second"), cx));
                assert_eq!(
                    shell.active_sidebar_pins(cx),
                    ids(&["original", "first", "second"])
                );
                assert_eq!(
                    shell.state.read(cx).sidebar_preferences.pinned_session_ids,
                    ids(&["original"])
                );
                shell.sidebar_pin_write.as_ref().unwrap().id
            })
            .unwrap();
        cx.run_until_parked();
        let request: serde_json::Value =
            serde_json::from_str(&requests.try_recv().unwrap()).unwrap();
        assert_eq!(
            request["params"]["change"],
            serde_json::to_value(pin_change("first")).unwrap()
        );
        assert!(
            requests.try_recv().is_err(),
            "only one write may be in flight"
        );
        window
            .update(cx, |shell, _, cx| {
                shell.state.update(cx, |state, _| {
                    state.apply_sidebar_preferences(pin_snapshot(7, &["remote"]));
                });
                assert_eq!(
                    shell.finish_sidebar_pin_write(write_id, Err("rejected".into()), cx),
                    Some(pin_change("second"))
                );
                assert_eq!(
                    shell.active_sidebar_pins(cx),
                    ids(&["remote", "second"]),
                    "an older failure must not roll back a newer drop"
                );
                assert_eq!(
                    shell.finish_sidebar_pin_write(write_id, Err("rejected".into()), cx),
                    None
                );
                assert_eq!(
                    shell.active_sidebar_pins(cx),
                    ids(&["remote"]),
                    "failure restores latest observed state, not the old backup"
                );
                assert!(
                    shell
                        .sidebar_notice
                        .as_deref()
                        .unwrap()
                        .contains("Couldn't save sidebar changes")
                );
            })
            .unwrap();
    }

    #[gpui::test]
    fn sidebar_write_acknowledgements_ignore_older_watches_and_previous_operations(
        cx: &mut gpui::TestAppContext,
    ) {
        // RPC completion (including channel closure during teardown) must wake
        // GPUI on the deterministic test scheduler's owning thread.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _guard = runtime.enter();
        let (engine, _requests, _replies) = pin_test_engine();
        let dir = tempfile::tempdir().unwrap();
        let window = pin_test_shell(cx, dir.path());
        window
            .update(cx, |shell, _, cx| {
                shell.state.update(cx, |state, _| {
                    remote_pin_state(state, true, true);
                    state.set_test_engine(engine);
                });
                let key = shell.active_sidebar_pin_profile_key(cx).unwrap();
                shell.apply_sidebar_pin_change(key.clone(), pin_change("saved"), cx);
                let first = shell.sidebar_pin_write.as_ref().unwrap().id;
                shell.finish_sidebar_pin_write(first, Ok(pin_snapshot(5, &["saved"])), cx);
                shell.state.update(cx, |state, _| {
                    assert!(!state.apply_sidebar_preferences(pin_snapshot(4, &["stale"])));
                });
                assert_eq!(shell.active_sidebar_pins(cx), ids(&["saved"]));
                shell.apply_sidebar_pin_change(key, pin_change("new-drop"), cx);
                let second = shell.sidebar_pin_write.as_ref().unwrap().id;
                shell.finish_sidebar_pin_write(first, Err("late failure".into()), cx);
                assert_eq!(shell.active_sidebar_pins(cx), ids(&["saved", "new-drop"]));
                shell.state.update(cx, |state, _| {
                    state.apply_sidebar_preferences(pin_snapshot(8, &["newer-remote"]));
                });
                shell.sidebar_notice = Some("Unrelated archive error".into());
                shell.finish_sidebar_pin_write(second, Ok(pin_snapshot(6, &["new-drop"])), cx);
                assert_eq!(shell.active_sidebar_pins(cx), ids(&["newer-remote"]));
                assert_eq!(
                    shell.sidebar_notice.as_deref(),
                    Some("Unrelated archive error")
                );
            })
            .unwrap();
    }

    #[gpui::test]
    fn sidebar_write_replies_cannot_cross_profile_or_engine_boundaries(
        cx: &mut gpui::TestAppContext,
    ) {
        // RPC completion (including channel closure during teardown) must wake
        // GPUI on the deterministic test scheduler's owning thread.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _guard = runtime.enter();
        let dir = tempfile::tempdir().unwrap();
        let window = pin_test_shell(cx, dir.path());
        for change_profile in [true, false] {
            let (engine, _requests, _replies) = pin_test_engine();
            let (replacement, _other_requests, _other_replies) = pin_test_engine();
            window
                .update(cx, |shell, _, cx| {
                    shell.state.update(cx, |state, _| {
                        remote_pin_state(state, true, true);
                        state.set_test_engine(engine);
                    });
                    let key = shell.active_sidebar_pin_profile_key(cx).unwrap();
                    shell.apply_sidebar_pin_change(key, pin_change("pending"), cx);
                    let id = shell.sidebar_pin_write.as_ref().unwrap().id;
                    shell.state.update(cx, |state, _| {
                        if change_profile {
                            state.workspace_scope = Some(commutator_proto::WorkspaceScope::Local);
                        } else {
                            state.set_test_engine(replacement);
                        }
                        state.sidebar_preferences = pin_snapshot(0, &["new-runtime"]);
                    });
                    shell.finish_sidebar_pin_write(id, Ok(pin_snapshot(99, &["old-runtime"])), cx);
                    assert_eq!(
                        shell.state.read(cx).sidebar_preferences.pinned_session_ids,
                        ids(&["new-runtime"])
                    );
                    assert!(shell.sidebar_pin_write.is_none());
                })
                .unwrap();
        }
    }

    #[gpui::test]
    fn sidebar_drop_without_engine_returns_without_an_optimistic_pin(
        cx: &mut gpui::TestAppContext,
    ) {
        use super::*;
        let dir = tempfile::tempdir().unwrap();
        let window = pin_test_shell(cx, dir.path());
        window
            .update(cx, |shell, window, cx| {
                shell.state.update(cx, |state, _| {
                    remote_pin_state(state, false, true);
                    state.chats = vec![pin_test_chat("normal")];
                });
                shell.settings.space_filter = None;
                let payload = SidebarSessionDrag {
                    chat_id: "normal".into(),
                    visible_ids: std::sync::Arc::new(vec![]),
                    filter: None,
                    profile_key: shell.active_sidebar_pin_profile_key(cx).unwrap(),
                };
                shell.begin_sidebar_session_transfer(
                    &payload,
                    gpui::point(px(0.0), px(0.0)),
                    window,
                    cx,
                );
                shell.finish_sidebar_session_transfer(&payload, SidebarSessionDrop::Pinned(0), cx);
                assert!(shell.active_sidebar_pins(cx).is_empty());
                assert!(shell.sidebar_session_return.is_some());
                assert!(shell.sidebar_pin_write.is_none());
            })
            .unwrap();
    }

    #[gpui::test]
    fn sidebar_menu_and_drop_both_reject_unknown_remote_preferences(cx: &mut gpui::TestAppContext) {
        use super::*;
        let dir = tempfile::tempdir().unwrap();
        let window = pin_test_shell(cx, dir.path());
        window
            .update(cx, |shell, window, cx| {
                shell.state.update(cx, |state, _| {
                    remote_pin_state(state, false, false);
                    state.chats = vec![pin_test_chat("normal")];
                });
                shell.settings.space_filter = None;
                shell.set_chat_pinned("normal".into(), true, cx);
                assert_eq!(
                    shell.sidebar_notice.as_deref(),
                    Some("Pins are still syncing")
                );
                let payload = SidebarSessionDrag {
                    chat_id: "normal".into(),
                    visible_ids: std::sync::Arc::new(vec![]),
                    filter: None,
                    profile_key: shell.active_sidebar_pin_profile_key(cx).unwrap(),
                };
                shell.begin_sidebar_session_transfer(
                    &payload,
                    gpui::point(px(0.0), px(0.0)),
                    window,
                    cx,
                );
                shell.finish_sidebar_session_transfer(&payload, SidebarSessionDrop::Pinned(0), cx);
                assert!(shell.active_sidebar_pins(cx).is_empty());
                assert!(!shell.state.read(cx).sidebar_preferences.initialized);
                assert_eq!(
                    shell.sidebar_notice.as_deref(),
                    Some("Pins are still syncing")
                );
                assert!(
                    shell.sidebar_session_return.is_some(),
                    "rejected drop returns to its origin"
                );
            })
            .unwrap();
    }

    #[gpui::test]
    fn sidebar_full_capacity_drop_returns_without_mutating_local_or_remote_pins(
        cx: &mut gpui::TestAppContext,
    ) {
        use super::*;
        let dir = tempfile::tempdir().unwrap();
        let window = pin_test_shell(cx, dir.path());
        window
            .update(cx, |shell, window, cx| {
                let saved: Vec<String> = (0..commutator_proto::MAX_SIDEBAR_PINS)
                    .map(|n| format!("hidden-{n}"))
                    .collect();
                for remote in [false, true] {
                    shell.state.update(cx, |state, _| {
                        if remote {
                            remote_pin_state(state, true, true);
                        } else {
                            state.workspace_scope = Some(WorkspaceScope::Local);
                        }
                        state.sidebar_preferences.pinned_session_ids = saved.clone();
                        state.chats = vec![pin_test_chat("normal")];
                    });
                    let key = shell.active_sidebar_pin_profile_key(cx).unwrap();
                    shell.settings.space_filter = None;
                    let payload = SidebarSessionDrag {
                        chat_id: "normal".into(),
                        visible_ids: std::sync::Arc::new(vec![]),
                        filter: None,
                        profile_key: key,
                    };
                    shell.begin_sidebar_session_transfer(
                        &payload,
                        gpui::point(px(0.0), px(0.0)),
                        window,
                        cx,
                    );
                    shell.finish_sidebar_session_transfer(
                        &payload,
                        SidebarSessionDrop::Pinned(0),
                        cx,
                    );
                    assert_eq!(shell.active_sidebar_pins(cx), saved);
                    assert_eq!(
                        shell.sidebar_notice.as_deref(),
                        Some("You can pin up to 200 sessions")
                    );
                    assert!(shell.sidebar_session_return.is_some());
                }
            })
            .unwrap();
    }

    #[gpui::test]
    fn sidebar_validation_preserves_offline_edits_and_rejects_stale_profiles(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let window = pin_test_shell(cx, dir.path());
        window
            .update(cx, |shell, _, cx| {
                shell
                    .state
                    .update(cx, |state, _| remote_pin_state(state, false, true));
                let key = shell.active_sidebar_pin_profile_key(cx).unwrap();
                assert!(shell.validate_sidebar_pin_change(&key, &ids(&["cached"]), cx));
                assert!(!shell.validate_sidebar_pin_change(
                    "another-profile",
                    &ids(&["cached"]),
                    cx
                ));
                assert!(!shell.validate_sidebar_pin_change(
                    &key,
                    &ids(&["duplicate", "duplicate"]),
                    cx
                ));
                assert!(!shell.validate_sidebar_pin_change(&key, &ids(&[""]), cx));
                let saved: Vec<_> = (0..commutator_proto::MAX_SIDEBAR_PINS)
                    .map(|n| format!("pin-{n}"))
                    .collect();
                let reordered = super::sidebar_session_drop_pins(
                    &saved,
                    &saved,
                    &saved[0],
                    super::SidebarSessionDrop::Pinned(199),
                );
                assert!(shell.validate_sidebar_pin_change(&key, &reordered, cx));
                let unpinned = super::sidebar_session_drop_pins(
                    &saved,
                    &saved,
                    &saved[0],
                    super::SidebarSessionDrop::Regular,
                );
                assert!(shell.validate_sidebar_pin_change(&key, &unpinned, cx));
            })
            .unwrap();
    }

    #[gpui::test]
    fn sidebar_preferences_arriving_before_chats_never_prune_live_pins(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let window = pin_test_shell(cx, dir.path());
        window
            .update(cx, |shell, _, cx| {
                shell.state.update(cx, |state, _| {
                    state.apply_chats(vec![]);
                    remote_pin_state(state, true, true);
                    state.sidebar_preferences.pinned_session_ids = ids(&["live-remote"]);
                });
                shell.on_state_changed(&shell.state.clone(), cx);
                assert_eq!(shell.active_sidebar_pins(cx), ids(&["live-remote"]));
            })
            .unwrap();
    }

    #[gpui::test]
    fn local_pins_kept_in_settings_move_into_the_engine(cx: &mut gpui::TestAppContext) {
        use super::*;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _guard = runtime.enter();
        let (engine, mut requests, _replies) = pin_test_engine();
        let dir = tempfile::tempdir().unwrap();
        let window = pin_test_shell(cx, dir.path());
        window
            .update(cx, |shell, _, cx| {
                shell.state.update(cx, |state, _| {
                    state.workspace_scope = Some(WorkspaceScope::Local);
                    state.sidebar_preferences.pinned_session_ids = ids(&["phone"]);
                    state.chats = ["phone", "a", "b"].map(pin_test_chat).to_vec();
                    state.chats_synced = true;
                    state.set_test_engine(engine);
                });
                let key = shell.active_sidebar_pin_profile_key(cx).unwrap();
                *shell.settings.sidebar_pins_mut(key.clone()) = ids(&["b", "gone", "phone", "a"]);
                shell.reconcile_sidebar_pins(cx);
                assert!(!shell.settings.sidebar_pinned_session_ids_by_profile.contains_key(&key));
                assert_eq!(shell.active_sidebar_pins(cx), ids(&["phone", "b", "a"]));
            })
            .unwrap();
        cx.run_until_parked();
        let first = requests.try_recv().expect("the first pin goes to the engine");
        assert!(first.contains("changeSidebarPin") && first.contains("\"b\""));
    }

    #[gpui::test]
    fn sidebar_project_groups_preserve_pin_order_and_keyboard_order(cx: &mut gpui::TestAppContext) {
        use super::*;
        let dir = tempfile::tempdir().unwrap();
        let window = pin_test_shell(cx, dir.path());
        window
            .update(cx, |shell, _, cx| {
                shell.settings.sidebar_organization = SidebarOrganization::ByProject;
                shell.state.update(cx, |state, _| {
                    state.workspace_scope = Some(WorkspaceScope::Local);
                    state.sidebar_preferences.pinned_session_ids = ids(&["pin"]);
                    state.spaces = ["a", "b"].into_iter().map(|id| serde_json::from_value(serde_json::json!({
                        "id": id, "deviceId": "local", "path": format!("/project/{id}"), "createdAt": Utc::now()
                    })).unwrap()).collect();
                    state.chats = [("pin", "a"), ("b-new", "b"), ("a-new", "a"), ("b-old", "b")]
                        .into_iter()
                        .enumerate()
                        .map(|(ix, (id, project))| {
                            let mut chat = pin_test_chat(id);
                            chat.space_id = Some(project.into());
                            chat.created_at = Utc::now() - chrono::Duration::minutes(ix as i64);
                            chat
                        })
                        .collect();
                });
                assert_eq!(
                    shell.sidebar_visible_order(cx),
                    ids(&["pin", "b-new", "b-old", "a-new"])
                );
                shell.settings.space_filter = Some("a".into());
                assert_eq!(shell.sidebar_visible_order(cx), ids(&["pin", "a-new"]));
            })
            .unwrap();
        cx.run_until_parked();
    }

    #[gpui::test]
    fn sidebar_projects_sharing_a_repository_group_only_by_project(cx: &mut gpui::TestAppContext) {
        use super::*;
        let dir = tempfile::tempdir().unwrap();
        let window = pin_test_shell(cx, dir.path());
        window
            .update(cx, |shell, _, cx| {
                shell.settings.sidebar_organization = SidebarOrganization::ByProject;
                shell.state.update(cx, |state, _| {
                    state.workspace_scope = Some(WorkspaceScope::Local);
                    state.local_device_id = Some("local".into());
                    // The same repository on this device and on another,
                    // plus an unrelated local project.
                    state.spaces = [
                        ("remote-clone", "remote", Some("github.com/o/r"), 0),
                        ("local-clone", "local", Some("github.com/o/r"), 1),
                        ("other", "local", None, 2),
                    ]
                    .into_iter()
                    .map(|(id, device, repository, minutes)| {
                        serde_json::from_value(serde_json::json!({
                            "id": id, "deviceId": device, "path": format!("/{device}/{id}"),
                            "name": id, "repositoryId": repository,
                            "createdAt": Utc::now() - chrono::Duration::minutes(10 - minutes),
                        }))
                        .unwrap()
                    })
                    .collect();
                    state.chats = [
                        ("remote-new", "remote-clone", "remote"),
                        ("other-mid", "other", "local"),
                        ("local-old", "local-clone", "local"),
                    ]
                    .into_iter()
                    .enumerate()
                    .map(|(ix, (id, space, device))| {
                        let mut chat = pin_test_chat(id);
                        chat.space_id = Some(space.into());
                        chat.device_id = device.into();
                        chat.created_at = Utc::now() - chrono::Duration::minutes(ix as i64);
                        chat
                    })
                    .collect();
                });
                assert_eq!(
                    shell.sidebar_visible_order(cx),
                    ids(&["remote-new", "local-old", "other-mid"])
                );
                // The oldest clone names the group on every device; this
                // device's checkout leads the project's members.
                let state = shell.state.read(cx);
                let local_chat = state.chats.iter().find(|c| c.id == "local-old").unwrap();
                assert_eq!(
                    sidebar_project_group(state, local_chat),
                    ("repo:github.com/o/r".into(), "remote-clone".into())
                );
                let local_space = state.space_row("local-clone").unwrap();
                assert_eq!(state.representative_space(local_space).id, "remote-clone");
                let members: Vec<&str> = state
                    .project_members(local_space)
                    .into_iter()
                    .map(|space| space.id.as_str())
                    .collect();
                assert_eq!(members, ["local-clone", "remote-clone"]);

                shell.settings.sidebar_organization = SidebarOrganization::ByDevice;
                assert_eq!(
                    shell.sidebar_visible_order(cx),
                    ids(&["other-mid", "local-old", "remote-new"])
                );
            })
            .unwrap();
        cx.run_until_parked();
    }

    #[gpui::test]
    fn sidebar_worktrees_of_one_project_group_apart(cx: &mut gpui::TestAppContext) {
        use super::*;
        let dir = tempfile::tempdir().unwrap();
        let window = pin_test_shell(cx, dir.path());
        window
            .update(cx, |shell, _, cx| {
                shell.settings.sidebar_view = SidebarView::Projects;
                shell.state.update(cx, |state, _| {
                    state.workspace_scope = Some(WorkspaceScope::Local);
                    state.spaces = vec![
                        serde_json::from_value(serde_json::json!({
                            "id": "app", "deviceId": "local", "path": "/src/app", "name": "app",
                            "createdAt": Utc::now()
                        }))
                        .unwrap(),
                    ];
                    state.chats = [
                        ("tree-new", "/src/wt/lucky-river"),
                        ("main-mid", "/src/app/"),
                        ("tree-old", "/src/wt/lucky-river"),
                    ]
                    .into_iter()
                    .enumerate()
                    .map(|(ix, (id, cwd))| {
                        let mut chat = pin_test_chat(id);
                        chat.space_id = Some("app".into());
                        chat.device_id = "local".into();
                        chat.cwd = Some(cwd.into());
                        chat.created_at = Utc::now() - chrono::Duration::minutes(ix as i64);
                        chat
                    })
                    .collect();
                });
                // The project group leads, its worktree nests right after.
                assert_eq!(
                    shell.sidebar_visible_order(cx),
                    ids(&["main-mid", "tree-new", "tree-old"])
                );
                let state = shell.state.read(cx);
                let chat = |id: &str| state.chats.iter().find(|c| c.id == id).unwrap();
                assert_eq!(
                    sidebar_worktree_group(state, &shell.settings.worktree_names, true, chat("tree-old")),
                    (
                        "local:/src/wt/lucky-river".into(),
                        // Named after its first chat, the oldest one.
                        "app / tree-old".into(),
                        Some("app@local".into())
                    )
                );
                // The project's own checkout: its device's group, under it.
                assert_eq!(
                    sidebar_worktree_group(state, &shell.settings.worktree_names, true, chat("main-mid")),
                    ("app@local".into(), "app".into(), Some("app".into()))
                );
            })
            .unwrap();
        window
            .update(cx, |shell, _, cx| {
                shell.state.update(cx, |state, _| {
                    let first = state.chats.iter_mut().find(|c| c.id == "tree-old").unwrap();
                    first.title = None;
                });
                let state = shell.state.read(cx);
                let chat = state.chats.iter().find(|c| c.id == "tree-new").unwrap();
                // Until the first chat is named, the folder's name.
                assert_eq!(sidebar_worktree_group(state, &shell.settings.worktree_names, true, chat).1, "app / lucky-river");
                // A name the user gave it (Rename…) wins.
                let names = HashMap::from([("local:/src/wt/lucky-river".into(), "Login".into())]);
                assert_eq!(sidebar_worktree_group(state, &names, true, chat).1, "app / Login");
            })
            .unwrap();
        cx.run_until_parked();
    }

    #[gpui::test]
    fn sidebar_remote_pins_ignore_old_local_preferences(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let window = pin_test_shell(cx, dir.path());
        window
            .update(cx, |shell, _, cx| {
                shell.state.update(cx, |state, _| {
                    state.apply_chats(vec![]);
                    remote_pin_state(state, true, false);
                });
                let key = shell.active_sidebar_pin_profile_key(cx).unwrap();
                shell
                    .settings
                    .sidebar_pinned_session_ids_by_profile
                    .insert(key.clone(), ids(&["live-remote"]));
                shell.on_state_changed(&shell.state.clone(), cx);
                assert_eq!(shell.settings.sidebar_pins(&key), ids(&["live-remote"]));
                assert!(!shell.state.read(cx).sidebar_preferences.initialized);
            })
            .unwrap();
    }

    #[test]
    fn pins_lead_without_changing_unpinned_recency() {
        let recency = ids(&["newest", "p2", "middle", "p1", "oldest"]);
        assert_eq!(
            project_pinned_first(&recency, &ids(&["p1", "p2"])),
            ids(&["p1", "p2", "newest", "middle", "oldest"])
        );
    }

    #[test]
    fn inline_session_slide_retargets_and_returns_without_a_ghost() {
        use super::*;
        let mut slide = SidebarSessionSlide {
            from: 0.0,
            to: SIDEBAR_SESSION_SLOT,
            epoch: 1,
            started: std::time::Instant::now() - TAB_SLIDE.total(),
        };
        slide.retarget(2.0 * SIDEBAR_SESSION_SLOT);
        assert_eq!(slide.from, SIDEBAR_SESSION_SLOT);
        assert_eq!(slide.to, 2.0 * SIDEBAR_SESSION_SLOT);
        assert_eq!(slide.epoch, 2);
        slide.retarget(2.0 * SIDEBAR_SESSION_SLOT);
        assert_eq!(slide.epoch, 2);
        slide.started -= TAB_SLIDE.total();
        slide.retarget(0.0);
        assert_eq!(slide.from, 2.0 * SIDEBAR_SESSION_SLOT);
        assert_eq!(slide.to, 0.0);
    }

    #[test]
    fn session_layout_reverses_from_its_current_height() {
        use super::*;
        let mut slide = SidebarSessionSlide {
            from: 0.0,
            to: SIDEBAR_SESSION_SLOT,
            epoch: 0,
            started: std::time::Instant::now() - TAB_SLIDE.total() / 2,
        };
        let halfway = slide.current();
        assert!(halfway > 0.0 && halfway < SIDEBAR_SESSION_SLOT);
        slide.retarget(0.0);
        assert!((slide.from - halfway).abs() < 0.5);
        assert_eq!(slide.to, 0.0);
        slide.started -= TAB_SLIDE.total();
        assert_eq!(slide.current(), 0.0);
    }

    #[test]
    fn transfer_gaps_shift_neighbors_without_reordering_data() {
        use super::sidebar_gap_offset;
        // Entering from another section opens a full slot at the destination.
        assert_eq!(sidebar_gap_offset(0, None, 1, 63.0), 0.0);
        assert_eq!(sidebar_gap_offset(1, None, 1, 63.0), 63.0);
        assert_eq!(sidebar_gap_offset(2, None, 1, 63.0), 63.0);
        // Within a normal group, its original vacant slot is reused.
        assert_eq!(sidebar_gap_offset(0, Some(2), 0, 63.0), 63.0);
        assert_eq!(sidebar_gap_offset(1, Some(2), 0, 63.0), 63.0);
        assert_eq!(sidebar_gap_offset(2, Some(2), 0, 63.0), 0.0);
        assert_eq!(sidebar_gap_offset(1, Some(0), 3, 63.0), -63.0);
        assert_eq!(sidebar_gap_offset(3, Some(0), 3, 63.0), 0.0);
    }

    #[gpui::test]
    fn pinned_disclosure_click_collapses_and_restores_rows(cx: &mut gpui::TestAppContext) {
        use super::*;

        struct PinnedHost(Entity<Shell>);
        impl Render for PinnedHost {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                self.0.update(cx, |shell, cx| {
                    let items = (0..2)
                        .map(|_| div().h(px(61.0)).into_any_element())
                        .collect();
                    div()
                        .w(px(280.0))
                        .flex()
                        .flex_col()
                        .child(shell.render_pinned_section(items, 128.0, &Theme::default(), cx))
                })
            }
        }

        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            gpui_base::init(cx);
            cx.set_global(Theme::default());
            crate::app_menus::init(cx);
        });
        let (host, cx) = cx.add_window_view(|_, cx| {
            PinnedHost(cx.new(|cx| {
                let state = cx.new(|_| AppState::new());
                let mut shell = Shell::new(
                    state,
                    EngineBootConfig {
                        data_dir: dir.path().into(),
                        ipc_port: 0,
                        default_harness: commutator_proto::HarnessId::Mock,
                    },
                    cx,
                );
                shell.state.update(cx, |state, _| {
                    state.workspace_scope = Some(WorkspaceScope::Development);
                    state.sidebar_preferences.pinned_session_ids = vec!["pin".into()];
                    state.chats = ["pin", "regular"]
                        .into_iter()
                        .map(|id| {
                            serde_json::from_value(serde_json::json!({
                                "id": id, "deviceId": "local", "archived": false,
                                "createdAt": Utc::now(),
                            }))
                            .unwrap()
                        })
                        .collect();
                });
                shell
            }))
        });
        let shell = host.read_with(cx, |host, _| host.0.clone());
        for open in [true, false, true] {
            if !open || !shell.read_with(cx, |shell, _| shell.pinned_open) {
                let toggle = cx.debug_bounds("pinned-toggle").unwrap().center();
                cx.simulate_mouse_down(toggle, MouseButton::Left, gpui::Modifiers::default());
                cx.simulate_mouse_up(toggle, MouseButton::Left, gpui::Modifiers::default());
            }
            shell.update(cx, |shell, cx| {
                assert_eq!(shell.pinned_open, open);
                let expected = if open {
                    vec!["pin", "regular"]
                } else {
                    vec!["regular"]
                };
                assert_eq!(shell.sidebar_visible_order(cx), expected);
                assert_eq!(shell.active_sidebar_pins(cx), ["pin"]);
                // Finish the tween to assert settled layout without wall-clock sleeps.
                shell.sidebar_disclosure_motion.clear();
                cx.notify();
            });
            cx.update(|window, cx| {
                window.refresh();
                window.draw(cx).clear();
            });
            let bounds = cx.debug_bounds("sidebar-pinned-section").unwrap();
            assert_eq!(
                f32::from(bounds.size.height),
                if open { 156.0 } else { 28.0 }
            );
            assert!(cx.debug_bounds("sidebar-pinned-divider").is_none());
        }
    }

    #[gpui::test]
    fn session_section_drops_preserve_live_activity_order(cx: &mut gpui::TestAppContext) {
        exercise_session_section_drops(cx, false, true);
    }

    #[gpui::test]
    fn compact_sidebar_section_drops_follow_pointer(cx: &mut gpui::TestAppContext) {
        exercise_session_section_drops(cx, true, false);
    }

    #[gpui::test]
    fn hidden_label_sidebar_section_drops_follow_pointer(cx: &mut gpui::TestAppContext) {
        exercise_session_section_drops(cx, false, false);
    }

    /// A chat row's drag must survive the frame boundaries of a real press:
    /// the live window redraws between down, move and up, so the release is
    /// dispatched against a frame whose listeners the drag start already
    /// rebuilt. Every input event below is followed by that redraw.
    #[gpui::test]
    fn chat_row_click_jitter_stays_a_click(cx: &mut gpui::TestAppContext) {
        use super::*;

        // Control: the same jitter-click against a minimal on_drag/on_click
        // element, to tell a zui-level regression from the sidebar row's own
        // composition.
        struct Dragged;
        impl Render for Dragged {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div()
            }
        }
        struct ClickOrDrag {
            clicks: std::rc::Rc<std::cell::Cell<usize>>,
        }
        impl Render for ClickOrDrag {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let clicks = self.clicks.clone();
                div().size_full().child(
                    div()
                        .id("minimal-source")
                        .size(px(100.0))
                        .on_click(move |_, _, _| clicks.set(clicks.get() + 1))
                        .on_drag((), |_, _, _, cx| cx.new(|_| Dragged)),
                )
            }
        }
        {
            let clicks = std::rc::Rc::new(std::cell::Cell::new(0usize));
            let (view, cx2) = cx.add_window_view({
                let clicks = clicks.clone();
                move |_, _| ClickOrDrag { clicks }
            });
            let start = gpui::point(px(20.0), px(20.0));
            let none = gpui::Modifiers::default();
            cx2.simulate_mouse_down(start, MouseButton::Left, none);
            cx2.simulate_mouse_move(
                start + gpui::point(px(6.0), px(0.0)),
                Some(MouseButton::Left),
                none,
            );
            cx2.update(|_, cx| assert!(cx.has_active_drag()));
            cx2.simulate_mouse_up(
                start + gpui::point(px(6.0), px(0.0)),
                MouseButton::Left,
                none,
            );
            cx2.update(|_, cx| assert!(!cx.has_active_drag()));
            let clicks_after = view.read_with(cx2, |view, _| view.clicks.get());
            assert_eq!(
                clicks_after, 1,
                "minimal control: jitter-click must click (zui-level check)"
            );
        }

        with_sidebar_drops_shell(cx, false, true, |shell, cx| {
            let redraw = |cx: &mut gpui::VisualTestContext| {
                cx.update(|window, cx| {
                    window.refresh();
                    window.draw(cx).clear();
                });
            };

            let from = cx.debug_bounds("chat-older").unwrap().center();

            // Baseline: a plain click on a row opens the chat in this
            // fixture at all. (A different row than the jitter press below —
            // a second click on the same row inside the double-click
            // interval would rename instead of opening.)
            let newer = cx.debug_bounds("chat-newer").unwrap().center();
            cx.simulate_click(newer, gpui::Modifiers::default());
            cx.run_until_parked();
            shell.read_with(cx, |shell, cx| {
                assert_eq!(
                    shell.state.read(cx).selected_chat.as_deref(),
                    Some("newer"),
                    "a plain click must open the chat"
                );
            });

            // A press that jitters past the 4px drag threshold and is
            // released where it started: the drag it briefly became must
            // unwind and deliver the click it was meant to be.
            let jitter = gpui::point(px(5.0), px(0.0));
            cx.simulate_mouse_down(from, MouseButton::Left, gpui::Modifiers::default());
            redraw(cx);
            cx.simulate_mouse_move(
                from + jitter,
                Some(MouseButton::Left),
                gpui::Modifiers::default(),
            );
            cx.update(|_, cx| {
                assert!(
                    cx.has_active_drag(),
                    "5px of travel must cross the drag threshold"
                );
            });
            cx.simulate_mouse_up(from + jitter, MouseButton::Left, gpui::Modifiers::default());
            cx.update(|_, cx| {
                assert!(
                    !cx.has_active_drag(),
                    "releasing within the click slop must end the drag"
                );
            });
            redraw(cx);
            cx.run_until_parked();

            shell.read_with(cx, |shell, cx| {
                assert_eq!(
                    shell.state.read(cx).selected_chat.as_deref(),
                    Some("older"),
                    "a jittery click must open the chat"
                );
                assert!(
                    shell.sidebar_session_transfer.is_none(),
                    "a jittery click must not leave a session transfer behind"
                );
            });
            // The cancelled drag's return animation is legitimate; clear it
            // so the checks below start from rest.
            shell.update(cx, |shell, cx| {
                shell.sidebar_session_return = None;
                cx.notify();
            });
            cx.update(|window, cx| {
                window.refresh();
                window.draw(cx).clear();
            });

            // A press whose release the row never saw (a redraw unpainted
            // its mouse-up listener that frame) must not arm the next hover
            // into a drag: moving without the button held is a hover.
            cx.simulate_mouse_down(from, MouseButton::Left, gpui::Modifiers::default());
            redraw(cx);
            cx.simulate_mouse_move(
                from + gpui::point(px(12.0), px(0.0)),
                None,
                gpui::Modifiers::default(),
            );
            redraw(cx);
            cx.update(|_, cx| {
                assert!(
                    !cx.has_active_drag(),
                    "a hover after a release the row missed must not start a drag"
                );
            });
            shell.read_with(cx, |shell, _| {
                assert!(
                    shell.sidebar_session_transfer.is_none(),
                    "a plain hover must not lift the row"
                );
            });
            // The stale press is forgotten: the row still takes an ordinary
            // click, and that click opens the chat.
            cx.simulate_mouse_move(newer, None, gpui::Modifiers::default());
            redraw(cx);
            cx.simulate_click(newer, gpui::Modifiers::default());
            cx.run_until_parked();
            shell.read_with(cx, |shell, cx| {
                assert_eq!(
                    shell.state.read(cx).selected_chat.as_deref(),
                    Some("newer"),
                    "a click after a missed release must still open the chat"
                );
                assert!(shell.sidebar_session_transfer.is_none());
                assert!(
                    shell.active_sidebar_pins(cx).is_empty(),
                    "no pin may appear without a drop"
                );
            });
        })
    }

    /// The sidebar-with-droppable-chats fixture `exercise_session_section_drops`
    /// and the click-jitter test share, run against a live redrawn window.
    fn with_sidebar_drops_shell<R>(
        cx: &mut gpui::TestAppContext,
        compact: bool,
        show_label: bool,
        run: impl FnOnce(gpui::Entity<super::Shell>, &mut gpui::VisualTestContext) -> R,
    ) -> R {
        use super::*;
        // Local pins are written to the engine: a test one that never replies
        // leaves each drop as the optimistic overlay.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _guard = runtime.enter();
        let (engine, _requests, _replies) = pin_test_engine();

        struct SidebarHost(Entity<Shell>);
        impl Render for SidebarHost {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                self.0.update(cx, |shell, cx| {
                    div()
                        .w(px(280.0))
                        .h(px(800.0))
                        .on_drag_move::<SidebarSessionDrag>(
                            cx.listener(Shell::contain_pinned_session_drag),
                        )
                        .on_drop::<SidebarSessionDrag>(
                            cx.listener(|shell, _, _, cx| {
                                shell.cancel_sidebar_session_transfer(cx)
                            }),
                        )
                        .child(shell.render_chat_sidebar(&Theme::default(), cx))
                })
            }
        }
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
        let (host, cx) = cx.add_window_view(|_, cx| {
            SidebarHost(cx.new(|cx| {
                let state = cx.new(|_| AppState::new());
                let mut shell = Shell::new(
                    state,
                    EngineBootConfig {
                        data_dir: dir.path().into(),
                        ipc_port: 0,
                        default_harness: commutator_proto::HarnessId::Mock,
                    },
                    cx,
                );
                shell.settings.sidebar_organization = SidebarOrganization::InOneList;
                shell.settings.sidebar_show_branch = true;
                shell.settings.sidebar_compact = compact;
                shell.settings.sidebar_show_project_label = show_label;
                shell.archived_open = true; // folded by default; these checks need its rows
                shell.state.update(cx, |state, _| {
                    state.workspace_scope = Some(WorkspaceScope::Local);
                    state.local_device_id = Some("local".into());
                    state.set_test_engine(engine);
                    state.chats = ["older", "newer"]
                        .into_iter()
                        .enumerate()
                        .map(|(ix, id)| {
                            serde_json::from_value(serde_json::json!({
                                "id": id, "title": id, "deviceId": "local", "archived": false,
                                "sourceContext": {
                                    "checkoutId": "checkout", "repoRoot": "/project", "cwd": "/project",
                                    "branch": "feature/sidebar-drag", "observedAt": Utc::now(),
                                },
                                "createdAt": Utc::now() - chrono::Duration::minutes(10 - ix as i64),
                            }))
                            .unwrap()
                        })
                        .collect();
                    let mut archived = state.chats[0].clone();
                    archived.id = "archived".into();
                    archived.archived = true;
                    state.chats.push(archived);
                });
                shell
            }))
        });
        let shell = host.read_with(cx, |host, _| host.0.clone());
        run(shell, cx)
    }

    fn exercise_session_section_drops(
        cx: &mut gpui::TestAppContext,
        compact: bool,
        show_label: bool,
    ) {
        with_sidebar_drops_shell(cx, compact, show_label, |shell, cx| {
            exercise_session_section_drops_body(shell, cx, compact, show_label)
        })
    }

    fn exercise_session_section_drops_body(
        shell: gpui::Entity<super::Shell>,
        cx: &mut gpui::VisualTestContext,
        compact: bool,
        show_label: bool,
    ) {
        use super::*;

        // Archived rows share geometry and metadata in every sidebar layout.
        let active = cx.debug_bounds("chat-older").unwrap();
        let archived = cx.debug_bounds("chat-archived").unwrap();
        assert_eq!(active.size, archived.size);
        assert_eq!(cx.debug_bounds("chat-branch-archived").is_some(), !compact);
        assert_eq!(
            cx.debug_bounds("chat-device-archived").is_some(),
            !compact && show_label
        );
        if compact {
            assert!(cx.debug_bounds("chat-status-archived").is_some());
            let time = cx.debug_bounds("chat-time-archived").unwrap();
            cx.simulate_mouse_move(archived.center(), None, gpui::Modifiers::default());
            assert_eq!(cx.debug_bounds("chat-time-archived").unwrap(), time);
        }

        // Hiding Archived removes the whole shelf without changing its chats or disclosure state.
        for visible in [false, true, false] {
            shell.update(cx, |shell, cx| {
                let open = shell.archived_open;
                shell.activate_sidebar_view_row(SidebarViewRow::ShowArchived, cx);
                assert_eq!(shell.settings.sidebar_show_archived, visible);
                assert_eq!(shell.archived_open, open);
                assert_eq!(shell.archived_sidebar_chats(cx).len(), 1);
            });
            cx.update(|window, cx| {
                window.refresh();
                window.draw(cx).clear();
            });
            assert_eq!(cx.debug_bounds("archived-toggle").is_some(), visible);
            assert_eq!(cx.debug_bounds("chat-archived").is_some(), visible);
        }

        shell.update(cx, |shell, cx| {
            assert!(shell.reveal_sidebar_chat("archived", cx));
            assert!(shell.settings.sidebar_show_archived);
        });
        cx.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear();
        });
        assert!(cx.debug_bounds("archived-toggle").is_some());
        assert!(cx.debug_bounds("chat-archived").is_some());

        // Sessions owns all unpinned rows, including their keyboard traversal.
        for open in [false, true] {
            let toggle = cx.debug_bounds("sessions-toggle").unwrap().center();
            cx.simulate_mouse_down(toggle, MouseButton::Left, gpui::Modifiers::default());
            cx.simulate_mouse_up(toggle, MouseButton::Left, gpui::Modifiers::default());
            shell.update(cx, |shell, cx| {
                assert_eq!(shell.sessions_open, open);
                assert_eq!(
                    shell.sidebar_visible_order(cx),
                    if open {
                        ids(&["newer", "older"])
                    } else {
                        Vec::new()
                    }
                );
                shell.sidebar_disclosure_motion.clear();
                cx.notify();
            });
        }
        if compact {
            let status = cx.debug_bounds("chat-status-older").unwrap();
            let time = cx.debug_bounds("chat-time-older").unwrap();
            assert!(status.right() < time.left());
            let row = cx.debug_bounds("chat-older").unwrap();
            let title = cx.debug_bounds("chat-title-older").unwrap();
            cx.simulate_mouse_move(row.center(), None, gpui::Modifiers::default());
            // The globe/archive slot is always reserved, so hovering swaps its
            // glyph in place: the title keeps its width and the status and time
            // columns never move.
            assert_eq!(cx.debug_bounds("chat-title-older").unwrap().size.width, title.size.width);
            assert_eq!(cx.debug_bounds("chat-status-older").unwrap(), status);
            assert_eq!(cx.debug_bounds("chat-time-older").unwrap(), time);
        }

        // Dragging a regular session over another regular session is a no-op.
        let source_bounds = cx.debug_bounds("chat-older").unwrap();
        let from = source_bounds.center();
        cx.simulate_mouse_down(from, MouseButton::Left, gpui::Modifiers::default());
        // 9px: past the drag threshold AND the 8px click slop, so the press
        // commits into the visible transfer (see PendingSidebarSessionDrag).
        // zui starts the drag on this move's bubble phase, after the capture
        // drag-move ran, so the promotion lands on the next move — replay the
        // position once, as a real pointer's next event would.
        cx.simulate_mouse_move(
            from + gpui::point(px(9.0), px(0.0)),
            Some(MouseButton::Left),
            gpui::Modifiers::default(),
        );
        cx.simulate_mouse_move(
            from + gpui::point(px(9.0), px(0.0)),
            Some(MouseButton::Left),
            gpui::Modifiers::default(),
        );
        let dragged_card = cx.debug_bounds("chat-older").unwrap();
        assert!(cx.debug_bounds("drag-chat-older").is_none());
        assert_eq!(dragged_card.size, source_bounds.size);
        assert_eq!(dragged_card.origin.x, source_bounds.origin.x);
        assert_eq!(
            f32::from(dragged_card.size.height),
            super::super::sidebar_row_height(compact, show_label, true, false)
        );
        // Even a sub-row move follows the pointer immediately, before a drop slot changes.
        let pointer = from + gpui::point(px(8.0), px(7.0));
        cx.simulate_mouse_move(pointer, Some(MouseButton::Left), gpui::Modifiers::default());
        shell.read_with(cx, |shell, _| {
            assert!(
                shell.sidebar_session_transfer.is_some(),
                "DEBUG: 9px must have promoted the pending press"
            );
        });
        let moving = cx.debug_bounds("chat-older").unwrap();
        assert!((f32::from(moving.origin.y - source_bounds.origin.y) - 7.0).abs() < 1.0);
        let slot = cx.debug_bounds("session-slot-newer").unwrap();
        let target = gpui::point(slot.center().x, slot.top() + px(3.0));
        cx.simulate_mouse_move(target, Some(MouseButton::Left), gpui::Modifiers::default());
        shell.read_with(cx, |shell, cx| {
            let drag = shell.sidebar_session_transfer.as_ref().unwrap();
            assert_eq!(drag.preview.as_ref().unwrap().group, "regular");
            assert!(drag.siblings["newer"].to > 0.0);
            assert!(shell.active_sidebar_pins(cx).is_empty());
        });
        cx.simulate_mouse_up(target, MouseButton::Left, gpui::Modifiers::default());
        let returning_card = cx.debug_bounds("chat-older").unwrap();
        assert_eq!(returning_card.size, source_bounds.size);
        shell.update(cx, |shell, cx| {
            assert_eq!(shell.active_sidebar_pins(cx), Vec::<String>::new());
            assert!(shell.sidebar_session_return.is_some());
            assert_eq!(shell.sidebar_visible_order(cx), ids(&["newer", "older"]));
            shell.sidebar_session_return = None;
            cx.notify();
        });

        // The transient empty Pinned header accepts the first pin.
        let from = cx.debug_bounds("chat-older").unwrap().center();
        cx.simulate_mouse_down(from, MouseButton::Left, gpui::Modifiers::default());
        // 9px: past the drag threshold AND the 8px click slop, so the press
        // commits into the visible transfer (see PendingSidebarSessionDrag).
        // zui starts the drag on this move's bubble phase, after the capture
        // drag-move ran, so the promotion lands on the next move — replay the
        // position once, as a real pointer's next event would.
        cx.simulate_mouse_move(
            from + gpui::point(px(9.0), px(0.0)),
            Some(MouseButton::Left),
            gpui::Modifiers::default(),
        );
        cx.simulate_mouse_move(
            from + gpui::point(px(9.0), px(0.0)),
            Some(MouseButton::Left),
            gpui::Modifiers::default(),
        );
        let target = cx.debug_bounds("pinned-toggle").unwrap().center();
        cx.simulate_mouse_move(target, Some(MouseButton::Left), gpui::Modifiers::default());
        shell.update(cx, |shell, cx| {
            let drag = shell.sidebar_session_transfer.as_mut().unwrap();
            assert_eq!(drag.source_collapse.to, drag.row_height + SIDEBAR_LIST_GAP);
            drag.source_collapse.started -= TAB_SLIDE.total();
            for gap in drag.section_gaps.values_mut() {
                gap.started -= TAB_SLIDE.total();
            }
            cx.notify();
        });
        assert_eq!(
            cx.debug_bounds("session-slot-older").unwrap().size.height,
            px(0.0)
        );
        // Only the surviving row (and minimum list spacing) remains, not a
        // second card-sized vacancy at the source.
        assert!(
            cx.debug_bounds("sidebar-regular-sessions")
                .unwrap()
                .size
                .height
                <= cx.debug_bounds("session-slot-newer").unwrap().size.height
                    + px(SIDEBAR_LIST_GAP)
        );
        cx.simulate_mouse_up(target, MouseButton::Left, gpui::Modifiers::default());
        shell.update(cx, |shell, cx| {
            assert_eq!(shell.active_sidebar_pins(cx), ids(&["older"]));
            assert_eq!(shell.sidebar_visible_order(cx), ids(&["older", "newer"]));
            assert!(
                shell.sidebar_resort.is_empty(),
                "successful pin must not replay the movement"
            );
            assert!(shell.sidebar_new_keys.is_empty());
            cx.notify();
        });

        // A single pin can leave Pinned and returns to its activity position.
        let from = cx.debug_bounds("chat-older").unwrap().center();
        cx.simulate_mouse_down(from, MouseButton::Left, gpui::Modifiers::default());
        // 9px: past the drag threshold AND the 8px click slop, so the press
        // commits into the visible transfer (see PendingSidebarSessionDrag).
        // zui starts the drag on this move's bubble phase, after the capture
        // drag-move ran, so the promotion lands on the next move — replay the
        // position once, as a real pointer's next event would.
        cx.simulate_mouse_move(
            from + gpui::point(px(9.0), px(0.0)),
            Some(MouseButton::Left),
            gpui::Modifiers::default(),
        );
        cx.simulate_mouse_move(
            from + gpui::point(px(9.0), px(0.0)),
            Some(MouseButton::Left),
            gpui::Modifiers::default(),
        );
        let slot = cx.debug_bounds("session-slot-newer").unwrap();
        let target = gpui::point(slot.center().x, slot.top() + px(3.0));
        cx.simulate_mouse_move(target, Some(MouseButton::Left), gpui::Modifiers::default());
        shell.read_with(cx, |shell, cx| {
            assert!(shell.sidebar_transfer_extra_gap("regular") > 0.0);
            assert!(shell.sidebar_session_transfer.as_ref().unwrap().siblings["newer"].to > 0.0);
            assert_eq!(shell.active_sidebar_pins(cx), ids(&["older"]));
        });
        shell.update(cx, |shell, cx| {
            let drag = shell.sidebar_session_transfer.as_mut().unwrap();
            assert_eq!(drag.source_collapse.to, drag.row_height);
            drag.source_collapse.started -= TAB_SLIDE.total();
            for gap in drag.section_gaps.values_mut() {
                gap.started -= TAB_SLIDE.total();
            }
            cx.notify();
        });
        assert_eq!(
            cx.debug_bounds("session-slot-older").unwrap().size.height,
            px(0.0)
        );
        cx.simulate_mouse_up(target, MouseButton::Left, gpui::Modifiers::default());
        shell.update(cx, |shell, cx| {
            assert!(shell.active_sidebar_pins(cx).is_empty());
            assert_eq!(shell.sidebar_visible_order(cx), ids(&["newer", "older"]));
            assert!(
                shell.sidebar_resort.is_empty(),
                "successful unpin must not replay the movement"
            );
            assert!(shell.sidebar_new_keys.is_empty());
            cx.notify();
        });

        // A live activity update still wins while the normal session is dragged.
        let from = cx.debug_bounds("chat-older").unwrap().center();
        cx.simulate_mouse_down(from, MouseButton::Left, gpui::Modifiers::default());
        // 9px: past the drag threshold AND the 8px click slop, so the press
        // commits into the visible transfer (see PendingSidebarSessionDrag).
        // zui starts the drag on this move's bubble phase, after the capture
        // drag-move ran, so the promotion lands on the next move — replay the
        // position once, as a real pointer's next event would.
        cx.simulate_mouse_move(
            from + gpui::point(px(9.0), px(0.0)),
            Some(MouseButton::Left),
            gpui::Modifiers::default(),
        );
        cx.simulate_mouse_move(
            from + gpui::point(px(9.0), px(0.0)),
            Some(MouseButton::Left),
            gpui::Modifiers::default(),
        );
        shell.update(cx, |shell, cx| {
            shell.state.update(cx, |state, _| {
                state
                    .chats
                    .iter_mut()
                    .find(|chat| chat.id == "older")
                    .unwrap()
                    .last_message_at = Some(Utc::now());
            });
            cx.notify();
        });
        let target = cx.debug_bounds("chat-newer").unwrap().center();
        cx.simulate_mouse_move(target, Some(MouseButton::Left), gpui::Modifiers::default());
        cx.simulate_mouse_up(target, MouseButton::Left, gpui::Modifiers::default());
        shell.update(cx, |shell, cx| {
            assert!(shell.active_sidebar_pins(cx).is_empty());
            assert_eq!(shell.sidebar_visible_order(cx), ids(&["older", "newer"]));
            assert!(shell.sidebar_session_return.is_some());
        });

        // A closed Pinned header remains a valid target and opens on success.
        shell.update(cx, |shell, cx| {
            shell.pinned_open = false;
            cx.notify();
        });
        let from = cx.debug_bounds("chat-newer").unwrap().center();
        cx.simulate_mouse_down(from, MouseButton::Left, gpui::Modifiers::default());
        // 9px: past the drag threshold AND the 8px click slop, so the press
        // commits into the visible transfer (see PendingSidebarSessionDrag).
        // zui starts the drag on this move's bubble phase, after the capture
        // drag-move ran, so the promotion lands on the next move — replay the
        // position once, as a real pointer's next event would.
        cx.simulate_mouse_move(
            from + gpui::point(px(9.0), px(0.0)),
            Some(MouseButton::Left),
            gpui::Modifiers::default(),
        );
        cx.simulate_mouse_move(
            from + gpui::point(px(9.0), px(0.0)),
            Some(MouseButton::Left),
            gpui::Modifiers::default(),
        );
        let target = cx.debug_bounds("pinned-toggle").unwrap().center();
        cx.simulate_mouse_move(target, Some(MouseButton::Left), gpui::Modifiers::default());
        cx.simulate_mouse_up(target, MouseButton::Left, gpui::Modifiers::default());
        shell.update(cx, |shell, cx| {
            assert!(shell.pinned_open);
            assert_eq!(shell.active_sidebar_pins(cx), ids(&["newer"]));
            assert!(shell.sidebar_resort.is_empty());
            assert!(shell.sidebar_new_keys.is_empty());
            cx.notify();
        });

        // Dropping outside the sections cancels; it must not unpin the source.
        let from = cx.debug_bounds("chat-newer").unwrap().center();
        cx.simulate_mouse_down(from, MouseButton::Left, gpui::Modifiers::default());
        // 9px: past the drag threshold AND the 8px click slop, so the press
        // commits into the visible transfer (see PendingSidebarSessionDrag).
        // zui starts the drag on this move's bubble phase, after the capture
        // drag-move ran, so the promotion lands on the next move — replay the
        // position once, as a real pointer's next event would.
        cx.simulate_mouse_move(
            from + gpui::point(px(9.0), px(0.0)),
            Some(MouseButton::Left),
            gpui::Modifiers::default(),
        );
        cx.simulate_mouse_move(
            from + gpui::point(px(9.0), px(0.0)),
            Some(MouseButton::Left),
            gpui::Modifiers::default(),
        );
        let regular = cx.debug_bounds("session-slot-older").unwrap().center();
        cx.simulate_mouse_move(regular, Some(MouseButton::Left), gpui::Modifiers::default());
        shell.update(cx, |shell, cx| {
            let drag = shell.sidebar_session_transfer.as_mut().unwrap();
            assert!(drag.source_collapse.to > 0.0);
            drag.source_collapse.started -= TAB_SLIDE.total() / 2;
            for gap in drag.section_gaps.values_mut() {
                gap.started -= TAB_SLIDE.total() / 2;
            }
            cx.notify();
        });
        let outside = gpui::point(px(275.0), px(790.0));
        cx.simulate_mouse_move(outside, Some(MouseButton::Left), gpui::Modifiers::default());
        cx.simulate_mouse_up(outside, MouseButton::Left, gpui::Modifiers::default());
        shell.update(cx, |shell, cx| {
            assert_eq!(shell.active_sidebar_pins(cx), ids(&["newer"]));
            assert!(shell.sidebar_session_transfer.is_none());
            let returning = shell.sidebar_session_return.as_ref().unwrap();
            assert!(returning.transfer.source_collapse.from > 0.0);
            assert_eq!(returning.transfer.source_collapse.to, 0.0);
            assert!(
                returning
                    .transfer
                    .section_gaps
                    .values()
                    .all(|gap| gap.to == 0.0)
            );
        });

        // Remote pin changes invalidate an in-flight snapshot instead of being overwritten.
        let from = cx.debug_bounds("chat-older").unwrap().center();
        cx.simulate_mouse_down(from, MouseButton::Left, gpui::Modifiers::default());
        // 9px: past the drag threshold AND the 8px click slop, so the press
        // commits into the visible transfer (see PendingSidebarSessionDrag).
        // zui starts the drag on this move's bubble phase, after the capture
        // drag-move ran, so the promotion lands on the next move — replay the
        // position once, as a real pointer's next event would.
        cx.simulate_mouse_move(
            from + gpui::point(px(9.0), px(0.0)),
            Some(MouseButton::Left),
            gpui::Modifiers::default(),
        );
        cx.simulate_mouse_move(
            from + gpui::point(px(9.0), px(0.0)),
            Some(MouseButton::Left),
            gpui::Modifiers::default(),
        );
        shell.update(cx, |shell, cx| {
            let key = shell.active_sidebar_pin_profile_key(cx).unwrap();
            shell
                .settings
                .sidebar_pinned_session_ids_by_profile
                .insert(key, ids(&["older", "newer"]));
            cx.notify();
        });
        let target = cx.debug_bounds("pinned-toggle").unwrap().center();
        cx.simulate_mouse_move(target, Some(MouseButton::Left), gpui::Modifiers::default());
        cx.simulate_mouse_up(target, MouseButton::Left, gpui::Modifiers::default());
        shell.update(cx, |shell, cx| {
            assert_eq!(shell.active_sidebar_pins(cx), ids(&["older", "newer"]));
            shell.sidebar_resort.clear();
            shell.sidebar_new_keys.clear();
            shell.reduced_motion = true;
            cx.notify();
        });

        // Even with no regular rows, a temporary destination can unpin one.
        let from = cx.debug_bounds("chat-newer").unwrap().center();
        cx.simulate_mouse_down(from, MouseButton::Left, gpui::Modifiers::default());
        // 9px: past the drag threshold AND the 8px click slop, so the press
        // commits into the visible transfer (see PendingSidebarSessionDrag).
        // zui starts the drag on this move's bubble phase, after the capture
        // drag-move ran, so the promotion lands on the next move — replay the
        // position once, as a real pointer's next event would.
        cx.simulate_mouse_move(
            from + gpui::point(px(9.0), px(0.0)),
            Some(MouseButton::Left),
            gpui::Modifiers::default(),
        );
        cx.simulate_mouse_move(
            from + gpui::point(px(9.0), px(0.0)),
            Some(MouseButton::Left),
            gpui::Modifiers::default(),
        );
        let target = cx
            .debug_bounds("sidebar-regular-sessions")
            .unwrap()
            .center();
        cx.simulate_mouse_move(target, Some(MouseButton::Left), gpui::Modifiers::default());
        cx.simulate_mouse_up(target, MouseButton::Left, gpui::Modifiers::default());
        shell.update(cx, |shell, cx| {
            assert_eq!(shell.active_sidebar_pins(cx), ids(&["older"]));
            assert_eq!(shell.sidebar_visible_order(cx), ids(&["older", "newer"]));
            assert!(shell.sidebar_resort.is_empty());
            assert!(shell.sidebar_new_keys.is_empty());
            cx.notify();
        });

        // Dropping in the lower half of a pinned row inserts after that row.
        let from = cx.debug_bounds("chat-newer").unwrap().center();
        cx.simulate_mouse_down(from, MouseButton::Left, gpui::Modifiers::default());
        // 9px: past the drag threshold AND the 8px click slop, so the press
        // commits into the visible transfer (see PendingSidebarSessionDrag).
        // zui starts the drag on this move's bubble phase, after the capture
        // drag-move ran, so the promotion lands on the next move — replay the
        // position once, as a real pointer's next event would.
        cx.simulate_mouse_move(
            from + gpui::point(px(9.0), px(0.0)),
            Some(MouseButton::Left),
            gpui::Modifiers::default(),
        );
        cx.simulate_mouse_move(
            from + gpui::point(px(9.0), px(0.0)),
            Some(MouseButton::Left),
            gpui::Modifiers::default(),
        );
        let row = cx.debug_bounds("chat-older").unwrap();
        let target = gpui::point(row.center().x, row.bottom() - px(3.0));
        cx.simulate_mouse_move(target, Some(MouseButton::Left), gpui::Modifiers::default());
        shell.read_with(cx, |shell, cx| {
            assert!(shell.sidebar_transfer_extra_gap("pinned") > 0.0);
            assert_eq!(shell.active_sidebar_pins(cx), ids(&["older"]));
        });
        cx.simulate_mouse_up(target, MouseButton::Left, gpui::Modifiers::default());
        shell.update(cx, |shell, cx| {
            assert_eq!(shell.active_sidebar_pins(cx), ids(&["older", "newer"]));
            assert!(shell.sidebar_resort.is_empty());
            assert!(shell.sidebar_new_keys.is_empty());
            cx.notify();
        });

        // Existing pin-to-pin reordering still works with the shared payload.
        shell.update(cx, |shell, cx| {
            shell.reduced_motion = false;
            cx.notify();
        });
        let from = cx.debug_bounds("chat-newer").unwrap().center();
        cx.simulate_mouse_down(from, MouseButton::Left, gpui::Modifiers::default());
        // 9px: past the drag threshold AND the 8px click slop, so the press
        // commits into the visible transfer (see PendingSidebarSessionDrag).
        // zui starts the drag on this move's bubble phase, after the capture
        // drag-move ran, so the promotion lands on the next move — replay the
        // position once, as a real pointer's next event would.
        cx.simulate_mouse_move(
            from + gpui::point(px(9.0), px(0.0)),
            Some(MouseButton::Left),
            gpui::Modifiers::default(),
        );
        cx.simulate_mouse_move(
            from + gpui::point(px(9.0), px(0.0)),
            Some(MouseButton::Left),
            gpui::Modifiers::default(),
        );
        let row = cx.debug_bounds("chat-older").unwrap();
        let target = gpui::point(row.center().x, row.top() + px(3.0));
        cx.simulate_mouse_move(target, Some(MouseButton::Left), gpui::Modifiers::default());
        cx.simulate_mouse_up(target, MouseButton::Left, gpui::Modifiers::default());
        shell.update(cx, |shell, cx| {
            assert_eq!(shell.active_sidebar_pins(cx), ids(&["newer", "older"]));
            assert!(
                shell.sidebar_resort.is_empty(),
                "successful reorder must not replay the movement"
            );
            assert!(shell.sidebar_new_keys.is_empty());
            assert!(shell.sidebar_session_transfer.is_none());
            assert!(shell.sidebar_session_return.is_none());
        });

        // Suppressing a completed drag must not disable later activity-driven glides.
        shell.update(cx, |shell, cx| {
            let key = shell.active_sidebar_pin_profile_key(cx).unwrap();
            for id in shell.active_sidebar_pins(cx) {
                shell.apply_sidebar_pin_change(
                    key.clone(),
                    commutator_proto::SidebarPinChange::Unpin { session_id: id },
                    cx,
                );
            }
            cx.notify();
        });
        let epoch = shell.update(cx, |shell, cx| {
            assert_eq!(shell.sidebar_visible_order(cx), ids(&["older", "newer"]));
            shell.resort_epoch
        });
        shell.update(cx, |shell, cx| {
            shell.state.update(cx, |state, _| {
                state
                    .chats
                    .iter_mut()
                    .find(|chat| chat.id == "newer")
                    .unwrap()
                    .last_message_at = Some(Utc::now() + chrono::Duration::seconds(1));
            });
            cx.notify();
        });
        shell.update(cx, |shell, cx| {
            assert_eq!(shell.sidebar_visible_order(cx), ids(&["newer", "older"]));
            assert!(shell.resort_epoch > epoch);
            assert!(!shell.sidebar_resort.is_empty());
        });
        // A collapsed Sessions header remains an unpin target and opens on drop.
        shell.update(cx, |shell, cx| {
            // The engine confirmed ["older"]; earlier drops are settled.
            shell.sidebar_pin_write = None;
            shell.state.update(cx, |state, _| {
                state.sidebar_preferences.pinned_session_ids = ids(&["older"]);
            });
            shell.sidebar_session_return = None;
            shell.sidebar_resort.clear();
            shell.sidebar_disclosure_motion.clear();
            cx.notify();
        });
        let toggle = cx.debug_bounds("sessions-toggle").unwrap().center();
        cx.simulate_mouse_down(toggle, MouseButton::Left, gpui::Modifiers::default());
        cx.simulate_mouse_up(toggle, MouseButton::Left, gpui::Modifiers::default());
        shell.update(cx, |shell, cx| {
            assert!(!shell.sessions_open);
            shell.sidebar_disclosure_motion.clear();
            cx.notify();
        });
        let from = cx.debug_bounds("chat-older").unwrap().center();
        cx.simulate_mouse_down(from, MouseButton::Left, gpui::Modifiers::default());
        // 9px: past the drag threshold AND the 8px click slop, so the press
        // commits into the visible transfer (see PendingSidebarSessionDrag).
        // zui starts the drag on this move's bubble phase, after the capture
        // drag-move ran, so the promotion lands on the next move — replay the
        // position once, as a real pointer's next event would.
        cx.simulate_mouse_move(
            from + gpui::point(px(9.0), px(0.0)),
            Some(MouseButton::Left),
            gpui::Modifiers::default(),
        );
        cx.simulate_mouse_move(
            from + gpui::point(px(9.0), px(0.0)),
            Some(MouseButton::Left),
            gpui::Modifiers::default(),
        );
        let target = cx.debug_bounds("sessions-toggle").unwrap().center();
        cx.simulate_mouse_move(target, Some(MouseButton::Left), gpui::Modifiers::default());
        cx.simulate_mouse_up(target, MouseButton::Left, gpui::Modifiers::default());
        shell.read_with(cx, |shell, cx| {
            assert!(shell.sessions_open);
            assert!(shell.active_sidebar_pins(cx).is_empty());
        });
    }

    #[gpui::test]
    fn working_chats_sit_in_their_own_section_under_activity(cx: &mut gpui::TestAppContext) {
        use super::*;

        struct SidebarHost(Entity<Shell>);
        impl Render for SidebarHost {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                self.0.update(cx, |shell, cx| {
                    div()
                        .w(px(280.0))
                        .h(px(800.0))
                        .child(shell.render_chat_sidebar(&Theme::default(), cx))
                })
            }
        }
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
        let (host, cx) = cx.add_window_view(|_, cx| {
            SidebarHost(cx.new(|cx| {
                let state = cx.new(|_| AppState::new());
                let mut shell = Shell::new(
                    state,
                    EngineBootConfig {
                        data_dir: dir.path().into(),
                        ipc_port: 0,
                        default_harness: commutator_proto::HarnessId::Mock,
                    },
                    cx,
                );
                shell.settings.sidebar_organization = SidebarOrganization::InOneList;
                shell.reduced_motion = true;
                shell.state.update(cx, |state, _| {
                    state.workspace_scope = Some(WorkspaceScope::Local);
                    state.local_device_id = Some("local".into());
                    state.chats = ["a", "b", "c"]
                        .into_iter()
                        .enumerate()
                        .map(|(ix, id)| {
                            serde_json::from_value(serde_json::json!({
                                "id": id, "title": id, "deviceId": "local", "archived": false,
                                "createdAt": Utc::now() - chrono::Duration::minutes(ix as i64),
                            }))
                            .unwrap()
                        })
                        .collect();
                    // "a", the newest, is under way.
                    state.begin_pending_send("a", "m1", Utc::now());
                });
                shell
            }))
        });
        let shell = host.read_with(cx, |host, _| host.0.clone());
        let order = shell.update(cx, |shell, cx| shell.sidebar_visible_order(cx));
        assert_eq!(order, ids(&["b", "c", "a"]));
        let working = cx.debug_bounds("chat-a").unwrap();
        let activity = cx.debug_bounds("chat-c").unwrap();
        assert!(working.top() > activity.bottom(), "Working sits below Activity");
    }

    #[gpui::test]
    fn archive_pill_follows_a_still_pointer_down_the_list(cx: &mut gpui::TestAppContext) {
        use super::*;

        struct SidebarHost(Entity<Shell>);
        impl Render for SidebarHost {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                self.0.update(cx, |shell, cx| {
                    div()
                        .w(px(280.0))
                        .h(px(800.0))
                        .child(shell.render_chat_sidebar(&Theme::default(), cx))
                })
            }
        }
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
        let (host, cx) = cx.add_window_view(|_, cx| {
            SidebarHost(cx.new(|cx| {
                let state = cx.new(|_| AppState::new());
                let mut shell = Shell::new(
                    state,
                    EngineBootConfig {
                        data_dir: dir.path().into(),
                        ipc_port: 0,
                        default_harness: commutator_proto::HarnessId::Mock,
                    },
                    cx,
                );
                shell.settings.sidebar_organization = SidebarOrganization::InOneList;
                shell.reduced_motion = true;
                // Archived rows must be drawn: their copy shares the row key.
                shell.archived_open = true;
                shell.state.update(cx, |state, _| {
                    state.workspace_scope = Some(WorkspaceScope::Local);
                    state.local_device_id = Some("local".into());
                    state.chats = ["a", "b", "c"]
                        .into_iter()
                        .enumerate()
                        .map(|(ix, id)| {
                            serde_json::from_value(serde_json::json!({
                                "id": id, "title": id, "deviceId": "local", "archived": false,
                                "createdAt": Utc::now() - chrono::Duration::minutes(ix as i64),
                            }))
                            .unwrap()
                        })
                        .collect();
                });
                shell
            }))
        });
        let shell = host.read_with(cx, |host, _| host.0.clone());
        let order = shell.update(cx, |shell, cx| shell.sidebar_visible_order(cx));
        assert_eq!(order, ids(&["a", "b", "c"]));
        let state = shell.read_with(cx, |shell, _| shell.state.clone());

        let row = cx.debug_bounds("chat-a").unwrap();
        cx.simulate_mouse_move(row.center(), None, gpui::Modifiers::default());
        let pointer = cx.debug_bounds("chat-time-a").unwrap().center();
        // Just above the glyph still archives rather than opening the row.
        let edge = gpui::point(pointer.x, pointer.y - px(8.0));
        cx.simulate_mouse_move(edge, None, gpui::Modifiers::default());
        cx.simulate_click(edge, gpui::Modifiers::default());
        shell.read_with(cx, |shell, _| assert!(shell.chat_hover_resync));
        cx.simulate_mouse_move(pointer, None, gpui::Modifiers::default());
        for (archived, next) in [
            ("a", Some(("b", "chat-time-b"))),
            ("b", Some(("c", "chat-time-c"))),
            ("c", None),
        ] {
            cx.simulate_click(pointer, gpui::Modifiers::default());
            shell.read_with(cx, |shell, _| {
                assert!(shell.chat_hover_resync);
                assert_eq!(
                    shell.chat_status_hover.as_deref(),
                    Some(format!("chat-{archived}").as_str())
                );
            });
            // The engine round-trip lands; the next row slides up under the
            // unmoved pointer.
            state.update(cx, |state, cx| {
                state
                    .chats
                    .iter_mut()
                    .find(|chat| chat.id == archived)
                    .unwrap()
                    .archived = true;
                cx.notify();
            });
            cx.run_until_parked();
            shell.update(cx, |shell, cx| {
                shell.sidebar_resort.clear();
                shell.sidebar_new_keys.clear();
                cx.notify();
            });
            cx.run_until_parked();
            // Its Archived-section copy shares the row key and must not stay lit.
            assert_eq!(
                crate::motion::hover_t(&format!("chat-{archived}-hover")),
                0.0
            );
            let expected = next.map(|(next, _)| format!("chat-{next}"));
            shell.read_with(cx, |shell, _| {
                assert_eq!(shell.chat_status_hover, expected);
            });
            if let Some((_, corner)) = next {
                assert!(cx.debug_bounds(corner).unwrap().contains(&pointer));
            }
        }

        // Real pointer movement hands hover back to gpui's own tracking.
        let row = cx.debug_bounds("chat-c").unwrap();
        cx.simulate_mouse_move(row.center(), None, gpui::Modifiers::default());
        shell.read_with(cx, |shell, _| assert!(!shell.chat_hover_resync));
    }

    #[test]
    fn missing_duplicate_and_archived_pins_do_not_disturb_regular_rows() {
        let recency = ids(&["b", "a", "c"]);
        assert_eq!(
            project_pinned_first(&recency, &ids(&["archived", "a", "a"])),
            ids(&["a", "b", "c"])
        );
    }

    #[test]
    fn filtered_pin_reorder_preserves_every_other_pins_relative_order() {
        let saved = ids(&["a1", "b1", "a2", "archived", "b2"]);
        let visible = ids(&["a1", "a2"]);
        assert_eq!(
            reorder_visible_pins(&saved, &visible, 0, 1),
            ids(&["b1", "a2", "a1", "archived", "b2"])
        );
    }

    #[test]
    fn pin_reorder_rejects_invalid_or_noop_moves() {
        let saved = ids(&["a", "b"]);
        assert_eq!(reorder_visible_pins(&saved, &saved, 0, 0), saved);
        assert_eq!(reorder_visible_pins(&saved, &saved, 8, 0), saved);
    }

    #[test]
    fn pin_cleanup_retains_archived_and_prunes_deleted() {
        let mut saved = ids(&["active", "archived", "deleted", "active"]);
        let known = HashSet::from(["active".to_string(), "archived".to_string()]);
        assert!(retain_known_pins(&mut saved, &known));
        assert_eq!(saved, ids(&["active", "archived"]));
        assert!(!retain_known_pins(&mut saved, &known));
    }

    #[test]
    fn pin_cleanup_for_one_profile_leaves_other_profiles_untouched() {
        let mut settings = crate::settings::UiSettings::default();
        settings
            .sidebar_pins_mut("local".to_string())
            .extend(ids(&["local-active", "local-deleted"]));
        settings
            .sidebar_pins_mut("synced:org-1:user-1".to_string())
            .push("synced-pin".to_string());

        let known = HashSet::from(["local-active".to_string()]);
        assert!(retain_known_pins(
            settings.sidebar_pins_mut("local".to_string()),
            &known,
        ));
        assert_eq!(settings.sidebar_pins("local"), ["local-active"]);
        assert_eq!(settings.sidebar_pins("synced:org-1:user-1"), ["synced-pin"]);
    }

    #[test]
    fn sidebar_hit_testing_uses_compact_and_mixed_row_heights() {
        assert_eq!(super::row_drop_index(31.0, &[29.0, 29.0], false), Some(1));
        assert_eq!(super::row_drop_index(61.0, &[29.0, 29.0], false), None);
        assert_eq!(super::row_drop_index(48.0, &[45.0, 63.0], false), Some(1));
        assert_eq!(super::row_drop_index(-1.0, &[29.0], false), None);
        assert_eq!(super::row_drop_index(-1.0, &[29.0], true), Some(0));
        assert_eq!(super::row_drop_index(500.0, &[29.0, 45.0], true), Some(1));
    }

    #[test]
    fn pinned_drop_index_quantizes_clamps_and_rejects_outside() {
        assert_eq!(pinned_session_drop_index(-1.0, 3), None);
        assert_eq!(pinned_session_drop_index(0.0, 3), Some(0));
        assert_eq!(
            pinned_session_drop_index(super::super::SIDEBAR_SESSION_SLOT, 3),
            Some(1)
        );
        assert_eq!(pinned_session_drop_index(500.0, 3), None);
        assert_eq!(pinned_session_drop_index(0.0, 0), None);
    }

    #[test]
    fn pinned_drag_accounts_for_disclosure_header_and_scroll() {
        // The first row starts below the scroll viewport by the list's top
        // padding, the disclosure header and its body inset.
        let viewport_top = 100.0;
        let row_top = viewport_top
            + super::super::SIDEBAR_LIST_PAD_TOP
            + super::SIDEBAR_DISCLOSURE_HEADER_HEIGHT
            + super::SIDEBAR_DISCLOSURE_BODY_INSET;
        assert_eq!(
            super::pinned_session_pointer_y(row_top, viewport_top, 0.0),
            0.0
        );
        assert_eq!(
            pinned_session_drop_index(super::pinned_session_pointer_y(125.0, viewport_top, 0.0), 3),
            None,
        );
        assert_eq!(
            pinned_session_drop_index(
                super::pinned_session_pointer_y(row_top, viewport_top, 63.0),
                3
            ),
            Some(1),
        );
    }

    #[test]
    fn sidebar_wide_pin_drag_clamps_to_the_nearest_pinned_slot() {
        assert_eq!(pinned_session_clamped_index(-50.0, 3), Some(0));
        assert_eq!(
            pinned_session_clamped_index(super::super::SIDEBAR_SESSION_SLOT, 3),
            Some(1)
        );
        assert_eq!(pinned_session_clamped_index(500.0, 3), Some(2));
        assert_eq!(pinned_session_clamped_index(0.0, 0), None);
    }

    #[test]
    fn session_transfers_only_change_pin_membership_and_order() {
        use super::{SidebarSessionDrop, sidebar_session_drop_pins};
        let saved = ids(&["hidden", "a", "b", "hidden-tail"]);
        let visible = ids(&["a", "b"]);
        assert_eq!(
            sidebar_session_drop_pins(&saved, &visible, "normal", SidebarSessionDrop::Regular),
            saved
        );
        assert_eq!(
            sidebar_session_drop_pins(&saved, &visible, "normal", SidebarSessionDrop::Pinned(1)),
            ids(&["hidden", "a", "normal", "b", "hidden-tail"])
        );
        assert_eq!(
            sidebar_session_drop_pins(&saved, &visible, "normal", SidebarSessionDrop::Pinned(2)),
            ids(&["hidden", "a", "b", "normal", "hidden-tail"])
        );
        assert_eq!(
            sidebar_session_drop_pins(&saved, &visible, "a", SidebarSessionDrop::Regular),
            ids(&["hidden", "b", "hidden-tail"])
        );
        assert_eq!(
            sidebar_session_drop_pins(&saved, &visible, "a", SidebarSessionDrop::Pinned(1)),
            ids(&["hidden", "b", "a", "hidden-tail"])
        );
        assert_eq!(
            sidebar_session_drop_pins(&[], &[], "first", SidebarSessionDrop::Pinned(0)),
            ids(&["first"])
        );
        assert!(
            sidebar_session_drop_pins(
                &ids(&["only"]),
                &ids(&["only"]),
                "only",
                SidebarSessionDrop::Regular
            )
            .is_empty()
        );
    }

    #[test]
    fn pinned_edge_scroll_is_proportional_and_lifecycle_bound() {
        let top = 100.0;
        let bottom = 300.0;
        assert_eq!(pinned_drag_scroll_delta(200.0, top, bottom), 0.0);
        assert_eq!(pinned_drag_scroll_delta(124.0, top, bottom), -6.0);
        assert_eq!(pinned_drag_scroll_delta(276.0, top, bottom), 6.0);
        assert_eq!(
            pinned_drag_scroll_step(true, 4, 4, 20.0, 100.0, 6.0),
            Some(26.0)
        );
        assert_eq!(pinned_drag_scroll_step(false, 4, 4, 20.0, 100.0, 6.0), None);
        assert_eq!(pinned_drag_scroll_step(true, 3, 4, 20.0, 100.0, 6.0), None);
    }

    #[test]
    fn pinned_drag_snapshot_requires_the_same_remote_order() {
        let snapshot = ids(&["a", "b"]);
        assert!(pinned_drag_snapshot_is_valid("a", &snapshot, &snapshot));
        assert!(!pinned_drag_snapshot_is_valid(
            "a",
            &snapshot,
            &ids(&["b", "a"])
        ));
        assert!(!pinned_drag_snapshot_is_valid("a", &snapshot, &ids(&["a"])));
    }
}

pub(super) fn pinned_drag_scroll_step(
    drag_active: bool,
    loop_generation: u64,
    drag_generation: u64,
    current: f32,
    max: f32,
    delta: f32,
) -> Option<f32> {
    if !drag_active || loop_generation != drag_generation || delta == 0.0 {
        return None;
    }
    let next = (current + delta).clamp(0.0, max.max(0.0));
    (next != current).then_some(next)
}

pub(super) fn pinned_drag_snapshot_is_valid(
    dragged_id: &str,
    snapshot_ids: &[String],
    current_ids: &[String],
) -> bool {
    snapshot_ids.iter().any(|id| id == dragged_id) && snapshot_ids == current_ids
}

#[derive(Clone)]
struct ActiveChatRow {
    status: ChatIndicator,
    chat: commutator_proto::Chat,
    folder: String,
    branch: Option<String>,
    change_request: Option<commutator_proto::ChangeRequestSummary>,
    group: Option<(String, String)>,
}

/// The Agents panel's order (t3code's): what waits on you, then finished
/// and not seen, then under way, then the rest. Latest first within each.
/// Two same-named projects on one device: the folder each sits in
/// (`~/work/app` → `work`), the shortest thing that tells them apart.
/// ponytail: equal parent folders still tie; show more of the path if that turns up.
fn project_place_hint(path: &str) -> String {
    let mut parts = path.trim_end_matches(['/', '\\']).rsplit(['/', '\\']);
    parts.next();
    parts.next().filter(|part| !part.is_empty()).unwrap_or(path).to_string()
}

/// What tells a project from the others of its name: its device, or its
/// folder's place when they share one. `None` when the name is enough.
pub(super) fn project_suffix(
    projects: &[(&str, &commutator_proto::Space)],
    name: &str,
    space: &commutator_proto::Space,
    state: &AppState,
) -> Option<String> {
    let same: Vec<_> = projects.iter().filter(|(other, _)| *other == name).collect();
    if same.len() < 2 {
        return None;
    }
    Some(if same.iter().all(|(_, other)| other.device_id == space.device_id) {
        project_place_hint(&space.path)
    } else {
        state.device_name(&space.device_id).unwrap_or("Unknown device").to_string()
    })
}

#[test]
fn project_place_hint_names_the_parent_folder() {
    assert_eq!(project_place_hint("/Users/me/work/app"), "work");
    assert_eq!(project_place_hint("/Users/me/Developers/app/"), "Developers");
    assert_eq!(project_place_hint(r"C:\src\app"), "src");
    assert_eq!(project_place_hint("/app"), "/app");
}

fn agents_rank(status: ChatIndicator) -> u8 {
    match status {
        ChatIndicator::AwaitingInput | ChatIndicator::Errored => 0,
        ChatIndicator::Completed => 1,
        ChatIndicator::Working | ChatIndicator::Waiting => 2,
        ChatIndicator::Idle => 3,
    }
}

pub(super) fn compare_sidebar_chats(
    sort: SidebarSort,
    left: &commutator_proto::Chat,
    right: &commutator_proto::Chat,
) -> std::cmp::Ordering {
    let primary = match sort {
        SidebarSort::Created => right.created_at.cmp(&left.created_at),
        SidebarSort::LastUpdated => right
            .last_message_at
            .unwrap_or(right.created_at)
            .cmp(&left.last_message_at.unwrap_or(left.created_at)),
    };
    primary.then_with(|| left.id.cmp(&right.id))
}

/// The space-filter dropdown, `Some` while open. The same searchable-menu
/// recipe as the composer's ref picker: filter input on top
/// (`PaletteSearch` context so ↑↓/⏎ bubble to the card), ranked substring
/// rows, keyboard highlight.
pub(super) struct SpacesMenu {
    search: Entity<ComposerInput>,
    /// Keyboard highlight — an index into [`Shell::spaces_menu_rows`], or
    /// that list's length when the pinned "New project" footer holds it.
    active: usize,
    /// Tracked on the card — puts it on the keyboard dispatch path while the
    /// search input holds focus (the structure every working picker uses).
    focus: FocusHandle,
    list_scroll: gpui::ScrollHandle,
    _search_events: Subscription,
}

pub(super) struct SidebarViewMenu {
    submenu: Option<usize>,
    submenu_active: Option<usize>,
    submenu_bounds: Option<gpui::Bounds<gpui::Pixels>>,
    submenu_on_left: bool,
    hover_intent: popover::HoverIntent<usize>,
    /// Keyboard cursor. Mouse-opened menus start without one so the persisted
    /// radio/check state is the only selection signal until an arrow key is
    /// pressed.
    active: Option<usize>,
    focus: FocusHandle,
}

struct SidebarViewOptionsTooltip;

impl Render for SidebarViewOptionsTooltip {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::tooltip::frosted(crate::tooltip::card(&Theme::of(cx).for_popup()).child("Sidebar view options"))
    }
}

#[derive(Clone, Copy)]
enum SidebarViewRow {
    ChatsView,
    ProjectsView,
    ByProject,
    Compact,
    ShowProjectIcon,
    ShowProjectLabel,
    ByDevice,
    InOneList,
    LastUpdated,
    Created,
    ShowBranch,
    ShowPullRequest,
    ShowHarness,
    ShowProjectFilter,
    ShowAsleep,
    ShowArchived,
    ShowDevices,
}

impl SidebarViewRow {
    /// Radio choices dismiss their submenu after selection. Show toggles
    /// stay open for batch changes.
    fn closes_submenu(self) -> bool {
        matches!(
            self,
            Self::ChatsView
                | Self::ProjectsView
                | Self::InOneList
                | Self::LastUpdated
                | Self::Created
        )
    }
}

/// By project and By device are checkboxes: checking one beside the other
/// nests the new one inside; unchecking one leaves the other.
fn toggle_organization(organization: SidebarOrganization, device: bool) -> SidebarOrganization {
    use SidebarOrganization::*;
    match (organization, device) {
        (ByProject, false) | (ByDevice, true) => InOneList,
        (ProjectThenDevice | DeviceThenProject, false) => ByDevice,
        (ProjectThenDevice | DeviceThenProject, true) => ByProject,
        (ByDevice, false) => DeviceThenProject,
        (ByProject, true) => ProjectThenDevice,
        (_, false) => ByProject,
        (_, true) => ByDevice,
    }
}

fn organized_by_device(organization: SidebarOrganization) -> bool {
    use SidebarOrganization::*;
    matches!(organization, ByDevice | ProjectThenDevice | DeviceThenProject)
}

fn organized_by_project(organization: SidebarOrganization) -> bool {
    use SidebarOrganization::*;
    matches!(organization, ByProject | ProjectThenDevice | DeviceThenProject)
}

/// A two-level sidebar's nested group sits this far in from its outer one,
/// room for the tree line's elbow.
const SIDEBAR_TREE_INDENT: f32 = 16.0;
/// Room between a header's icon and the tree line leaving it.
const SIDEBAR_TREE_ICON_GAP: f32 = 8.5;
/// How far above a nested group the line reaches up toward its outer
/// header's icon (that group's empty body, the list gap and the gap to the
/// icon); a nested group drops the section gap above its header.
const SIDEBAR_TREE_RISE: f32 = SIDEBAR_DISCLOSURE_BODY_INSET
    + SIDEBAR_LIST_GAP
    + SIDEBAR_DISCLOSURE_HEADER_HEIGHT / 2.0
    - SIDEBAR_TREE_ICON_GAP;
/// Where a header icon's middle sits across the row.
const SIDEBAR_TREE_X: f32 = Theme::SPACE_SM + SIDEBAR_ACTIVE_HARNESS_ICON_SIZE / 2.0;

/// The tree line's rounded `└` under a header icon, from `top` down to
/// `bottom` and across to `right`.
fn tree_elbow(top: f32, bottom: f32, right: f32, color: gpui::Hsla) -> gpui::Div {
    div()
        .absolute()
        .left(px(SIDEBAR_TREE_X))
        .top(px(top))
        .w(px(right - SIDEBAR_TREE_X))
        .h(px(bottom - top))
        .border_l_1()
        .border_b_1()
        .rounded_bl(px(6.0))
        .border_color(color)
}

/// The tree line straight down under a header icon from `top`: `height`
/// long, or to the bottom when `None`.
fn tree_stem(top: f32, height: Option<f32>, color: gpui::Hsla) -> gpui::Div {
    div()
        .absolute()
        .left(px(SIDEBAR_TREE_X))
        .top(px(top))
        .w(px(1.0))
        .bg(color)
        .map(|el| match height {
            Some(height) => el.h(px(height)),
            None => el.bottom_0(),
        })
}

/// The view-menu row shown in slot `ix`: Organize lists By project above By
/// device when projects are the outer level.
fn sidebar_view_row_at(ix: usize, organization: SidebarOrganization) -> usize {
    match (organization, ix) {
        (SidebarOrganization::ProjectThenDevice, 2) => 3,
        (SidebarOrganization::ProjectThenDevice, 3) => 2,
        _ => ix,
    }
}

/// Dragging By project or By device by its handle (`device` says which)
/// over the other swaps which level is outside.
#[derive(Clone, Copy)]
struct OrganizeDrag {
    device: bool,
}

impl Render for OrganizeDrag {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

/// In a two-level organization, a chat's inner group and the outer one it
/// nests under, as (key, label, parent key, parent label). Project-less
/// chats share one "No project" project.
fn sidebar_nested_group(
    state: &AppState,
    organization: SidebarOrganization,
    chat: &commutator_proto::Chat,
) -> Option<(String, String, String, String)> {
    let (project, project_label) = match sidebar_project_group(state, chat) {
        (key, _) if key.starts_with("home:") => ("home".to_string(), "No project".to_string()),
        group => group,
    };
    let device = chat.device_id.clone();
    let device_label = state
        .device_name(&device)
        .unwrap_or("Unknown device")
        .to_string();
    match organization {
        SidebarOrganization::ProjectThenDevice => Some((
            format!("{project}@{device}"),
            device_label,
            project,
            project_label,
        )),
        SidebarOrganization::DeviceThenProject => Some((
            format!("{device}/{project}"),
            project_label,
            device,
            device_label,
        )),
        _ => None,
    }
}

/// Gives each nested group whose outer group has no chat of its own that
/// outer group, empty, just before it, so the nesting has a header to
/// hang from.
fn insert_parent_groups<T>(
    groups: &mut Vec<(Option<(String, String)>, Vec<T>)>,
    parents: &HashMap<String, String>,
    labels: &HashMap<String, String>,
) {
    let mut ix = 0;
    while ix < groups.len() {
        let parent = groups[ix]
            .0
            .as_ref()
            .and_then(|(key, _)| parents.get(key))
            .cloned();
        if let Some(parent) = parent
            && let Some(label) = labels.get(&parent)
            && !groups
                .iter()
                .any(|(group, _)| group.as_ref().is_some_and(|(key, _)| *key == parent))
        {
            groups.insert(ix, (Some((parent, label.clone())), Vec::new()));
            ix += 1;
        }
        ix += 1;
    }
}

/// In one list, chats under way sit in a Working section under Activity, as
/// on iOS (`ActivityList.shelf`): running, or waiting on background work.
const SIDEBAR_WORKING_GROUP: &str = "working";

fn sidebar_working(status: ChatIndicator) -> bool {
    matches!(status, ChatIndicator::Working | ChatIndicator::Waiting)
}

const SIDEBAR_VIEW_GROUPS: [(&str, std::ops::Range<usize>); 5] = [
    ("Sidebar", 0..2),
    ("Organize", 2..5),
    ("Sort", 5..7),
    ("Show", 7..15),
    // The Projects sidebar's Show: just its Asleep and Archived shelves.
    ("Show", 13..15),
];

/// The Compact toggle's index in the view menu's top-level item space.
const SIDEBAR_VIEW_COMPACT: usize = SIDEBAR_VIEW_GROUPS.len();
/// The Projects sidebar's Devices toggle, after Compact.
const SIDEBAR_VIEW_DEVICES: usize = SIDEBAR_VIEW_COMPACT + 1;
/// New workspace…, last in both.
const SIDEBAR_VIEW_WORKSPACE: usize = SIDEBAR_VIEW_DEVICES + 1;

/// Top-level view-menu items in order. Organize, Sort and Show only shape
/// the Chats sidebar, so the Projects sidebar offers just the view switch.
fn sidebar_view_menu_items(view: SidebarView) -> &'static [usize] {
    match view {
        SidebarView::Projects => &[
            0,
            4,
            SIDEBAR_VIEW_COMPACT,
            SIDEBAR_VIEW_DEVICES,
            SIDEBAR_VIEW_WORKSPACE,
        ],
        _ => &[0, 1, 2, 3, SIDEBAR_VIEW_COMPACT, SIDEBAR_VIEW_WORKSPACE],
    }
}

const SIDEBAR_VIEW_ROWS: [SidebarViewRow; 15] = [
    SidebarViewRow::ChatsView,
    SidebarViewRow::ProjectsView,
    SidebarViewRow::ByDevice,
    SidebarViewRow::ByProject,
    SidebarViewRow::InOneList,
    SidebarViewRow::LastUpdated,
    SidebarViewRow::Created,
    SidebarViewRow::ShowBranch,
    SidebarViewRow::ShowPullRequest,
    SidebarViewRow::ShowHarness,
    SidebarViewRow::ShowProjectIcon,
    SidebarViewRow::ShowProjectLabel,
    SidebarViewRow::ShowProjectFilter,
    SidebarViewRow::ShowAsleep,
    SidebarViewRow::ShowArchived,
];

// list items stay tightly related at 2px, while section boundaries use 12px
// (well over 2x the intra-list gap). Disclosure content gets a small 4px
// handoff from its header without leaving dead space while collapsed.
const SIDEBAR_SECTION_GAP: f32 = 12.0;
/// The Projects sidebar's row height: the Agents panel's chat rows', so the
/// two lists line up.
fn project_tree_row_height(compact: bool) -> f32 {
    super::sidebar_row_height(compact, true, false, false)
}
/// A worktree group's inset under its project group.
const SIDEBAR_WORKTREE_INDENT: f32 = 14.0;
/// The Agents list's least dragged height (Shepherd's).
const AGENTS_PANEL_MIN: f32 = 60.0;
pub(super) const SIDEBAR_DISCLOSURE_HEADER_HEIGHT: f32 = 28.0;
pub(super) const SIDEBAR_DISCLOSURE_BODY_INSET: f32 = 4.0;
const SIDEBAR_DISCLOSURE_SECTION_HEIGHT: f32 =
    SIDEBAR_SECTION_GAP + SIDEBAR_DISCLOSURE_HEADER_HEIGHT;
/// The Archived shelf shows this many rows, then "Show more" pages by
/// [`ARCHIVED_PAGE_ROWS`].
const ARCHIVED_INITIAL_ROWS: usize = 10;
const ARCHIVED_PAGE_ROWS: usize = 25;

/// Put this machine's device group first without disturbing the recency-based
/// order of any remote groups. A targeted promotion is more truthful than a
/// full name sort: local context leads, then the user's chosen chat sort wins.
fn promote_local_device_group<T>(
    groups: &mut Vec<(Option<(String, String)>, Vec<T>)>,
    local_device_id: Option<&str>,
) {
    let Some(local_device_id) = local_device_id else {
        return;
    };
    let Some(index) = groups.iter().position(|(group, _)| {
        group
            .as_ref()
            .is_some_and(|(device_id, _)| device_id == local_device_id)
    }) else {
        return;
    };
    if index > 0 {
        let local = groups.remove(index);
        groups.insert(0, local);
    }
}

/// Project-mode group of a chat as (key, label). Projects sharing a
/// repository identity fold into one group named for their representative
/// space; project-less sessions group per device as "No project".
fn sidebar_project_group(state: &AppState, chat: &commutator_proto::Chat) -> (String, String) {
    match state.space_for_chat(chat) {
        Some(space) => (
            commutator_proto::view::project_key(space),
            state.representative_space(space).display_name().to_string(),
        ),
        None => match chat.space_id.clone() {
            Some(space_id) => (space_id, "?".to_string()),
            None => (format!("home:{}", chat.device_id), "No project".to_string()),
        },
    }
}

/// Worktree-mode group of a chat as (key, label, parent). A chat in its
/// project's own folder (or with no folder) sits in the project group; one
/// running in a worktree gets `device:folder`, labelled `project / folder`,
/// with the project group as parent so it nests under it (Shepherd's tree).
fn sidebar_worktree_group(
    state: &AppState,
    names: &HashMap<String, String>,
    // A device level between project and worktrees.
    devices: bool,
    chat: &commutator_proto::Chat,
) -> (String, String, Option<String>) {
    let (project_key, project) = sidebar_project_group(state, chat);
    // A project's chats sit under the device they run on: its own
    // checkout's in the device's group, a worktree's nested under that.
    // Its label stays the project's (the Agents panel's place); the
    // Projects row names the device itself.
    let device = (devices && state.space_for_chat(chat).is_some())
        .then(|| sidebar_device_group_key(&project_key, &chat.device_id));
    let trim = |path: &str| path.trim().trim_end_matches(['/', '\\']).to_string();
    let space_path = state.space_for_chat(chat).map(|space| trim(&space.path));
    let folder = chat.cwd.as_deref().map(trim).filter(|cwd| !cwd.is_empty());
    match folder {
        // Project-less chats stay one "No project" group, whatever folder
        // (often a dated scratch one) each runs in.
        Some(folder) if space_path.is_some() && Some(&folder) != space_path.as_ref() => {
            let key = format!("{}:{folder}", chat.device_id);
            // The name the user gave it (Rename…), else its first chat's
            // title once it has one (the auto-titler's, or the user's); the
            // folder's name until then.
            // ponytail: scans all chats per call, index by folder if the sidebar slows.
            let first_title = || {
                state
                    .chats
                    .iter()
                    .filter(|other| {
                        other.device_id == chat.device_id
                            && other.cwd.as_deref().map(trim).as_ref() == Some(&folder)
                    })
                    .min_by_key(|other| other.created_at)
                    .and_then(|first| first.title.as_deref())
                    .map(str::trim)
                    .filter(|title| !title.is_empty())
            };
            let name = names
                .get(&key)
                .map(String::as_str)
                .or_else(first_title)
                .unwrap_or_else(|| folder.rsplit(['/', '\\']).next().unwrap_or(&folder));
            (
                key.clone(),
                format!("{project} / {name}"),
                Some(device.unwrap_or(project_key)),
            )
        }
        _ => match device {
            Some(device) => (device, project, Some(project_key)),
            None => (project_key, project, None),
        },
    }
}

/// The Projects sidebar's group for a project on one device.
fn sidebar_device_group_key(project_key: &str, device_id: &str) -> String {
    format!("{project_key}@{device_id}")
}

/// The listed worktrees of each project in `project_keys` that no group
/// shows yet (no chat runs there), by project key, as (space id, worktree).
fn sidebar_closed_worktrees(
    // Keyed by device group when the Projects sidebar shows devices, else
    // by project.
    devices: bool,
    spaces: &[commutator_proto::Space],
    listed: &HashMap<String, Vec<commutator_proto::RepoRef>>,
    project_keys: &HashSet<String>,
    group_keys: &HashSet<&str>,
) -> HashMap<String, Vec<(String, commutator_proto::RepoRef)>> {
    let mut closed: HashMap<String, Vec<(String, commutator_proto::RepoRef)>> = HashMap::new();
    for space in spaces {
        let project = commutator_proto::view::project_key(space);
        if !project_keys.contains(&project) {
            continue;
        }
        for worktree in listed.get(&space.id).into_iter().flatten() {
            let Some(path) = worktree.worktree_path.as_deref() else {
                continue;
            };
            let key = format!(
                "{}:{}",
                space.device_id,
                path.trim().trim_end_matches(['/', '\\'])
            );
            if !group_keys.contains(key.as_str()) {
                closed
                    .entry(if devices {
                        sidebar_device_group_key(&project, &space.device_id)
                    } else {
                        project.clone()
                    })
                    .or_default()
                    .push((space.id.clone(), worktree.clone()));
            }
        }
    }
    closed
}

/// Moves each worktree group right after its project group, the project
/// taking the place of whichever of them comes first. A worktree whose
/// project has no group of its own stays where it is.
// ponytail: O(groups²), fine for a sidebar.
fn nest_worktree_groups<T>(
    groups: Vec<(Option<(String, String)>, Vec<T>)>,
    parents: &HashMap<String, String>,
) -> Vec<(Option<(String, String)>, Vec<T>)> {
    let keys: Vec<Option<String>> = groups
        .iter()
        .map(|(group, _)| group.as_ref().map(|(key, _)| key.clone()))
        .collect();
    let root = |key: &Option<String>| {
        key.as_ref().map(|key| {
            let mut root = key;
            while let Some(parent) = parents
                .get(root)
                .filter(|parent| keys.iter().any(|k| k.as_ref() == Some(*parent)))
            {
                root = parent;
            }
            root.clone()
        })
    };
    let roots: Vec<Option<String>> = keys.iter().map(root).collect();
    let mut slots: Vec<_> = groups.into_iter().map(Some).collect();
    let mut out = Vec::with_capacity(slots.len());
    for i in 0..slots.len() {
        if slots[i].is_none() {
            continue;
        }
        let Some(r) = roots[i].clone() else {
            out.extend(slots[i].take());
            continue;
        };
        if let Some(j) = keys.iter().position(|k| k.as_ref() == Some(&r)) {
            out.extend(slots[j].take());
        }
        for j in 0..slots.len() {
            if roots[j].as_ref() == Some(&r) {
                out.extend(slots[j].take());
            }
        }
    }
    out
}

/// A project or worktree row in the Projects sidebar: as tall as an Agents
/// row, a 13px label with `subline` (branch or folder) under it when not
/// compact; 8px padding and radius. A `nested` (worktree) row keeps the full
/// width and insets its content instead, hanging off its project's icon by a
/// tree line; `tree_first` when it is the first under it (the line starts
/// under the project's icon, else under the row above's).
#[allow(clippy::too_many_arguments)]
fn project_tree_row(
    theme: &Theme,
    id: SharedString,
    compact: bool,
    // 0 a project, 1 a device, 2 a worktree: each steps in a level.
    depth: usize,
    tree_first: bool,
    // A worktree whose device has another after it, or such a device: the
    // line from the project's icon runs on past it.
    line_through: bool,
    // A device row (a worktree steps in to depth 1 too while devices hide).
    device: bool,
    active: bool,
    mark: Option<AnyElement>,
    label: gpui::Div,
    subline: Option<AnyElement>,
    status: Option<AnyElement>,
    fold: Option<AnyElement>,
) -> gpui::Stateful<gpui::Div> {
    let height = project_tree_row_height(compact);
    let label = super::sidebar_faded_label(id.clone(), true, label);
    let row = div()
        .id(id)
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .h(px(height))
        .px(px(8.0))
        .rounded(px(8.0))
        .cursor_pointer()
        .text_size(crate::typography::ui_rems(13.0))
        .text_color(theme.text)
        .when(active, |el| el.bg(theme.glass_hover()))
        .when(!active, |el| el.hover(|el| el.bg(theme.glass_hover())));
    // The mark's box, carrying a worktree's tree line: from the level of the
    // row above's icon (under the project's, for the first) round into it.
    // ponytail: assumes the row above lays out alike (a project without a
    // branch line sits its icon a few px lower).
    let icon_size = SIDEBAR_ACTIVE_HARNESS_ICON_SIZE;
    let pitch = height + SIDEBAR_LIST_GAP;
    let mid = icon_size / 2.0;
    // The elbow's leg across, and its corner's radius (gpui caps a radius at
    // half the box's narrower side). The lines are translucent, so no two
    // pieces overlap: a line running on stops where the next elbow starts,
    // and leaves an elbow where its corner starts to bend.
    let leg = SIDEBAR_TREE_INDENT - mid - 3.0;
    let bend = leg / 2.0;
    let slot = mark.map(|mark| {
        div()
            .flex_none()
            .relative()
            .size(px(icon_size))
            .flex()
            .items_center()
            .justify_center()
            .child(mark)
            .when(depth > 0, |el| {
                let top = if tree_first {
                    icon_size + 2.0 - pitch
                } else if depth == 1 && device {
                    // The line from the device above runs down to here.
                    mid - leg
                } else {
                    // Off the row above's elbow, where it bends away.
                    mid - pitch - bend
                };
                el.child(
                    div()
                        .absolute()
                        .left(px(mid - SIDEBAR_TREE_INDENT))
                        .top(px(top))
                        .w(px(leg))
                        .h(px(mid - top))
                        .border_l_1()
                        .border_b_1()
                        .rounded_bl(px(bend))
                        .border_color(theme.text_muted.opacity(0.25)),
                )
            })
            .when(line_through, |el| {
                // At the project's icon: on down from where a device's elbow
                // bends, or through a worktree's row, to the next row's elbow.
                let (x, top) = if depth == 2 {
                    (mid - 2.0 * SIDEBAR_TREE_INDENT, mid - leg)
                } else {
                    (mid - SIDEBAR_TREE_INDENT, mid - bend)
                };
                el.child(
                    div()
                        .absolute()
                        .left(px(x))
                        .top(px(top))
                        .w(px(1.0))
                        .h(px(mid + pitch - leg - top))
                        .bg(theme.text_muted.opacity(0.25)),
                )
            })
    });
    let row = row.when(depth > 0, |el| {
        el.pl(px(8.0 + SIDEBAR_TREE_INDENT * depth as f32))
    });
    let row = if compact {
        row.children(slot).child(label)
    } else {
        // Two lines, the mark leading the first.
        let slot = slot.unwrap_or_else(|| div().flex_none().size(px(icon_size)));
        row.child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(slot)
                        .child(label),
                )
                .children(subline.map(|subline| {
                    div()
                        .pl(px(SIDEBAR_ACTIVE_HARNESS_ICON_SIZE + 8.0))
                        .child(subline)
                })),
        )
    };
    row.children(status).children(fold)
}

/// A non-compact project or worktree row's second line: its branch, the
/// checkout's uncommitted `+N −M`, and its pull request's state.
fn project_tree_subline(
    theme: &Theme,
    branch: SharedString,
    diff: Option<(u32, u32)>,
    pr: Option<AnyElement>,
) -> AnyElement {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .text_size(crate::typography::ui_rems(11.0))
        .text_color(theme.text_muted)
        // The branch takes the slack, so the changes sit at the right edge.
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(3.0))
                // An svg doesn't inherit the text color.
                .child(
                    icon(icons::GIT_BRANCH)
                        .size(px(11.0))
                        .flex_none()
                        .text_color(theme.text_muted),
                )
                .child(div().min_w_0().truncate().child(branch)),
        )
        .children(diff.map(|(adds, dels)| {
            div()
                .flex_none()
                .flex()
                .flex_row()
                .gap(px(4.0))
                .child(div().text_color(theme.success).child(format!("+{adds}")))
                .child(div().text_color(theme.danger).child(format!("−{dels}")))
        }))
        .children(pr.map(|badge| div().flex_none().child(badge)))
        .into_any_element()
}

/// A Projects-sidebar group's status, as the phones pick it: its most
/// pressing chat's (a question, then unseen done, waiting, working, failed),
/// idle when none is.
fn project_tree_status(statuses: impl IntoIterator<Item = ChatIndicator>) -> ChatIndicator {
    let rank = |status: &ChatIndicator| match status {
        ChatIndicator::AwaitingInput => 0,
        ChatIndicator::Completed => 1,
        ChatIndicator::Waiting => 2,
        ChatIndicator::Working => 3,
        ChatIndicator::Errored => 4,
        ChatIndicator::Idle => 5,
    };
    statuses
        .into_iter()
        .min_by_key(rank)
        .unwrap_or(ChatIndicator::Idle)
}

/// Shared quiet rule for sidebar groups and palette sections.
pub(super) fn sidebar_separator(theme: &Theme) -> gpui::Div {
    div().h(px(1.0)).bg(theme.border.opacity(0.6))
}

/// `icon` leads the label — a project group's icon, which its rows then omit.
/// Every sidebar section's header (Pinned, Sessions, Archived, project
/// groups and custom sections): a muted label, `count` as a muted badge
/// beside it while the section is collapsed, then any action and the
/// disclosure chevron.
pub(super) fn sidebar_disclosure_header(
    theme: &Theme,
    icon: Option<AnyElement>,
    label: SharedString,
    count: Option<usize>,
    action: Option<AnyElement>,
    chevron: AnyElement,
) -> gpui::Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .h(px(SIDEBAR_DISCLOSURE_HEADER_HEIGHT))
        .px(px(Theme::SPACE_SM))
        .cursor_pointer()
        .children(icon)
        .child(super::sidebar_faded_label(
            "sidebar-disclosure-label".into(),
            false,
            div()
                .text_size(crate::typography::ui_rems(12.0))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text_muted.opacity(0.5))
                .child(label),
        ))
        .children(count.map(|count| sidebar_count_badge(theme, count)))
        .child(div().flex_1())
        .children(action)
        .child(chevron)
}

/// Section header glyphs (chevron, `+`, `…`) share the label's muted tone.
pub(super) fn sidebar_header_glyph(theme: &Theme) -> gpui::Hsla {
    theme.text_muted.opacity(0.5)
}

/// A collapsed section's session count, cut like the sidebar's pull-request
/// badge (16pt tall, 4pt radius, monospace digits) in a muted tone.
fn sidebar_count_badge(theme: &Theme, count: usize) -> gpui::Div {
    div()
        .flex_none()
        .h(px(16.0))
        .px(px(4.0))
        .flex()
        .items_center()
        .rounded(px(4.0))
        .bg(crate::theme::ink(0.06))
        .text_size(px(10.0))
        .font_weight(gpui::FontWeight::MEDIUM)
        .font_family(theme.font_mono.clone())
        .text_color(theme.text_muted.opacity(0.7))
        .child(SharedString::from(count.to_string()))
}

/// `order` (the projects as the filter lists them now) ahead of the
/// `previous` order's other keys, which keep their places after.
fn reordered_space_order(order: Vec<String>, previous: &[String]) -> Vec<String> {
    let rest: Vec<String> = previous
        .iter()
        .filter(|key| !order.contains(key))
        .cloned()
        .collect();
    order.into_iter().chain(rest).collect()
}

/// One activatable row of the open dropdown, in nav order. `AddSpace` names
/// the card's pinned "New project" footer, not a list row — keyboard nav
/// maps the list-length index to it.
#[derive(Clone, PartialEq)]
pub(super) enum SpacesMenuRow {
    All,
    Space(String),
    /// Chats outside any project ([`crate::state::NO_PROJECT_FILTER`]).
    NoProject,
    AddSpace,
}

/// New project navigates devices, locations, then folders on a command-palette surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProjectStep {
    Devices,
    Locations,
    Folders,
}

pub(super) struct AddSpaceFlow {
    step: ProjectStep,
    location: Option<(String, Option<String>)>,
    /// The selected device.
    device: Option<Device>,
    /// Filter input; Enter descends into the highlighted folder. Carries the
    /// tab-completion ghost (the faint suffix ⇥ accepts), and a trailing `/`
    /// on a folder-naming query descends immediately.
    search: Entity<ComposerInput>,
    browser: Loadable<FolderListing>,
    /// The selected device's mounted drives/volumes.
    /// Best-effort: an error just leaves the section at Home only.
    drives: Loadable<Vec<DriveEntry>>,
    /// Requested browser path (`None` = the device's default, i.e. home).
    browser_path: Option<String>,
    /// The device's home (the path a `None` browse resolved to) — breadcrumbs
    /// fold everything up to here into the Home crumb.
    home: Option<String>,
    /// Best-effort git seed for the CURRENT browser path (known when we
    /// descended through an entry whose `is_repo` we saw; the owning device's
    /// SpacesSync re-verifies either way).
    browser_repo: bool,
    /// Keyboard highlight within the current step’s filtered rows.
    active: usize,
    submit_busy: bool,
    /// A clone into the open folder is running (`owner/name`).
    cloning: Option<String>,
    error: Option<SharedString>,
    /// Tracked on the card (`track_focus`) — puts the card on the keyboard
    /// dispatch path so ↑↓/⌫/esc reach `add_space_key` while the search input
    /// holds focus (the structure every working picker uses).
    focus: FocusHandle,
    /// Folder-list scroll — keyboard navigation keeps the highlighted row in
    /// view (`scroll_to_item`).
    list_scroll: gpui::ScrollHandle,
    /// Horizontal breadcrumb strip; `crumb_key` is the path it last revealed.
    crumb_scroll: gpui::ScrollHandle,
    crumb_key: String,
    focus_pending: bool,
    load_task: Option<Task<()>>,
    drives_task: Option<Task<()>>,
    submit_task: Option<Task<()>>,
    /// Folders matching the query anywhere under the device's home (Home
    /// location only).
    home_search: HomeFolderSearch,
    _search_events: Subscription,
}

/// Shorter queries match nearly every folder under home; they are not sent.
const HOME_FOLDER_MIN_QUERY_CHARS: usize = 2;
const HOME_FOLDER_RESULTS: u16 = 20;
const HOME_FOLDER_INDEX_RETRY: Duration = Duration::from_millis(500);
const HOME_FOLDER_INDEX_RETRY_MAX: Duration = Duration::from_secs(2);

/// The new-project picker's search over the device's home, answered by the
/// host's home search index (the one projectless chats use). Entering Home
/// starts the index; leaving Home or closing the picker releases it unless a
/// projectless chat warmed it.
#[derive(Default)]
struct HomeFolderSearch {
    /// Bumped per request; an answer to an older one is dropped.
    generation: u64,
    loading: bool,
    /// The host's index was still scanning at the last answer.
    indexing: bool,
    results: Vec<HomeFolderMatch>,
    /// A request reached the host, so it may hold an index to release.
    started: bool,
    /// The host predates `SearchHomeFolders`; the section stays hidden.
    unsupported: bool,
    task: Option<Task<()>>,
    /// The request that started the host's index.
    warm_task: Option<Task<()>>,
}

/// Refresh `SearchHomeFolders` until indexing finishes, backing off between
/// replies. `generation` identifies the query; `None` is a one-shot warm-up
/// whose answer only tells whether the host supports the method.
fn request_home_folders(
    engine: crate::state::EngineHandle,
    device_id: Option<String>,
    local: Option<String>,
    query: String,
    generation: Option<u64>,
    cx: &mut Context<Shell>,
) -> Task<()> {
    let request = SearchHomeFoldersRequest {
        query,
        limit: Some(HOME_FOLDER_RESULTS),
    };
    cx.spawn(async move |this, cx| {
        let mut params = match serde_json::to_value(&request) {
            Ok(serde_json::Value::Object(params)) => params,
            _ => return,
        };
        add_space_target(&mut params, device_id.as_deref(), local.as_deref());
        let params = serde_json::Value::Object(params);
        let mut delay = HOME_FOLDER_INDEX_RETRY;
        loop {
            let result = engine
                .client()
                .call(methods::SEARCH_HOME_FOLDERS, params.clone())
                .await;
            let retry = this
                .update(cx, |shell, cx| {
                    let selected = shell
                        .add_space
                        .as_ref()
                        .and_then(|flow| shell.add_space_folder_rows(cx).get(flow.active).cloned());
                    let Some(search) = shell.add_space.as_mut().map(|flow| &mut flow.home_search)
                    else {
                        return false;
                    };
                    if generation.is_some() && generation != Some(search.generation) {
                        return false;
                    }
                    if let Err(commutator_rpc::RpcError::UnknownMethod(_)) = &result {
                        search.unsupported = true;
                        search.started = false;
                        search.loading = false;
                        search.indexing = false;
                        cx.notify();
                        return false;
                    }
                    if generation.is_none() || search.unsupported {
                        return false;
                    }
                    search.loading = false;
                    search.indexing = false;
                    match result.map(serde_json::from_value::<HomeFolderSearchResult>) {
                        Ok(Ok(found)) => {
                            search.indexing = found.indexing;
                            search.results = found.matches;
                        }
                        Ok(Err(error)) => {
                            tracing::debug!(%error, "home folder search answer did not decode");
                        }
                        Err(error) => tracing::debug!(%error, "home folder search failed"),
                    }
                    let retry = search.indexing;
                    // New partial results may reorder the rows under the cursor.
                    if let Some(selected) = selected
                        && let Some(active) = shell
                            .add_space_folder_rows(cx)
                            .iter()
                            .position(|row| row == &selected)
                        && let Some(flow) = shell.add_space.as_mut()
                    {
                        flow.active = active;
                    }
                    cx.notify();
                    retry
                })
                .unwrap_or(false);
            if !retry {
                break;
            }
            // The stored task is dropped on edits, navigation or close. Wait
            // after the reply so slow hosts never accumulate parallel calls.
            cx.background_executor().timer(delay).await;
            delay = (delay * 2).min(HOME_FOLDER_INDEX_RETRY_MAX);
            let current = this
                .update(cx, |shell, _| {
                    shell.add_space_in_home()
                        && shell.add_space.as_ref().is_some_and(|flow| {
                            generation == Some(flow.home_search.generation)
                                && !flow.home_search.unsupported
                        })
                })
                .unwrap_or(false);
            if !current {
                break;
            }
        }
    })
}

/// One row of the Folders step, in navigation order.
#[derive(Clone, Debug, PartialEq)]
enum FolderRow {
    /// A subfolder of the open folder, matched by name.
    Local(commutator_proto::FolderEntry),
    /// A folder anywhere under home.
    Home(HomeFolderMatch),
    /// Clone a repository into the open folder: a pasted git URL, or one of
    /// the user's GitHub repositories matching the query.
    Clone(CloneRow),
}

#[derive(Clone, Debug, PartialEq)]
struct CloneRow {
    url: String,
    /// `owner/name`.
    label: String,
    /// From the user's GitHub repositories (vs a pasted URL).
    github: bool,
    private: bool,
}


/// A query that is a git remote: an `https://`/`ssh://`/`git://` URL with an
/// owner and a name, or scp-style `git@host:owner/name`.
fn git_url(query: &str) -> Option<String> {
    let query = query.trim();
    if query.contains(char::is_whitespace) {
        return None;
    }
    let path = if let Some(rest) = ["https://", "http://", "ssh://", "git://"]
        .iter()
        .find_map(|scheme| query.strip_prefix(scheme))
    {
        rest.split_once('/')?.1
    } else if let Some((user_host, path)) = query.split_once(':')
        && user_host.contains('@')
        && !user_host.contains('/')
    {
        path
    } else {
        return None;
    };
    let mut parts = path.trim_matches('/').split('/').filter(|part| !part.is_empty());
    (parts.next().is_some() && parts.next().is_some()).then(|| query.to_owned())
}

/// `owner/name` of a git remote, for labels.
fn git_url_label(url: &str) -> String {
    let path = url
        .trim()
        .trim_end_matches('/')
        .trim_end_matches(".git")
        .rsplit_once(['/', ':'])
        .map(|(rest, name)| {
            let owner = rest.rsplit(['/', ':']).next().unwrap_or_default();
            if owner.is_empty() {
                name.to_owned()
            } else {
                format!("{owner}/{name}")
            }
        });
    path.unwrap_or_else(|| url.to_owned())
}

/// `targetDeviceId` for a remote device; local calls skip the relay.
fn add_space_target(
    params: &mut serde_json::Map<String, serde_json::Value>,
    device_id: Option<&str>,
    local: Option<&str>,
) {
    if let Some(target) = device_id
        && local != Some(target)
    {
        params.insert(
            "targetDeviceId".into(),
            serde_json::Value::String(target.to_owned()),
        );
    }
}

/// The title over the picker's matches from under home, with the host's
/// search status trailing.
fn home_folders_header(theme: &Theme, status: Option<&'static str>) -> gpui::Div {
    home_folders_header_titled(theme, "In Home").when_some(status, |header, status| {
        header.child(div().opacity(0.7).child(status))
    })
}

/// A titled section of the Folders step's results ("In Home", "From GitHub").
fn home_folders_header_titled(theme: &Theme, title: &'static str) -> gpui::Div {
    div()
        .px(px(8.0))
        .pt(px(2.0))
        .pb(px(4.0))
        .flex()
        .items_center()
        .gap(px(8.0))
        .text_size(crate::typography::ui_rems(11.0))
        .text_color(theme.text_muted)
        .child(title)
}

/// A folder from under home: its name (query highlighted), then where it
/// lives (`~/…`), marked when it is a repository.
fn home_folder_row(
    row: gpui::Stateful<gpui::Div>,
    found: &HomeFolderMatch,
    query: &str,
    theme: &Theme,
    cx: &Context<Shell>,
) -> gpui::Stateful<gpui::Div> {
    let (name, parent) = match found.relative.rsplit_once('/') {
        Some((parent, name)) => (name, format!("~/{parent}")),
        None => (found.relative.as_str(), "~".to_owned()),
    };
    let (path, is_repo) = (found.path.clone(), found.is_repo);
    row.aria_label(SharedString::from(format!("{name} in {parent}")))
        .child(
            icon(icons::FOLDER)
                .size(px(16.0))
                .flex_none()
                .text_color(theme.text_muted),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(8.0))
                .overflow_hidden()
                .child(div().flex_none().child(popover::search_highlight(
                    SharedString::from(name.to_owned()),
                    Some(query),
                    theme,
                )))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(theme.text_muted)
                        .child(SharedString::from(parent)),
                ),
        )
        .when(is_repo, |el| {
            el.child(
                icon(icons::GIT_BRANCH)
                    .size(px(14.0))
                    .flex_none()
                    .text_color(theme.text_muted),
            )
        })
        .on_click(
            cx.listener(move |this, _, _, cx| this.add_space_descend(path.clone(), is_repo, cx)),
        )
}

/// A clone-here row: the owner's avatar (a pasted URL gets the git glyph),
/// `owner/name`, a Private badge, and what Enter does.
fn clone_row(
    row: gpui::Stateful<gpui::Div>,
    clone: &CloneRow,
    query: &str,
    theme: &Theme,
    cx: &Context<Shell>,
) -> gpui::Stateful<gpui::Div> {
    let owner = clone.label.split('/').next().unwrap_or_default().to_owned();
    let leading = if clone.github {
        crate::pull_request_media::avatar(
            &owner,
            SharedString::from(format!("clone-avatar-{}", clone.label)),
            16.0,
            theme,
        )
    } else {
        icon(icons::GIT_BRANCH)
            .size(px(16.0))
            .flex_none()
            .text_color(theme.text_muted)
            .into_any_element()
    };
    let target = clone.clone();
    row.aria_label(SharedString::from(format!("Clone {} here", clone.label)))
        .child(leading)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(popover::search_highlight(
                    SharedString::from(clone.label.clone()),
                    Some(query),
                    theme,
                )),
        )
        .when(clone.private, |el| {
            el.child(crate::settings::widgets::badge(theme, "Private"))
        })
        .child(
            div()
                .flex_none()
                .text_size(crate::typography::ui_rems(11.0))
                .text_color(theme.text_muted)
                .child(SharedString::from("Clone here")),
        )
        .on_click(cx.listener(move |this, _, _, cx| this.add_space_clone(target.clone(), cx)))
}

/// Folder crumbs shown before the middle folds into `…`, and how many of the
/// deepest stay visible once it does.
const CRUMB_FOLDERS_MAX: usize = 3;
const CRUMB_FOLDERS_TAIL: usize = 2;

/// Fold the middle of a deep trail: returns the folders hidden behind `…`,
/// leaving the deepest [`CRUMB_FOLDERS_TAIL`] in `folders`.
fn fold_crumb_folders<T>(folders: &mut Vec<T>) -> Vec<T> {
    if folders.len() <= CRUMB_FOLDERS_MAX {
        return Vec::new();
    }
    folders
        .drain(..folders.len() - CRUMB_FOLDERS_TAIL)
        .collect()
}

struct Crumb {
    name: SharedString,
    glyph: Option<&'static str>,
    current: bool,
    target: CrumbTarget,
}

enum CrumbTarget {
    Devices,
    Locations,
    Location(String, Option<String>),
    Folder(String),
    /// The `…` fold; opens [`Shell::render_project_crumb_menu`].
    More,
}

fn device_glyph(platform: &str) -> &'static str {
    match platform {
        "macos" | "darwin" => icons::LAPTOP,
        "web" => icons::GLOBAL,
        "ios" | "android" => icons::SMARTPHONE,
        _ => icons::MONITOR,
    }
}

/// Segment-aware "is `path` at or under `base`" (`/media/a` is not under
/// `/media/ab`); a root base covers everything. Either separator counts, so
/// Windows drive paths (`D:\` under `D:\`) work too.
fn path_under(path: &str, base: &str) -> bool {
    let path = folder_path_key(path);
    let base = folder_path_key(base);
    let base = base.trim_end_matches(['/', '\\']);
    base.is_empty()
        || path
            .strip_prefix(base)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', '\\']))
}

/// The space-row Rename dialog (same shape as [`RenameChatDialog`]).
pub(super) struct RenameSpaceDialog {
    pub space_id: String,
    /// Renaming a worktree's sidebar name instead: its `device:path` key.
    pub worktree: Option<String>,
    pub input: Entity<ComposerInput>,
    pub focus_pending: bool,
    pub _events: Subscription,
}

/// Dot color for a chat's display status (tab dots + Sessions rows).
pub(crate) fn status_dot_color(status: ChatIndicator, theme: &Theme) -> gpui::Hsla {
    match status {
        // Preset activity tone, not warning amber: running is routine.
        ChatIndicator::Working => theme.busy,
        // Shepherd's "blocked / needs you" red; its question-mark glyph
        // ([`awaiting_input_glyph`]) keeps it apart from Errored's dot.
        ChatIndicator::AwaitingInput => theme.danger,
        // Not working, not done: background work will wake it.
        ChatIndicator::Waiting => theme.text_muted.opacity(0.55),
        ChatIndicator::Errored => theme.danger.opacity(0.65),
        // Green: finished-but-unseen reads as "ready for you".
        ChatIndicator::Completed => theme.success, // emerald-400
        ChatIndicator::Idle => crate::theme::ink(0.14),
    }
}

/// Shepherd's status glyph for an agent waiting on you: its question mark,
/// 15 px, in the AwaitingInput color (it overhangs the 13 px slot as in Shepherd).
pub(crate) fn awaiting_input_glyph(theme: &Theme) -> gpui::Svg {
    icon(icons::STATUS_QUESTION)
        .size(px(15.0))
        .text_color(status_dot_color(ChatIndicator::AwaitingInput, theme))
}

// Handle-based rail host for the spaces dropdown: its list is a plain
// tracked scroller, so the trait's default metrics/press/drag (off the live
// ScrollHandle) apply unchanged.
impl popover::ScrollRailHost for Shell {
    fn rail_bar(&mut self) -> &mut popover::MenuScrollbarState {
        &mut self.spaces_menu_bar
    }

    fn rail_scroll(&self) -> Option<gpui::ScrollHandle> {
        self.spaces_menu.get().map(|menu| menu.list_scroll.clone())
    }
}

impl Shell {
    pub(super) fn begin_sidebar_disclosure_motion(
        &mut self,
        key: &str,
        resting_height: f32,
        target_height: f32,
    ) {
        let previous = self.sidebar_disclosure_motion.get(key).copied();
        let from = previous
            .filter(|motion| motion.animating())
            .map(SidebarDisclosureMotion::current)
            .unwrap_or(resting_height);
        let epoch = previous.map_or(1, |motion| motion.epoch + 1);
        self.sidebar_disclosure_motion.insert(
            key.to_owned(),
            SidebarDisclosureMotion::new(epoch, from, target_height),
        );
    }

    pub(super) fn render_sidebar_disclosure_body(
        &self,
        key: &str,
        open: bool,
        full_height: f32,
        content: AnyElement,
    ) -> AnyElement {
        let target = if open { full_height } else { 0.0 };
        let frame = div().w_full().flex_none().overflow_hidden().child(content);
        let Some(tween) = self
            .sidebar_disclosure_motion
            .get(key)
            .copied()
            .filter(|motion| motion.animating())
        else {
            return frame.h(px(target)).into_any_element();
        };
        let denominator = full_height.max(1.0);
        frame
            .with_animation(
                SharedString::from(format!("sidebar-disclosure-{key}-{}", tween.epoch)),
                motion::COLLAPSE.animation(),
                move |el, t| {
                    let height = motion::lerp(tween.from, tween.to, t);
                    let reveal = (height / denominator).clamp(0.0, 1.0);
                    el.h(px(height))
                        .opacity(0.35 + 0.65 * reveal)
                        .relative()
                        .top(px(-3.0 * (1.0 - reveal)))
                },
            )
            .into_any_element()
    }

    pub(super) fn sidebar_disclosure_chevron(
        &self,
        key: &str,
        open: bool,
        theme: &Theme,
    ) -> AnyElement {
        let resting_reveal = if open { 1.0 } else { 0.0 };
        let chevron = icon(icons::ALT_ARROW_RIGHT)
            .size(px(12.0))
            .text_color(sidebar_header_glyph(theme));
        if let Some(tween) = self
            .sidebar_disclosure_motion
            .get(key)
            .copied()
            .filter(|motion| motion.animating())
        {
            let denominator = tween.from.max(tween.to).max(1.0);
            let from = (tween.from / denominator).clamp(0.0, 1.0);
            let to = (tween.to / denominator).clamp(0.0, 1.0);
            div()
                .flex_none()
                .size(px(12.0))
                .child(chevron.with_animation(
                    SharedString::from(format!("sidebar-chevron-{key}-{}", tween.epoch)),
                    motion::COLLAPSE.animation(),
                    move |el, t| {
                        let reveal = motion::lerp(from, to, t);
                        el.with_transformation(gpui::Transformation::rotate(gpui::percentage(
                            reveal * 0.25,
                        )))
                    },
                ))
                .into_any_element()
        } else {
            div()
                .flex_none()
                .size(px(12.0))
                .child(
                    chevron.with_transformation(gpui::Transformation::rotate(gpui::percentage(
                        resting_reveal * 0.25,
                    ))),
                )
                .into_any_element()
        }
    }
    // ---- space filter ----

    /// Set the sidebar's session filter (`None` = All spaces). On the
    /// new-session canvas the space context follows the filter — the canvas
    /// default is "the space you're looking at".
    pub(super) fn set_space_filter(&mut self, filter: Option<String>, cx: &mut Context<Self>) {
        if self.settings.space_filter != filter {
            self.cancel_pinned_session_drag(cx);
        }
        self.settings.space_filter = filter.clone();
        if let Some(space_id) = filter
            && self.state.read(cx).selected_chat.is_none()
        {
            let space = (space_id != crate::state::NO_PROJECT_FILTER).then_some(space_id);
            self.state.update(cx, |s, cx| s.select_space(space, cx));
        }
        self.close_spaces_menu(cx);
        self.schedule_save(cx);
        cx.notify();
    }

    /// Close the space-filter dropdown through the exit animation (no-op when
    /// it isn't open). Every close path funnels here so the menu always
    /// animates out instead of vanishing.
    pub(super) fn close_spaces_menu(&mut self, cx: &mut Context<Self>) {
        if self.spaces_menu.begin_close() {
            popover::reap_popup(cx, |shell: &mut Self| &mut shell.spaces_menu);
            cx.notify();
        }
    }

    fn on_spaces_menu_list_hover(
        &mut self,
        hovered: &bool,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.spaces_menu_bar.set_list_hovered(*hovered) {
            cx.notify();
        }
    }

    /// Open the new-session canvas in a just-added space, preserving the
    /// sidebar's current project filter.
    pub(super) fn land_in_space(&mut self, space_id: String, cx: &mut Context<Self>) {
        self.cancel_pinned_session_drag(cx);
        self.follow_workspace(Some(&space_id), cx);
        self.set_route(Route::Chat, cx);
        self.focus_composer(cx);
        // "All" stays as-is; an explicit project filter follows the new
        // project so the first send lands in a visible session.
        if self.settings.space_filter.is_some() {
            self.settings.space_filter = Some(space_id.clone());
        }
        self.nav.push(NavEntry::Chat(String::new()));
        self.settings.last_space_id = Some(space_id.clone());
        self.state.update(cx, |s, cx| {
            // Leave the chat first: that restores the canvas pick set aside
            // when it opened, which must not win over the project just added.
            s.select_chat(None, cx);
            s.select_space(Some(space_id), cx);
        });
        self.schedule_save(cx);
        cx.notify();
    }

    // ---- sidebar sections ----

    pub(super) fn sidebar_transfer_extra_gap(&self, group: &str) -> f32 {
        self.sidebar_session_transfer
            .as_ref()
            .or_else(|| {
                self.sidebar_session_return
                    .as_ref()
                    .map(|state| &state.transfer)
            })
            .and_then(|drag| drag.section_gaps.get(group))
            .map_or(0.0, |gap| {
                if self.reduced_motion {
                    gap.to
                } else {
                    gap.current()
                }
            })
    }

    fn render_sidebar_gap_row(
        &mut self,
        row: AnyElement,
        id: &str,
        group: &str,
        index: usize,
    ) -> AnyElement {
        let returning = self.sidebar_session_transfer.is_none();
        let transfer = if let Some(drag) = self.sidebar_session_transfer.as_mut() {
            Some(drag)
        } else {
            self.sidebar_session_return
                .as_mut()
                .map(|returning| &mut returning.transfer)
        };
        let Some(drag) = transfer else {
            return row;
        };
        // Pin-to-pin keeps the existing sibling-slide implementation.
        let target = if returning || (group == "pinned" && drag.source_group == "pinned") {
            0.0
        } else {
            drag.preview
                .as_ref()
                .filter(|gap| gap.group == group)
                .map_or(0.0, |gap| {
                    sidebar_gap_offset(
                        index,
                        (drag.source_group == group).then_some(drag.source_index),
                        gap.index,
                        drag.row_height + SIDEBAR_LIST_GAP,
                    )
                })
        };
        let slide = drag
            .siblings
            .entry(id.to_owned())
            .or_insert_with(|| SidebarSessionSlide {
                from: 0.0,
                to: 0.0,
                epoch: drag.slide.epoch,
                started: std::time::Instant::now(),
            });
        slide.retarget(target);
        let (from, to, epoch) = (slide.from, slide.to, slide.epoch);
        let frame = div().relative().child(row);
        if !returning || self.reduced_motion {
            frame.top(px(to)).into_any_element()
        } else {
            frame
                .with_animation(
                    SharedString::from(format!("session-gap-{id}-{epoch}")),
                    TAB_SLIDE.animation(),
                    move |el, t| el.top(px(motion::lerp(from, to, t))),
                )
                .into_any_element()
        }
    }

    /// The press crossed zui's drag threshold, so a drag is active — but
    /// whether it is one is not settled: released within the click slop over
    /// its source, zui cancels it back into the click it was meant to be.
    /// Record it and lift nothing yet; the promotion to a real transfer
    /// happens in `contain_pinned_session_drag`, on the first drag move past
    /// the slop. (Lifting here would re-key the row's element state and the
    /// cancellation would find no drag origin to unwind, losing the click.)
    pub(super) fn begin_sidebar_session_press(
        &mut self,
        payload: &SidebarSessionDrag,
        cursor_offset: Point<Pixels>,
        window: &Window,
    ) {
        self.sidebar_drag_pending = Some(PendingSidebarSessionDrag {
            payload: payload.clone(),
            press: self
                .sidebar_drag_press
                .unwrap_or_else(|| window.mouse_position()),
            cursor_offset,
        });
    }

    pub(super) fn begin_sidebar_session_transfer(
        &mut self,
        payload: &SidebarSessionDrag,
        cursor_offset: Point<Pixels>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.chat_status_hover = None;
        self.sidebar_drag_pending = None;
        self.cancel_pinned_session_drag(cx);
        self.sidebar_session_return = None;
        self.pinned_session_drag_generation = self.pinned_session_drag_generation.wrapping_add(1);
        let lifted = window.mouse_position() - cursor_offset;
        self.sidebar_session_transfer = Some(SidebarSessionTransfer {
            payload: payload.clone(),
            origin: std::rc::Rc::new(std::cell::Cell::new(
                window.mouse_position() - cursor_offset,
            )),
            cursor_offset,
            pointer: window.mouse_position(),
            viewport: None,
            preview: None,
            source_group: String::new(),
            source_index: 0,
            row_height: 0.0,
            source_collapse: SidebarSessionSlide {
                from: 0.0,
                to: 0.0,
                epoch: 0,
                started: std::time::Instant::now(),
            },
            collapsed_height: 0.0,
            section_gaps: Default::default(),
            siblings: Default::default(),
            slide: SidebarSessionSlide {
                from: f32::from(lifted.y),
                to: f32::from(lifted.y),
                epoch: self.pinned_session_drag_generation << 32,
                started: std::time::Instant::now(),
            },
            slide_x: SidebarSessionSlide {
                from: f32::from(lifted.x),
                to: f32::from(lifted.x),
                epoch: self.pinned_session_drag_generation << 32,
                started: std::time::Instant::now(),
            },
        });
        {
            let origin = self
                .sidebar_session_transfer
                .as_ref()
                .unwrap()
                .origin
                .clone();
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(
                            SIDEBAR_DRAG_SCROLL_FRAME_MS,
                        ))
                        .await;
                    let keep_running = this
                        .update(cx, |shell, cx| {
                            let Some(transfer) = shell.sidebar_session_transfer.as_ref() else {
                                return false;
                            };
                            if !cx.has_active_drag()
                                || !std::rc::Rc::ptr_eq(&origin, &transfer.origin)
                            {
                                return false;
                            }
                            // Layout also animates while the pointer is stationary.
                            cx.notify();
                            // Pinned drags already have their own edge-scroll loop.
                            if transfer
                                .payload
                                .visible_ids
                                .contains(&transfer.payload.chat_id)
                            {
                                return true;
                            }
                            let Some(viewport) = transfer.viewport else {
                                return true;
                            };
                            if !viewport.contains(&transfer.pointer) {
                                return true;
                            }
                            let delta = pinned_drag_scroll_delta(
                                f32::from(transfer.pointer.y),
                                f32::from(viewport.top()),
                                f32::from(viewport.bottom()),
                            );
                            let offset = shell.sidebar_scroll.offset();
                            let scroll_top = -f32::from(offset.y);
                            let max_scroll = f32::from(shell.sidebar_scroll.max_offset().y);
                            let next = (scroll_top + delta).clamp(0.0, max_scroll);
                            if next != scroll_top {
                                shell
                                    .sidebar_scroll
                                    .set_offset(gpui::point(offset.x, px(-next)));
                                cx.notify();
                            }
                            true
                        })
                        .unwrap_or(false);
                    if !keep_running {
                        break;
                    }
                }
            })
            .detach();
        }
        cx.notify();
    }

    pub(super) fn sidebar_session_transfer_is_valid(
        &self,
        payload: &SidebarSessionDrag,
        cx: &App,
    ) -> bool {
        if payload.filter != self.settings.space_filter
            || self.active_sidebar_pin_profile_key(cx).as_deref() != Some(&payload.profile_key)
        {
            return false;
        }
        let state = self.state.read(cx);
        let visible: HashSet<String> = state
            .sidebar_chats(Utc::now(), payload.filter.as_deref())
            .into_iter()
            .map(|(_, chat)| chat.id.clone())
            .collect();
        if !visible.contains(&payload.chat_id) {
            return false;
        }
        let pins = self.sidebar_pins_for_profile(&payload.profile_key, cx);
        let current: Vec<_> = pins.into_iter().filter(|id| visible.contains(id)).collect();
        current == *payload.visible_ids
    }

    pub(super) fn cancel_sidebar_session_transfer(&mut self, cx: &mut Context<Self>) {
        self.chat_status_hover = None;
        self.sidebar_drag_pending = None;
        self.cancel_pinned_session_drag(cx);
        if let Some(mut transfer) = self.sidebar_session_transfer.take() {
            transfer.preview = None;
            if !self.reduced_motion && self.sidebar_session_transfer_is_valid(&transfer.payload, cx)
            {
                self.sidebar_session_return = Some(SidebarSessionReturn {
                    transfer,
                    epoch: self.pinned_session_drag_generation,
                    started: std::time::Instant::now(),
                });
                let epoch = self.pinned_session_drag_generation;
                cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor()
                            .timer(std::time::Duration::from_millis(
                                SIDEBAR_DRAG_SCROLL_FRAME_MS,
                            ))
                            .await;
                        let keep_running = this
                            .update(cx, |shell, cx| {
                                let Some(returning) = shell.sidebar_session_return.as_ref() else {
                                    return false;
                                };
                                if returning.epoch != epoch {
                                    return false;
                                }
                                if returning.started.elapsed() >= TAB_SLIDE.total()
                                    && returning.transfer.slide.started.elapsed()
                                        >= TAB_SLIDE.total()
                                    && returning.transfer.source_collapse.started.elapsed()
                                        >= TAB_SLIDE.total()
                                    && returning
                                        .transfer
                                        .section_gaps
                                        .values()
                                        .all(|gap| gap.started.elapsed() >= TAB_SLIDE.total())
                                {
                                    shell.sidebar_session_return = None;
                                    cx.notify();
                                    return false;
                                }
                                cx.notify();
                                true
                            })
                            .unwrap_or(false);
                        if !keep_running {
                            break;
                        }
                    }
                })
                .detach();
                self.pinned_session_drag_generation =
                    self.pinned_session_drag_generation.wrapping_add(1);
            }
            cx.notify();
        }
    }

    pub(super) fn render_moving_sidebar_session(
        &mut self,
        row: AnyElement,
        height: f32,
        theme: &Theme,
    ) -> AnyElement {
        // Window coordinates: the row is drawn deferred and anchored, above
        // everything and outside the sidebar's clip, so it can be carried out
        // of the sidebar (onto a composer, to mention it). Elements live for
        // one frame, so it is built here, never stashed for another view.
        let list = self.sidebar_scroll.bounds();
        let width = (f32::from(list.size.width) - 2.0 * Theme::SPACE_SM).max(0.0);
        let returning = self.sidebar_session_transfer.is_none();
        let transfer = if let Some(transfer) = self.sidebar_session_transfer.as_mut() {
            transfer
        } else {
            &mut self.sidebar_session_return.as_mut().unwrap().transfer
        };
        let origin = transfer.origin.get();
        let (target_x, target_y) = if returning {
            (f32::from(origin.x), f32::from(origin.y))
        } else {
            let lifted = transfer.pointer - transfer.cursor_offset;
            // Over the sidebar it keeps its column for reordering; anywhere
            // else it follows the pointer.
            let x = if transfer.pointer.x <= list.right() {
                origin.x
            } else {
                lifted.x
            };
            (f32::from(x), f32::from(lifted.y))
        };
        for (slide, target) in [
            (&mut transfer.slide, target_y),
            (&mut transfer.slide_x, target_x),
        ] {
            if returning {
                slide.retarget(target);
            } else {
                slide.from = target;
                slide.to = target;
                slide.started = std::time::Instant::now();
            }
        }
        let (from, to) = (transfer.slide.from, transfer.slide.to);
        let (from_x, to_x) = (transfer.slide_x.from, transfer.slide_x.to);
        let epoch = transfer.slide.epoch ^ transfer.slide_x.epoch.rotate_left(16);
        // Lifted, the row is frosted glass a level above the sidebar (the
        // queue's dragged row): what slides beneath reads as blurred, not
        // through its text. Returning to its slot it settles back unlifted.
        let row = if returning {
            row
        } else {
            lifted_card(8.0, row, theme).into_any_element()
        };
        let frame = div()
            .debug_selector(|| "sidebar-lifted-session".into())
            .relative()
            .w(px(width))
            .h(px(height))
            .rounded(px(8.0))
            .child(row);
        // Anchored at the destination; a slide home eases its offset to zero.
        let frame = if self.reduced_motion {
            frame.into_any_element()
        } else {
            frame
                .with_animation(
                    ("sidebar-session-slide", epoch),
                    TAB_SLIDE.animation(),
                    move |el, t| {
                        el.left(px(motion::lerp(from_x - to_x, 0.0, t)))
                            .top(px(motion::lerp(from - to, 0.0, t)))
                    },
                )
                .into_any_element()
        };
        gpui::deferred(
            gpui::anchored()
                .position(gpui::point(px(to_x), px(to)))
                .child(frame),
        )
        .with_priority(1)
        .into_any_element()
    }

    pub(super) fn finish_sidebar_session_transfer(
        &mut self,
        payload: &SidebarSessionDrag,
        target: SidebarSessionDrop,
        cx: &mut Context<Self>,
    ) {
        self.chat_status_hover = None;
        self.sidebar_drag_pending = None;
        let matches_drag = self.sidebar_session_transfer.as_ref().is_some_and(|drag| {
            drag.payload.chat_id == payload.chat_id
                && drag.payload.profile_key == payload.profile_key
                && drag.payload.filter == payload.filter
                && drag.payload.visible_ids == payload.visible_ids
        });
        if !matches_drag || !self.sidebar_session_transfer_is_valid(payload, cx) {
            self.cancel_sidebar_session_transfer(cx);
            return;
        }
        let saved = self.active_sidebar_pins(cx);
        let next = sidebar_session_drop_pins(
            &saved,
            &payload.visible_ids,
            &payload.chat_id,
            target.clone(),
        );
        if saved == next {
            // A no-op drop still animates home; ordinary groups retain recency order.
            self.cancel_sidebar_session_transfer(cx);
            return;
        }
        // Validate and accept before ending the preview. Rejected drops use
        // the same animated return path as dropping outside a destination.
        let change = if let Some(index) = next.iter().position(|id| id == &payload.chat_id) {
            let after = index.checked_sub(1).and_then(|i| next.get(i)).cloned();
            let before = next.get(index + 1).cloned();
            if saved.contains(&payload.chat_id) {
                commutator_proto::SidebarPinChange::Move {
                    session_id: payload.chat_id.clone(),
                    after,
                    before,
                }
            } else {
                commutator_proto::SidebarPinChange::Pin {
                    session_id: payload.chat_id.clone(),
                    after,
                    before,
                }
            }
        } else {
            commutator_proto::SidebarPinChange::Unpin {
                session_id: payload.chat_id.clone(),
            }
        };
        if !self.apply_sidebar_pin_change(payload.profile_key.clone(), change, cx) {
            self.cancel_sidebar_session_transfer(cx);
            return;
        }
        self.sidebar_session_transfer = None;
        self.cancel_pinned_session_drag(cx);
        if matches!(target, SidebarSessionDrop::Pinned(_)) {
            self.pinned_open = true;
        } else {
            self.sessions_open = true;
        }
        // Membership changes preserve each group's live activity sort.
        // Drag previews already animated this move. Establish a fresh layout
        // baseline so the automatic resort glide does not replay it on release.
        self.sidebar_prev_order.clear();
        self.sidebar_resort.clear();
        self.sidebar_new_keys.clear();
        cx.notify();
    }

    pub(super) fn update_pinned_session_drag(
        &mut self,
        payload: &SidebarSessionDrag,
        over: usize,
        cx: &mut Context<Self>,
    ) {
        if !self.pinned_open
            || self.active_sidebar_pin_profile_key(cx).as_deref() != Some(&payload.profile_key)
        {
            self.cancel_pinned_session_drag(cx);
            return;
        }
        let Some(from) = payload
            .visible_ids
            .iter()
            .position(|id| id == &payload.chat_id)
        else {
            self.cancel_pinned_session_drag(cx);
            return;
        };
        if over >= payload.visible_ids.len() {
            self.cancel_pinned_session_drag(cx);
            return;
        }
        match &mut self.pinned_session_drag {
            Some(drag)
                if drag.chat_id == payload.chat_id
                    && drag.filter == payload.filter
                    && drag.profile_key == payload.profile_key
                    && drag.visible_ids.as_ref() == payload.visible_ids.as_ref()
                    && drag.over != over =>
            {
                drag.prev_over = drag.over;
                drag.over = over;
                drag.epoch = drag.epoch.wrapping_add(1);
                cx.notify();
            }
            Some(drag)
                if drag.chat_id == payload.chat_id
                    && drag.filter == payload.filter
                    && drag.profile_key == payload.profile_key
                    && drag.visible_ids.as_ref() == payload.visible_ids.as_ref() => {}
            _ => {
                self.pinned_session_drag_generation =
                    self.pinned_session_drag_generation.wrapping_add(1);
                self.pinned_session_drag = Some(PinnedSessionDragState {
                    chat_id: payload.chat_id.clone(),
                    visible_ids: payload.visible_ids.clone(),
                    from,
                    over,
                    prev_over: from,
                    epoch: 0,
                    filter: payload.filter.clone(),
                    profile_key: payload.profile_key.clone(),
                    pointer_y: None,
                    viewport_top: 0.0,
                    viewport_bottom: 0.0,
                    generation: self.pinned_session_drag_generation,
                    autoscroll_active: false,
                });
                cx.notify();
            }
        }
    }

    pub(super) fn track_pinned_session_drag_pointer(
        &mut self,
        payload: SidebarSessionDrag,
        pointer_y: f32,
        viewport_top: f32,
        viewport_bottom: f32,
        cx: &mut Context<Self>,
    ) {
        if !payload.visible_ids.contains(&payload.chat_id) {
            return;
        }
        let scroll_top = -f32::from(self.sidebar_scroll.offset().y);
        let rel_y = pinned_session_pointer_y(pointer_y, viewport_top, scroll_top);
        let inside_pinned_section =
            row_drop_index(rel_y, &self.sidebar_pinned_heights, false).is_some();
        let Some(over) = row_drop_index(rel_y, &self.sidebar_pinned_heights, true) else {
            if let Some(drag) = self.pinned_session_drag.as_mut() {
                drag.pointer_y = None;
                drag.autoscroll_active = false;
            }
            return;
        };

        self.update_pinned_session_drag(&payload, over, cx);
        if !inside_pinned_section {
            if let Some(drag) = self.pinned_session_drag.as_mut() {
                drag.pointer_y = None;
                drag.autoscroll_active = false;
            }
            return;
        }
        let delta = pinned_drag_scroll_delta(pointer_y, viewport_top, viewport_bottom);
        let Some(drag) = self.pinned_session_drag.as_mut() else {
            return;
        };
        drag.pointer_y = Some(pointer_y);
        drag.viewport_top = viewport_top;
        drag.viewport_bottom = viewport_bottom;
        let should_start = delta != 0.0 && !drag.autoscroll_active;
        let generation = drag.generation;
        if should_start {
            drag.autoscroll_active = true;
            self.start_pinned_session_autoscroll(generation, cx);
        }
    }

    fn start_pinned_session_autoscroll(&mut self, generation: u64, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(
                        super::SIDEBAR_DRAG_SCROLL_FRAME_MS,
                    ))
                    .await;
                let keep_running = this
                    .update(cx, |shell, cx| {
                        shell.pinned_session_autoscroll_tick(generation, cx)
                    })
                    .unwrap_or(false);
                if !keep_running {
                    break;
                }
            }
        })
        .detach();
    }

    fn pinned_session_autoscroll_tick(&mut self, generation: u64, cx: &mut Context<Self>) -> bool {
        let Some(drag) = self.pinned_session_drag.as_ref() else {
            return false;
        };
        if drag.generation != generation || !cx.has_active_drag() {
            if let Some(drag) = self.pinned_session_drag.as_mut() {
                drag.autoscroll_active = false;
            }
            return false;
        }
        let Some(pointer_y) = drag.pointer_y else {
            if let Some(drag) = self.pinned_session_drag.as_mut() {
                drag.autoscroll_active = false;
            }
            return false;
        };
        let viewport_top = drag.viewport_top;
        let viewport_bottom = drag.viewport_bottom;
        let delta = pinned_drag_scroll_delta(pointer_y, viewport_top, viewport_bottom);
        let scroll_top = -f32::from(self.sidebar_scroll.offset().y);
        let max_scroll = f32::from(self.sidebar_scroll.max_offset().y);
        let Some(next_scroll) = pinned_drag_scroll_step(
            true,
            generation,
            drag.generation,
            scroll_top,
            max_scroll,
            delta,
        ) else {
            if let Some(drag) = self.pinned_session_drag.as_mut() {
                drag.autoscroll_active = false;
            }
            return false;
        };

        let rel_y = pinned_session_pointer_y(pointer_y, viewport_top, next_scroll);
        let Some(over) = row_drop_index(rel_y, &self.sidebar_pinned_heights, false) else {
            if let Some(drag) = self.pinned_session_drag.as_mut() {
                drag.autoscroll_active = false;
            }
            return false;
        };

        let offset = self.sidebar_scroll.offset();
        self.sidebar_scroll
            .set_offset(gpui::point(offset.x, px(-next_scroll)));
        if let Some(drag) = self.pinned_session_drag.as_mut()
            && drag.over != over
        {
            drag.prev_over = drag.over;
            drag.over = over;
            drag.epoch = drag.epoch.wrapping_add(1);
        }
        cx.notify();
        true
    }

    pub(super) fn pinned_session_drag_is_valid(&self, cx: &App) -> bool {
        let Some(drag) = self.pinned_session_drag.as_ref() else {
            return true;
        };
        if !self.pinned_open
            || drag.filter != self.settings.space_filter
            || self.active_sidebar_pin_profile_key(cx).as_deref() != Some(&drag.profile_key)
        {
            return false;
        }
        let current_pins = self.sidebar_pins_for_profile(&drag.profile_key, cx);
        let state = self.state.read(cx);
        let in_filter = state.project_filter(drag.filter.as_deref());
        let visible_ids: HashSet<String> = state
            .overview_chats(Utc::now())
            .into_iter()
            .filter(|(_, chat)| in_filter(chat))
            .map(|(_, chat)| chat.id.clone())
            .collect();
        let current_ids = current_pins
            .iter()
            .filter(|id| visible_ids.contains(id.as_str()))
            .cloned()
            .collect::<Vec<_>>();
        pinned_drag_snapshot_is_valid(&drag.chat_id, drag.visible_ids.as_ref(), &current_ids)
    }

    pub(super) fn cancel_pinned_session_drag(&mut self, cx: &mut Context<Self>) {
        if self.pinned_session_drag.take().is_some() {
            self.pinned_session_drag_generation =
                self.pinned_session_drag_generation.wrapping_add(1);
            cx.notify();
        }
    }

    /// The filter's scrollable rows: "All projects", then projects matching
    /// the search (ranked — `popover::filter_indices`) — one row per
    /// repository across devices, carrying its local-first checkout's id. "All"
    /// only shows on an empty query (searching means hunting a project). The
    /// "New project" action is not a row here — the card renders it as a
    /// pinned footer.
    fn spaces_menu_rows(&self, cx: &App) -> Vec<SpacesMenuRow> {
        let query = self
            .spaces_menu
            .get()
            .map(|menu| menu.search.read(cx).text().to_string())
            .unwrap_or_default();
        let state = self.state.read(cx);
        let in_scope = state.in_scope(&state.project_scope);
        let mut projects = state.projects();
        projects.retain(|members| in_scope(Some(&members[0].id)));
        // The Projects sidebar's order; rows drag to change it.
        let order = &self.settings.space_order;
        projects.sort_by_cached_key(|members| {
            state.project_rank(order, &commutator_proto::view::project_key(members[0]))
        });
        let names: Vec<String> = projects
            .iter()
            .map(|members| state.representative_space(members[0]).display_name().to_string())
            .collect();
        let mut rows: Vec<SpacesMenuRow> = Vec::new();
        let no_project = in_scope(None)
            && popover::filter_indices(&query, &["No project".to_string()]).len() == 1;
        if query.trim().is_empty() {
            rows.push(SpacesMenuRow::All);
        } else if no_project {
            rows.push(SpacesMenuRow::NoProject);
        }
        let first_project = rows.len();
        rows.extend(
            popover::filter_indices(&query, &names)
                .into_iter()
                .map(|ix| SpacesMenuRow::Space(projects[ix][0].id.clone())),
        );
        // Unsearched, No project sorts with the projects: where it was
        // dragged to, else first under All.
        if query.trim().is_empty() && no_project {
            let at = order
                .iter()
                .position(|key| key == crate::state::NO_PROJECT_FILTER)
                .map_or(0, |at| {
                    projects
                        .iter()
                        .filter(|members| {
                            let key = commutator_proto::view::project_key(members[0]);
                            order.iter().position(|k| *k == key).is_some_and(|p| p < at)
                        })
                        .count()
                });
            rows.insert(first_project + at, SpacesMenuRow::NoProject);
        }
        rows
    }

    /// The repository the sidebar filter names, if any — any checkout's row
    /// selects (and reads as) the whole project.
    fn space_filter_key(&self, cx: &App) -> Option<String> {
        let state = self.state.read(cx);
        let id = self.settings.space_filter.as_deref()?;
        Some(
            state
                .space_row(id)
                .map_or_else(|| id.to_owned(), commutator_proto::view::project_key),
        )
    }

    /// The project key of a menu row's space id.
    fn space_row_key(&self, id: &str, cx: &App) -> String {
        self.state
            .read(cx)
            .space_row(id)
            .map_or_else(|| id.to_owned(), commutator_proto::view::project_key)
    }

    fn open_spaces_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_sidebar_view_menu(cx);
        // "PaletteSearch" context: ↑↓/⏎ stay unbound in the input and bubble
        // to the card's key handler.
        let search =
            cx.new(|cx| ComposerInput::with_context("Search projects…", "PaletteSearch", cx));
        let search_events = cx.subscribe(&search, |this: &mut Shell, _, event, cx| {
            if matches!(event, ComposerInputEvent::Edited) {
                if let Some(menu) = this.spaces_menu.open_mut() {
                    menu.active = 0;
                }
                cx.notify();
            }
        });
        // The highlight starts ON the current filter row.
        let current = self.space_filter_key(cx);
        let handle = search.read(cx).focus_handle(cx);
        self.spaces_menu.open(SpacesMenu {
            search,
            active: 0,
            focus: cx.focus_handle(),
            list_scroll: gpui::ScrollHandle::new(),
            _search_events: search_events,
        });
        // Fresh handle at the top — don't let the stale rail baseline read
        // the reopen as scrolling.
        self.spaces_menu_bar.clear_scroll_baseline();
        let rows = self.spaces_menu_rows(cx);
        let start = match &current {
            None => 0,
            Some(key) if key == crate::state::NO_PROJECT_FILTER => rows
                .iter()
                .position(|row| *row == SpacesMenuRow::NoProject)
                .unwrap_or(0),
            Some(key) => rows
                .iter()
                .position(|row| matches!(row, SpacesMenuRow::Space(s) if self.space_row_key(s, cx) == *key))
                .unwrap_or(0),
        };
        if let Some(menu) = self.spaces_menu.open_mut() {
            menu.active = start;
        }
        // Focusable before first paint (the add-space palette's proven order).
        window.focus(&handle, cx);
        cx.notify();
    }

    /// The filter's rows moved as a drag has them, as the Projects sidebar
    /// moves its projects ([`super::project_reorder`]): the lifted row follows
    /// the pointer within the project rows, a placeholder holds its slot and
    /// the others spring around it. A drop writes `space_order`, which the
    /// Projects sidebar and the composer's project picker sort by too.
    fn reorder_spaces_menu_rows(
        &mut self,
        rows: Vec<(Option<String>, AnyElement)>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let blocks: Vec<(String, f32)> = rows
            .iter()
            .filter_map(|(key, _)| key.clone().map(|key| (key, popover::PICKER_ROW_HEIGHT)))
            .collect();
        let now = self.render_time.unwrap_or_else(std::time::Instant::now);
        let over = if self.reduced_motion {
            std::time::Duration::ZERO
        } else {
            super::project_reorder::SLIDE
        };
        let frame = self.spaces_menu_reorder.borrow_mut().layout(
            &blocks,
            2.0,
            cx.has_active_drag(),
            now,
            over,
        );
        if frame.moving {
            self.motion_active.set(true);
            self.sidebar_moving.set(true);
        }
        if let Some(order) = frame.dropped.and_then(|dropped| dropped.order) {
            self.settings.space_order = reordered_space_order(order, &self.settings.space_order);
            self.schedule_save(cx);
            self.motion_active.set(true);
            cx.notify();
        }
        let width = self.spaces_menu_reorder.borrow().width;
        let mut block = 0;
        rows.into_iter()
            .map(|(key, element)| {
                if key.is_none() {
                    return element;
                }
                let ix = block;
                block += 1;
                match frame.lifted {
                    // The row itself at the pointer, over the menu: lifted
                    // on the card's glass (blurred, so nothing shows through)
                    // with a shadow. A placeholder rides to the slot it lands
                    // in.
                    Some((lifted, at)) if lifted == ix => div()
                        .relative()
                        .top(px(frame.offsets[ix]))
                        .h(px(popover::PICKER_ROW_HEIGHT))
                        .flex_none()
                        .rounded(px(popover::MENU_ITEM_RADIUS))
                        .border_1()
                        .border_color(theme.border)
                        .bg(crate::theme::wash(0.04))
                        .child(
                            gpui::deferred(
                                gpui::anchored().position(at).child(crate::frost::frosted(
                                    popover::MENU_ITEM_RADIUS,
                                    20.0,
                                    div()
                                        .w(px(width))
                                        .rounded(px(popover::MENU_ITEM_RADIUS))
                                        .bg(popover::surface_bg(theme))
                                        .shadow_lg()
                                        .child(element),
                                )),
                            )
                            .with_priority(2),
                        )
                        .into_any_element(),
                    _ => match frame.offsets[ix] {
                        0.0 => element,
                        offset => div()
                            .relative()
                            .top(px(offset))
                            .child(element)
                            .into_any_element(),
                    },
                }
            })
            .collect()
    }

    fn activate_spaces_menu_row(&mut self, row: SpacesMenuRow, cx: &mut Context<Self>) {
        match row {
            SpacesMenuRow::All => self.set_space_filter(None, cx),
            SpacesMenuRow::Space(id) => self.set_space_filter(Some(id), cx),
            SpacesMenuRow::NoProject => {
                self.set_space_filter(Some(crate::state::NO_PROJECT_FILTER.to_owned()), cx)
            }
            SpacesMenuRow::AddSpace => {
                self.close_spaces_menu(cx);
                self.open_add_space(cx);
            }
        }
    }

    /// Dropdown keys (bubbling from the focused search input): ↑↓ navigate,
    /// ⏎ activates the highlighted row, esc closes.
    fn spaces_menu_key(&mut self, event: &gpui::KeyDownEvent, cx: &mut Context<Self>) {
        // The card stays mounted (and focused) through the exit animation —
        // keys must not drive a dying menu.
        if !self.spaces_menu.is_open() {
            return;
        }
        let key = popover::classify_key(
            event.keystroke.key.as_str(),
            event.keystroke.modifiers.platform,
            event.keystroke.modifiers.control,
        );
        match key {
            popover::MenuKey::Escape => {
                self.close_spaces_menu(cx);
                cx.stop_propagation();
            }
            popover::MenuKey::Up | popover::MenuKey::Down => {
                let rows = self.spaces_menu_rows(cx);
                // +1: the pinned footer stays in the nav order, exactly as
                // when it was the list's last row.
                let count = rows.len() + 1;
                let delta = if key == popover::MenuKey::Up { -1 } else { 1 };
                if let Some(menu) = self.spaces_menu.open_mut() {
                    menu.active = popover::menu_step(Some(menu.active), count, delta).unwrap_or(0);
                    // The footer renders below the scroller — only in-list
                    // rows can be scrolled to (the footer index would leave
                    // a request pending against a row that never exists).
                    if menu.active < rows.len() {
                        popover::reveal(
                            &menu.list_scroll,
                            menu.active..=menu.active,
                            popover::MENU_FADE,
                        );
                    }
                    cx.notify();
                }
            }
            popover::MenuKey::Enter | popover::MenuKey::ModEnter => {
                let active = self.spaces_menu.get().map(|m| m.active).unwrap_or(0);
                let rows = self.spaces_menu_rows(cx);
                // One past the scrollable rows is the pinned footer.
                let row = if active < rows.len() {
                    rows[active].clone()
                } else {
                    SpacesMenuRow::AddSpace
                };
                self.activate_spaces_menu_row(row, cx);
            }
            popover::MenuKey::Backspace | popover::MenuKey::Other => {}
        }
    }

    pub(super) fn close_sidebar_view_menu(&mut self, cx: &mut Context<Self>) {
        if let Some(menu) = self.sidebar_view_menu.open_mut() {
            menu.hover_intent.reset();
        }
        if self.sidebar_view_menu.begin_close() {
            popover::reap_popup(cx, |shell: &mut Self| &mut shell.sidebar_view_menu);
            cx.notify();
        }
    }

    fn open_sidebar_view_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_spaces_menu(cx);
        let focus = cx.focus_handle();
        self.sidebar_view_menu.open(SidebarViewMenu {
            submenu: None,
            submenu_active: None,
            submenu_bounds: None,
            submenu_on_left: false,
            hover_intent: popover::HoverIntent::default(),
            active: None,
            focus: focus.clone(),
        });
        window.focus(&focus, cx);
        cx.notify();
    }

    fn activate_sidebar_view_row(&mut self, row: SidebarViewRow, cx: &mut Context<Self>) {
        if let Some(menu) = self.sidebar_view_menu.open_mut() {
            menu.hover_intent.cancel();
        }
        self.cancel_sidebar_session_transfer(cx);
        self.cancel_pinned_session_drag(cx);
        // From the Projects sidebar, a pick sets the grouping outright: its
        // checks were not showing, so there is nothing to toggle.
        let was_chats = self.settings.sidebar_view == SidebarView::Chats;
        let organize = |device: bool, current: SidebarOrganization| match (was_chats, device) {
            (true, _) => toggle_organization(current, device),
            (false, true) => SidebarOrganization::ByDevice,
            (false, false) => SidebarOrganization::ByProject,
        };
        if matches!(
            row,
            SidebarViewRow::ByProject | SidebarViewRow::ByDevice | SidebarViewRow::InOneList
        ) {
            self.settings.sidebar_view = SidebarView::Chats;
        }
        match row {
            SidebarViewRow::ByProject => {
                self.settings.sidebar_organization =
                    organize(false, self.settings.sidebar_organization)
            }
            SidebarViewRow::ChatsView => self.settings.sidebar_view = SidebarView::Chats,
            SidebarViewRow::ProjectsView => {
                self.settings.sidebar_view = SidebarView::Projects;
                // Every project shows there: no filter narrows it.
                self.set_space_filter(None, cx);
            }
            SidebarViewRow::ShowProjectLabel => {
                self.settings.sidebar_show_project_label = !self.settings.sidebar_show_project_label
            }
            SidebarViewRow::Compact => {
                self.settings.sidebar_compact = !self.settings.sidebar_compact
            }
            SidebarViewRow::ShowDevices => {
                self.settings.sidebar_show_devices = !self.settings.sidebar_show_devices
            }
            SidebarViewRow::ShowProjectIcon => {
                self.settings.sidebar_show_project_icon = !self.settings.sidebar_show_project_icon
            }
            SidebarViewRow::ByDevice => {
                self.settings.sidebar_organization =
                    organize(true, self.settings.sidebar_organization)
            }
            SidebarViewRow::InOneList => {
                self.settings.sidebar_organization = SidebarOrganization::InOneList
            }
            SidebarViewRow::LastUpdated => self.settings.sidebar_sort = SidebarSort::LastUpdated,
            SidebarViewRow::Created => self.settings.sidebar_sort = SidebarSort::Created,
            SidebarViewRow::ShowBranch => {
                self.settings.sidebar_show_branch = !self.settings.sidebar_show_branch
            }
            SidebarViewRow::ShowPullRequest => {
                self.settings.sidebar_show_pull_request = !self.settings.sidebar_show_pull_request;
                let visible = self.settings.sidebar_show_pull_request;
                self.state.update(cx, |state, cx| {
                    state.set_change_requests_visible(visible, cx)
                });
            }
            SidebarViewRow::ShowHarness => {
                self.settings.sidebar_show_harness = !self.settings.sidebar_show_harness
            }
            SidebarViewRow::ShowAsleep => {
                self.settings.sidebar_show_asleep = !self.settings.sidebar_show_asleep
            }
            SidebarViewRow::ShowArchived => {
                self.settings.sidebar_show_archived = !self.settings.sidebar_show_archived
            }
            SidebarViewRow::ShowProjectFilter => {
                self.settings.sidebar_show_project_filter =
                    !self.settings.sidebar_show_project_filter;
                // A hidden filter must not keep narrowing the list unseen.
                if !self.settings.sidebar_show_project_filter {
                    self.set_space_filter(None, cx);
                }
            }
        }
        self.schedule_save(cx);
        if row.closes_submenu() {
            if let Some(menu) = self.sidebar_view_menu.open_mut() {
                menu.submenu = None;
                menu.submenu_active = None;
                menu.submenu_bounds = None;
                menu.hover_intent.cancel();
            }
        }
        cx.notify();
    }

    fn open_sidebar_view_submenu(&mut self, group: usize, keyboard: bool, cx: &mut Context<Self>) {
        if let Some(menu) = self.sidebar_view_menu.open_mut() {
            menu.hover_intent.reset();
            menu.active = Some(group);
            menu.submenu = (group < SIDEBAR_VIEW_GROUPS.len()).then_some(group);
            menu.submenu_active = keyboard.then_some(0);
            menu.submenu_bounds = None;
            cx.notify();
        }
    }

    fn hover_sidebar_view_group(
        &mut self,
        group: usize,
        pointer: gpui::Point<gpui::Pixels>,
        moved: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(menu) = self.sidebar_view_menu.open_mut() else {
            return;
        };
        let action = if moved {
            menu.hover_intent.moved(
                menu.submenu.as_ref(),
                &group,
                pointer,
                menu.submenu_bounds,
                menu.submenu_on_left,
            )
        } else {
            menu.hover_intent.enter(
                menu.submenu.as_ref(),
                &group,
                pointer,
                menu.submenu_bounds,
                menu.submenu_on_left,
            )
        };
        match action {
            popover::HoverAction::None => {}
            popover::HoverAction::Open => {
                self.open_sidebar_view_submenu(group, false, cx);
                if let Some(menu) = self.sidebar_view_menu.open_mut() {
                    menu.hover_intent.record_origin(pointer);
                }
            }
            popover::HoverAction::Defer => {
                let source = menu.submenu;
                menu.hover_intent.defer(cx, move |this, cx| {
                    if this.sidebar_view_menu.open_mut().is_some_and(|menu| {
                        menu.submenu == source && menu.hover_intent.pending() == Some(&group)
                    }) {
                        this.open_sidebar_view_submenu(group, false, cx);
                        if let Some(menu) = this.sidebar_view_menu.open_mut() {
                            menu.hover_intent.record_origin(pointer);
                        }
                    }
                });
            }
        }
    }

    fn sidebar_view_menu_key(&mut self, event: &gpui::KeyDownEvent, cx: &mut Context<Self>) {
        let Some(menu) = self.sidebar_view_menu.open_mut() else {
            return;
        };
        menu.hover_intent.cancel();
        let key = match popover::classify_key(
            event.keystroke.key.as_str(),
            event.keystroke.modifiers.platform,
            event.keystroke.modifiers.control,
        ) {
            popover::MenuKey::Up => "up",
            popover::MenuKey::Down => "down",
            _ => event.keystroke.key.as_str(),
        };
        match key {
            "escape" | "left" => {
                if menu.submenu.take().is_some() {
                    menu.submenu_active = None;
                    menu.submenu_bounds = None;
                    cx.notify();
                } else if key == "escape" {
                    self.close_sidebar_view_menu(cx);
                }
            }
            "up" | "down" => {
                let delta = if key == "up" { -1 } else { 1 };
                if let Some(group) = menu.submenu {
                    menu.submenu_active = popover::menu_step(
                        menu.submenu_active,
                        SIDEBAR_VIEW_GROUPS[group].1.len(),
                        delta,
                    );
                } else {
                    let items = sidebar_view_menu_items(self.settings.sidebar_view);
                    let at = menu
                        .active
                        .and_then(|active| items.iter().position(|item| *item == active));
                    menu.active =
                        popover::menu_step(at, items.len(), delta).map(|ix| items[ix]);
                }
                cx.notify();
            }
            "right" | "enter" | "space" => {
                if let Some(group) = menu.submenu {
                    if key == "enter" {
                        if let Some(choice) = menu.submenu_active {
                            let row = SIDEBAR_VIEW_ROWS[sidebar_view_row_at(
                                SIDEBAR_VIEW_GROUPS[group].1.start + choice,
                                self.settings.sidebar_organization,
                            )];
                            self.activate_sidebar_view_row(row, cx);
                        }
                    }
                } else {
                    let group = menu.active.unwrap_or(0);
                    if group == SIDEBAR_VIEW_WORKSPACE {
                        if key != "right" {
                            self.close_sidebar_view_menu(cx);
                            self.open_workspace_dialog(None, None, cx);
                        }
                    } else if group == SIDEBAR_VIEW_COMPACT || group == SIDEBAR_VIEW_DEVICES {
                        if key != "right" && !event.is_held {
                            self.activate_sidebar_view_row(
                                if group == SIDEBAR_VIEW_COMPACT {
                                    SidebarViewRow::Compact
                                } else {
                                    SidebarViewRow::ShowDevices
                                },
                                cx,
                            );
                        }
                    } else if key != "space" {
                        self.open_sidebar_view_submenu(group, true, cx);
                    }
                }
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    fn render_sidebar_view_menu(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let theme = &theme.for_popup();
        let Some(menu_state) = self.sidebar_view_menu.get() else {
            return div().into_any_element();
        };
        let active = menu_state.active;
        let submenu = menu_state.submenu;
        let submenu_active = menu_state.submenu_active;
        let on_left = menu_state.submenu_on_left;
        let focus = menu_state.focus.clone();
        let organization = self.settings.sidebar_organization;
        let sort = self.settings.sidebar_sort;
        let show_harness = self.settings.sidebar_show_harness;
        let show_branch = self.settings.sidebar_show_branch;
        let show_pr = self.settings.sidebar_show_pull_request;

        let view = self.settings.sidebar_view;
        let labels = [
            "Chats",
            "Projects",
            "By device",
            "By project",
            "None",
            "Last updated",
            "Created",
            "Branch",
            "Pull request",
            "Harness",
            "Project icon",
            "Location",
            "Project filter",
            "Asleep",
            "Archived",
        ];
        let icons = [
            icons::LIST,
            icons::WORKTREE,
            icons::LAPTOP,
            icons::FOLDER,
            icons::LIST,
            icons::CLOCK_CIRCLE,
            icons::CALENDAR,
            icons::GIT_BRANCH,
            icons::PULL_REQUEST,
            icons::BOT,
            icons::PROJECT_DEFAULT,
            // Location names the host: the remote glyph sidebar rows wear.
            icons::REMOTE_SERVER,
            icons::FOLDER,
            icons::MOON,
            icons::ARCHIVE_MINIMALISTIC,
        ];
        let chats_view = view == SidebarView::Chats;
        let selected = [
            chats_view,
            view == SidebarView::Projects,
            chats_view && organized_by_device(organization),
            chats_view && organized_by_project(organization),
            chats_view && organization == SidebarOrganization::InOneList,
            sort == SidebarSort::LastUpdated,
            sort == SidebarSort::Created,
            show_branch,
            show_pr,
            show_harness,
            self.settings.sidebar_show_project_icon,
            self.settings.sidebar_show_project_label,
            self.settings.sidebar_show_project_filter,
            self.settings.sidebar_show_asleep,
            self.settings.sidebar_show_archived,
        ];
        let values = [
            labels[selected[..2].iter().position(|v| *v).unwrap_or(0)].to_string(),
            // Organize applies to the Chats sidebar only.
            match organization {
                _ if !chats_view => "—",
                SidebarOrganization::ProjectThenDevice => "Project, device",
                SidebarOrganization::DeviceThenProject => "Device, project",
                _ => selected[2..5]
                    .iter()
                    .position(|v| *v)
                    .map_or("—", |ix| labels[2 + ix]),
            }
            .to_string(),
            labels[5 + selected[5..7].iter().position(|v| *v).unwrap_or(0)].to_string(),
        ];
        let mut groups: Vec<AnyElement> = Vec::new();
        let items = sidebar_view_menu_items(view);
        for (group, (label, range)) in SIDEBAR_VIEW_GROUPS.iter().enumerate() {
            if !items.contains(&group) {
                continue;
            }
            if group >= 3 {
                groups.push(popover::menu_separator().into_any_element());
            }
            let open = submenu == Some(group);
            let entity = cx.entity().downgrade();
            let exit_entity = cx.entity().downgrade();
            let mut trigger = popover::menu_row_nav(
                theme,
                open,
                active == Some(group),
                format!("sidebar-view-group-{group}"),
            )
            .id(("sidebar-view-group", group))
            .relative()
            .h(px(30.0))
            .py(px(0.0))
            .on_click(cx.listener(move |this, _, _, cx| {
                // Match model settings: hover opens; clicking dismisses, including
                // a sibling crossed during hover grace, without delayed reopening.
                if let Some(menu) = this.sidebar_view_menu.open_mut() {
                    menu.active = Some(group);
                    menu.submenu = None;
                    menu.submenu_active = None;
                    menu.submenu_bounds = None;
                    menu.hover_intent.reset();
                }
                cx.notify();
                cx.stop_propagation();
            }))
            .child(div().flex_1().child(*label))
            .when(group < values.len(), |el| {
                el.child(
                    div()
                        .text_color(theme.text_muted)
                        .child(values[group].clone()),
                )
            })
            .child(
                icon(icons::ALT_ARROW_RIGHT)
                    .size(px(12.0))
                    .text_color(theme.text_muted),
            )
            .child(
                gpui::canvas(
                    move |bounds, window, cx| {
                        let left = bounds.right() + px(244.0) > window.viewport_size().width;
                        let _ = entity.update(cx, |this, cx| {
                            if let Some(menu) = this.sidebar_view_menu.open_mut() {
                                if menu.submenu_on_left != left {
                                    menu.submenu_on_left = left;
                                    cx.notify();
                                }
                            }
                        });
                    },
                    move |trigger, _, window, _| {
                        if !open {
                            return;
                        }
                        window.on_mouse_event(move |event: &gpui::MouseMoveEvent, phase, _, cx| {
                            if phase != gpui::DispatchPhase::Bubble {
                                return;
                            }
                            let _ = exit_entity.update(cx, |this, cx| {
                                let Some(menu) = this.sidebar_view_menu.open_mut() else {
                                    return;
                                };
                                if menu.submenu != Some(group)
                                    || menu.hover_intent.contains_pointer(
                                        trigger,
                                        menu.submenu_bounds,
                                        event.position,
                                        menu.submenu_on_left,
                                    )
                                {
                                    return;
                                }
                                menu.hover_intent.reset();
                                menu.submenu = None;
                                menu.submenu_bounds = None;
                                menu.submenu_active = None;
                                menu.active = None;
                                cx.notify();
                            });
                        });
                    },
                )
                .absolute()
                .inset_0(),
            );
            if open {
                let mut choices = Vec::new();
                // Both levels checked: their rows wear a handle, and dragging
                // one over the other swaps which is outside.
                let nested = chats_view
                    && matches!(
                        organization,
                        SidebarOrganization::ProjectThenDevice
                            | SidebarOrganization::DeviceThenProject
                    );
                for (choice, slot) in range.clone().enumerate() {
                    let ix = sidebar_view_row_at(slot, organization);
                    let row = SIDEBAR_VIEW_ROWS[ix];
                    let level = (nested && (ix == 2 || ix == 3)).then_some(ix == 2);
                    choices.push(
                        popover::menu_row_nav(
                            theme,
                            selected[ix],
                            submenu_active == Some(choice),
                            format!("sidebar-view-row-{ix}"),
                        )
                        .id(("sidebar-view-row", ix))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.activate_sidebar_view_row(row, cx);
                            cx.stop_propagation();
                        }))
                        .when_some(level, |el, device| {
                            el.cursor_grab()
                                .on_drag(OrganizeDrag { device }, |drag, _, _, cx| {
                                    cx.stop_propagation();
                                    let drag = *drag;
                                    cx.new(|_| drag)
                                })
                                .on_drag_move::<OrganizeDrag>(cx.listener(
                                    move |this,
                                          event: &gpui::DragMoveEvent<OrganizeDrag>,
                                          _,
                                          cx| {
                                        if !event.bounds.contains(&event.event.position)
                                            || event.drag(cx).device == device
                                        {
                                            return;
                                        }
                                        this.settings.sidebar_organization =
                                            match this.settings.sidebar_organization {
                                                SidebarOrganization::ProjectThenDevice => {
                                                    SidebarOrganization::DeviceThenProject
                                                }
                                                _ => SidebarOrganization::ProjectThenDevice,
                                            };
                                        this.schedule_save(cx);
                                        cx.notify();
                                    },
                                ))
                        })
                        .child(
                            icon(if level.is_some() {
                                icons::DRAG_HANDLE
                            } else {
                                icons[ix]
                            })
                            .size(px(15.0))
                            .flex_none()
                            .text_color(theme.text_muted),
                        )
                        .child(div().flex_1().child(labels[ix]))
                        .child(div().w(px(14.0)).flex_none().when(selected[ix], |el| {
                            el.child(
                                icon(icons::CHECK)
                                    .size(px(14.0))
                                    .text_color(theme.text_muted),
                            )
                        })),
                    );
                }
                let entity = cx.entity().downgrade();
                let child = popover::popover_card(theme)
                    .w(px(232.0))
                    .relative()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(popover::menu_heading(theme, label))
                    .children(choices)
                    .child(
                        gpui::canvas(
                            move |bounds, _, cx| {
                                let _ = entity.update(cx, |this, _| {
                                    if let Some(menu) = this.sidebar_view_menu.open_mut() {
                                        menu.submenu_bounds = Some(bounds);
                                    }
                                });
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    );
                trigger = trigger.child(popover::nested_menu(
                    format!("sidebar-view-child-{group}"),
                    child.into_any_element(),
                    on_left,
                ));
            }
            groups.push(
                div()
                    .id(("sidebar-view-hover", group))
                    .on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
                        if *hovered {
                            this.hover_sidebar_view_group(
                                group,
                                window.mouse_position(),
                                false,
                                cx,
                            );
                        } else if let Some(menu) = this.sidebar_view_menu.open_mut() {
                            menu.hover_intent.leave(&group);
                        }
                    }))
                    .on_mouse_move(
                        cx.listener(move |this, event: &gpui::MouseMoveEvent, _, cx| {
                            this.hover_sidebar_view_group(group, event.position, true, cx);
                        }),
                    )
                    .child(trigger)
                    .into_any_element(),
            );
        }
        groups.push(popover::menu_separator().into_any_element());
        groups.push(
            div()
                .id("sidebar-view-compact-hover")
                .on_hover(cx.listener(|this, hovered: &bool, window, cx| {
                    if *hovered {
                        this.hover_sidebar_view_group(
                            SIDEBAR_VIEW_GROUPS.len(),
                            window.mouse_position(),
                            false,
                            cx,
                        );
                    } else if let Some(menu) = this.sidebar_view_menu.open_mut() {
                        menu.hover_intent.leave(&SIDEBAR_VIEW_GROUPS.len());
                    }
                }))
                .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| {
                    this.hover_sidebar_view_group(
                        SIDEBAR_VIEW_GROUPS.len(),
                        event.position,
                        true,
                        cx,
                    );
                }))
                .child(
                    popover::menu_row_nav(
                        theme,
                        false,
                        active == Some(SIDEBAR_VIEW_GROUPS.len()),
                        "sidebar-view-compact",
                    )
                    .id("sidebar-view-compact")
                    .h(px(30.0))
                    .py(px(0.0))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.open_sidebar_view_submenu(SIDEBAR_VIEW_GROUPS.len(), false, cx);
                        this.activate_sidebar_view_row(SidebarViewRow::Compact, cx);
                        cx.stop_propagation();
                    }))
                    .child(div().flex_1().child("Compact"))
                    .child(crate::settings::widgets::toggle_switch(
                        theme,
                        self.settings.sidebar_compact,
                        "sidebar-view-compact",
                    )),
                )
                .into_any_element(),
        );
        // The Projects sidebar's device level, on or off.
        if view == SidebarView::Projects {
            groups.push(
                div()
                    .id("sidebar-view-devices-hover")
                    .on_hover(cx.listener(|this, hovered: &bool, window, cx| {
                        if *hovered {
                            this.hover_sidebar_view_group(
                                SIDEBAR_VIEW_DEVICES,
                                window.mouse_position(),
                                false,
                                cx,
                            );
                        } else if let Some(menu) = this.sidebar_view_menu.open_mut() {
                            menu.hover_intent.leave(&SIDEBAR_VIEW_DEVICES);
                        }
                    }))
                    .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| {
                        this.hover_sidebar_view_group(SIDEBAR_VIEW_DEVICES, event.position, true, cx);
                    }))
                    .child(
                        popover::menu_row_nav(
                            theme,
                            false,
                            active == Some(SIDEBAR_VIEW_DEVICES),
                            "sidebar-view-devices",
                        )
                        .id("sidebar-view-devices")
                        .h(px(30.0))
                        .py(px(0.0))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.open_sidebar_view_submenu(SIDEBAR_VIEW_DEVICES, false, cx);
                            this.activate_sidebar_view_row(SidebarViewRow::ShowDevices, cx);
                            cx.stop_propagation();
                        }))
                        .child(div().flex_1().child("Devices"))
                        .child(crate::settings::widgets::toggle_switch(
                            theme,
                            self.settings.sidebar_show_devices,
                            "sidebar-view-devices",
                        )),
                    )
                    .into_any_element(),
            );
        }
        groups.push(popover::menu_separator().into_any_element());
        groups.push(
            popover::menu_row_nav(
                theme,
                false,
                active == Some(SIDEBAR_VIEW_WORKSPACE),
                "sidebar-view-workspace",
            )
            .id("sidebar-view-workspace")
            .h(px(30.0))
            .py(px(0.0))
            // Over it no submenu stays open, as over the toggles.
            .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| {
                this.hover_sidebar_view_group(SIDEBAR_VIEW_WORKSPACE, event.position, true, cx);
            }))
            .on_click(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.close_sidebar_view_menu(cx);
                this.open_workspace_dialog(None, None, cx);
            }))
            .child("New workspace…")
            .into_any_element(),
        );
        popover::popover_card(theme)
            // Fixed at the minimum sidebar's content width; the menu must
            // not swell with a dragged-out sidebar (user request).
            .w(px(crate::settings::SIDEBAR_MIN - 2.0 * Theme::SPACE_SM))
            .track_focus(&focus)
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                this.sidebar_view_menu_key(event, cx)
            }))
            .on_mouse_down_out(cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                if !this
                    .sidebar_view_menu
                    .get()
                    .and_then(|m| m.submenu_bounds)
                    .is_some_and(|bounds| bounds.contains(&event.position))
                {
                    this.close_sidebar_view_menu(cx);
                }
            }))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .children(groups)
            .into_any_element()
    }

    /// The sidebar's space-filter row: current filter ("All projects" or the
    /// space's name), the dropdown floating beneath while open.
    /// Sits OUTSIDE the sidebar's scroll region so the float never clips.
    pub(super) fn render_spaces_filter(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // Hidden from View → Show, and always in the Projects sidebar (it
        // lists every project): keep the row's top breathing room only.
        if self.settings.sidebar_view == SidebarView::Projects
            && self.settings.space_filter.is_some()
        {
            self.set_space_filter(None, cx);
        }
        if !self.settings.sidebar_show_project_filter
            || self.settings.sidebar_view == SidebarView::Projects
        {
            return div().flex_none().h(px(4.0)).into_any_element();
        }
        let filter = self.settings.space_filter.clone();
        // The filtered project's artwork and name, as its dropdown row
        // draws them, plus the offline glyph when no host is reachable.
        let (label, space, offline): (SharedString, Option<commutator_proto::Space>, bool) = {
            let state = self.state.read(cx);
            match filter.as_deref().and_then(|id| state.space_row(id)) {
                Some(space) => {
                    let members = state.project_members(space);
                    let (_, offline) = state.project_device_tag(&members, Utc::now());
                    (
                        state
                            .representative_space(space)
                            .display_name()
                            .to_string()
                            .into(),
                        Some(space.clone()),
                        offline,
                    )
                }
                None if filter.as_deref() == Some(crate::state::NO_PROJECT_FILTER) => {
                    (SharedString::from("No project"), None, false)
                }
                None => (SharedString::from("All projects"), None, false),
            }
        };
        let art = match &space {
            Some(space) => {
                let profile = self.active_sidebar_pin_profile_key(cx);
                self.project_icons
                    .render(&self.state, Some(space), profile, false, cx)
            }
            None => icon(if filter.as_deref() == Some(crate::state::NO_PROJECT_FILTER) {
                icons::NO_PROJECT
            } else {
                icons::FOLDER
            })
            .size(px(16.0))
            .text_color(theme.text_muted)
            .into_any_element(),
        };
        let open = self.spaces_menu.is_open();

        let trigger = div()
            .id("spaces-filter")
            .min_w_0()
            .max_w(px(self.sidebar_content_width() - 2.0 * Theme::SPACE_SM))
            .h(px(29.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(Theme::SPACE_SM))
            .rounded(px(8.0))
            .px(px(Theme::SPACE_SM))
            .text_size(crate::typography::ui_rems(13.0))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(motion::hover_blend(
                "spaces-filter",
                theme.text.opacity(0.8),
                theme.text,
            ))
            .bg(if open {
                theme.glass_hover()
            } else {
                motion::hover_blend(
                    "spaces-filter",
                    theme.glass_hover().opacity(0.0),
                    theme.glass_hover(),
                )
            })
            .on_hover(motion::hover_listener("spaces-filter"))
            .cursor_pointer()
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, _| this.spaces_menu.note_trigger_press()),
            )
            .on_click(cx.listener(|this, _, window, cx| {
                // A press that found the menu open closes it (the card's
                // mouse-down-out already began the close) — never reopen.
                if this.spaces_menu.take_press_was_open() {
                    this.close_spaces_menu(cx);
                } else {
                    this.open_spaces_menu(window, cx);
                }
            }))
            .child(popover::picker_icon_slot(art))
            // The label takes the remaining room; the picked project's name
            // rolls between values like the composer chips (roll_text), and
            // at rest fades at its edge when the name is too long.
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(crate::roll_text::rolling(
                        format!("spaces-filter-label-{}", cx.entity_id()),
                        label.clone(),
                        cx.reduce_motion(),
                    )
                    .unwrap_or_else(|| {
                        super::sidebar_faded_label("spaces-filter-label".into(), false, label)
                            .into_any_element()
                    }))
                    // Disconnected glyph, not the word (user request).
                    .when(offline, |el| {
                        el.child(
                            icon(icons::WIFI_OFF)
                                .size(px(12.0))
                                .flex_none()
                                .text_color(theme.warning.opacity(0.8)),
                        )
                    }),
            );
        let chevron = icon(icons::ALT_ARROW_DOWN)
            .size(px(14.0))
            .flex_none()
            .text_color(if open { theme.text } else { theme.text_muted });
        let trigger = trigger.child(chevron);
        let trigger = if self.spaces_menu.get().is_some() {
            let closing = self.spaces_menu.closing_since();
            let menu = self.render_spaces_menu(theme, cx);
            trigger.relative().child(popover::anchored_menu_below(
                "spaces-filter-menu",
                menu,
                closing,
            ))
        } else {
            trigger
        };

        div()
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .px(px(Theme::SPACE_SM))
            .pt(px(8.0))
            .pb(px(0.0))
            .child(trigger)
            .into_any_element()
    }

    /// The sidebar's view options ("…"): a titlebar control at the sidebar's
    /// trailing edge, opening the Organize / Sort / Show menu.
    pub(super) fn render_sidebar_view_trigger(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let view_open = self.sidebar_view_menu.is_open();
        let view_focus = self.sidebar_view_trigger_focus.clone();
        let view_trigger = div()
            .id("sidebar-view-options")
            .role(gpui::Role::Button)
            .aria_label("Sidebar view options")
            .aria_expanded(view_open)
            .track_focus(&view_focus)
            .size(px(24.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.0))
            .border_1()
            .border_color(theme.border.opacity(0.0))
            .focus_visible(|el| el.border_color(theme.border_strong))
            .cursor_pointer()
            .text_color(theme.text_muted)
            .bg(if view_open {
                theme.glass_hover()
            } else {
                theme.glass_hover().opacity(0.0)
            })
            .hover(|el| el.bg(theme.glass_hover()))
            // Over the titlebar's drag strip: block it, as the other titlebar
            // controls do, so a click never starts a window drag.
            .occlude()
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, window, _| {
                    window.prevent_default();
                    this.sidebar_view_menu.note_trigger_press();
                }),
            )
            .on_click(cx.listener(|this, _, window, cx| {
                cx.stop_propagation();
                if this.sidebar_view_menu.take_press_was_open() {
                    this.close_sidebar_view_menu(cx);
                } else {
                    this.open_sidebar_view_menu(window, cx);
                }
            }))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                if matches!(
                    event.keystroke.key.to_ascii_lowercase().as_str(),
                    "enter" | "space" | "arrowdown"
                ) {
                    cx.stop_propagation();
                    if this.sidebar_view_menu.is_open()
                        && !event.keystroke.key.eq_ignore_ascii_case("arrowdown")
                    {
                        this.close_sidebar_view_menu(cx);
                    } else if !this.sidebar_view_menu.is_open() {
                        this.open_sidebar_view_menu(window, cx);
                    }
                }
            }))
            .tooltip(|_, cx| cx.new(|_| SidebarViewOptionsTooltip).into())
            .tooltip_show_delay(std::time::Duration::from_millis(350))
            .child(
                icon(icons::MORE_HORIZONTAL)
                    .size(px(16.0))
                    .text_color(theme.text_muted),
            );
        let view_trigger = if self.sidebar_view_menu.get().is_some() {
            let closing = self.sidebar_view_menu.closing_since();
            let menu = self.render_sidebar_view_menu(theme, cx);
            view_trigger.relative().child(popover::anchored_menu_right(
                "sidebar-view-options-menu",
                menu,
                closing,
            ))
        } else {
            view_trigger
        };
        view_trigger.into_any_element()
    }

    /// The dropdown card: search on top, "All projects" + space rows (check on
    /// the active filter; right-click for rename/remove) + "New project".
    fn render_spaces_menu(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let theme = &theme.for_popup();
        let (search, active, focus, list_scroll) = {
            let Some(menu) = self.spaces_menu.get() else {
                return div().into_any_element();
            };
            (
                menu.search.clone(),
                menu.active,
                menu.focus.clone(),
                menu.list_scroll.clone(),
            )
        };
        let rows = self.spaces_menu_rows(cx);
        let reorderable = search.read(cx).text().trim().is_empty();
        let scrollbar = popover::rail(self, "spaces-menu-scrollbar", theme, cx);
        let filter = self.settings.space_filter.clone();
        let filter_key = self.space_filter_key(cx);
        // Each row is a whole repository: its artwork and name, plus the
        // offline glyph when no device holding it is reachable. Consume
        // `rows` to avoid cloning the list children per frame.
        let details: Vec<(
            SpacesMenuRow,
            SharedString,
            Option<commutator_proto::Space>,
            bool,
            bool,
        )> = {
            let state = self.state.read(cx);
            rows.into_iter()
                .map(|row| match row {
                    SpacesMenuRow::All => (
                        SpacesMenuRow::All,
                        SharedString::from("All projects"),
                        None,
                        false,
                        filter.is_none(),
                    ),
                    SpacesMenuRow::Space(id) => match state.space_row(&id) {
                        Some(space) => {
                            let key = commutator_proto::view::project_key(space);
                            let selected = filter_key.as_deref() == Some(key.as_str());
                            let members = state.project_members(space);
                            let (_, offline) = state.project_device_tag(&members, Utc::now());
                            (
                                SpacesMenuRow::Space(id),
                                state
                                    .representative_space(space)
                                    .display_name()
                                    .to_string()
                                    .into(),
                                Some(space.clone()),
                                offline,
                                selected,
                            )
                        }
                        None => {
                            let selected = filter.as_deref() == Some(id.as_str());
                            (
                                SpacesMenuRow::Space(id),
                                SharedString::from("?"),
                                None,
                                false,
                                selected,
                            )
                        }
                    },
                    SpacesMenuRow::NoProject => (
                        SpacesMenuRow::NoProject,
                        SharedString::from("No project"),
                        None,
                        false,
                        filter.as_deref() == Some(crate::state::NO_PROJECT_FILTER),
                    ),
                    // spaces_menu_rows never yields this variant — the
                    // footer is rendered by the card, not the list.
                    SpacesMenuRow::AddSpace => unreachable!(),
                })
                .collect()
        };
        // The pinned footer's keyboard-nav index: one past the last
        // scrollable row, its permanent place at the end of the nav order.
        let add_index = details.len();
        let profile = self.active_sidebar_pin_profile_key(cx);
        let icons: Vec<AnyElement> = details
            .iter()
            .map(|(row, _, space, _, selected)| match space {
                Some(space) => self.project_icons.render(
                    &self.state,
                    Some(space),
                    profile.clone(),
                    *selected,
                    cx,
                ),
                None => icon(if *row == SpacesMenuRow::NoProject {
                    icons::NO_PROJECT
                } else {
                    icons::FOLDER
                })
                .size(px(14.0))
                .text_color(theme.text_muted)
                .into_any_element(),
            })
            .collect();

        // Each row, with the project key it drags by (unless a search has the
        // list ranked by match).
        let rows: Vec<(Option<String>, AnyElement)> = details
            .into_iter()
            .zip(icons)
            .enumerate()
            .map(|(ix, ((row, label, space, offline, selected), art))| {
                let menu_space = match &row {
                    SpacesMenuRow::Space(id) => Some(id.clone()),
                    _ => None,
                };
                let drag_key = match &row {
                    SpacesMenuRow::NoProject => Some(crate::state::NO_PROJECT_FILTER.to_owned()),
                    _ => space.as_ref().map(commutator_proto::view::project_key),
                }
                .filter(|_| reorderable);
                let activate = row;
                let element = popover::picker_row(
                    theme,
                    selected,
                    ix == active,
                    format!("spaces-menu-row-{ix}"),
                )
                .id(("spaces-menu-row", ix))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.activate_spaces_menu_row(activate.clone(), cx);
                }))
                .when_some(menu_space, |el, space_id| {
                    el.on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            this.space_menu.open((space_id.clone(), event.position));
                            cx.notify();
                        }),
                    )
                })
                .child(popover::picker_icon_slot(art))
                .child(div().flex_1().min_w_0().truncate().child(label))
                // Disconnected glyph, not the word (user request).
                .when(offline, |el| {
                    el.child(
                        icon(icons::WIFI_OFF)
                            .size(px(12.0))
                            .flex_none()
                            .text_color(theme.warning.opacity(0.8)),
                    )
                });
                // No check glyph — the selected row's glass plate is the
                // selection signal.
                let element = match &drag_key {
                    Some(key) => super::project_reorder::draggable(
                        element,
                        &self.spaces_menu_reorder,
                        key,
                    ),
                    None => element,
                };
                (drag_key, element.into_any_element())
            })
            .collect();
        let rows = self.reorder_spaces_menu_rows(rows, theme, cx);

        let list = popover::menu_scroll_host("spaces-menu-list-host")
            .on_hover(cx.listener(Self::on_spaces_menu_list_hover))
            .child(popover::faded_menu_list(
                &list_scroll,
                popover::menu_scroll_list("spaces-menu-list", &list_scroll)
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    // Same scroll budget as the composer project menu.
                    .max_h(px(224.0))
                    .children(rows),
            ))
            .children(scrollbar);

        popover::popover_card(theme)
            // Match the trigger row as the sidebar is resized. Both live
            // inside the same SPACE_SM horizontal gutters.
            .w(px(self.sidebar_content_width() - 2.0 * Theme::SPACE_SM))
            .track_focus(&focus)
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                this.spaces_menu_key(event, cx)
            }))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.close_spaces_menu(cx);
            }))
            .flex()
            .flex_col()
            .child(popover::search_input_frame(
                theme,
                search.into_any_element(),
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    // Same 2px rhythm as the composer project menu.
                    .gap(px(2.0))
                    .child(list)
                    // "New project" is a pinned action row under the list
                    // (the chat composer's project menu treatment) —
                    // scrolling must never carry it away, and its nav index
                    // (`add_index`) keeps it LAST.
                    .child(popover::picker_divider())
                    .child(
                        popover::picker_row(
                            theme,
                            false,
                            active == add_index,
                            "spaces-menu-add".to_string(),
                        )
                        .id("spaces-menu-add")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.activate_spaces_menu_row(SpacesMenuRow::AddSpace, cx);
                        }))
                        .child(popover::picker_icon_slot(
                            icon(icons::PLUS)
                                .size(px(12.0))
                                .text_color(theme.text_muted)
                                .into_any_element(),
                        ))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(SharedString::from("New project")),
                        ),
                    ),
            )
            .into_any_element()
    }

    /// Flat top-to-bottom chat ids exactly as [`Self::render_active_rows`]
    /// draws them: pins first, then the user's sort, device grouping,
    /// and local-device promotion. Jump shortcuts and session cycling read
    /// this projection so keyboard order never drifts from the screen.
    pub(super) fn sidebar_visible_order(&self, cx: &Context<Self>) -> Vec<String> {
        let filter = self.settings.space_filter.clone();
        let profile_key = self.active_sidebar_pin_profile_key(cx);
        let saved_pins = self.active_sidebar_pins(cx);
        let frozen_pinned = self
            .pinned_session_drag
            .as_ref()
            .filter(|drag| {
                drag.filter == filter && profile_key.as_deref() == Some(&drag.profile_key)
            })
            .map(|drag| drag.visible_ids.clone());
        let pinned_order = frozen_pinned
            .as_ref()
            .map_or(saved_pins.as_slice(), |ids| ids.as_slice());
        let state = self.state.read(cx);
        let mut chats: Vec<commutator_proto::Chat> = state
            .sidebar_chats(Utc::now(), filter.as_deref())
            .into_iter()
            .map(|(_, chat)| chat.clone())
            .collect();
        chats.sort_by(|left, right| compare_sidebar_chats(self.settings.sidebar_sort, left, right));
        let (pinned_chats, chats): (Vec<_>, Vec<_>) = chats
            .into_iter()
            .partition(|chat| pinned_order.contains(&chat.id));
        let worktree_parents = self.sidebar_worktree_parents(state, &chats);
        let parent_labels = self.sidebar_parent_labels(state, &chats);
        let ordered = if self.sidebar_organization() != SidebarOrganization::InOneList {
            let mut groups: Vec<(Option<(String, String)>, Vec<commutator_proto::Chat>)> = Vec::new();
            for chat in chats {
                let key = self
                    .sidebar_group_key(state, &chat)
                    .map(|key| (key, String::new()));
                if let Some((_, existing)) = groups.iter_mut().find(|(group, _)| group == &key) {
                    existing.push(chat);
                } else {
                    groups.push((key, vec![chat]));
                }
            }
            insert_parent_groups(&mut groups, &worktree_parents, &parent_labels);
            if matches!(
                self.sidebar_organization(),
                SidebarOrganization::ByDevice | SidebarOrganization::DeviceThenProject
            ) {
                promote_local_device_group(&mut groups, state.local_device_id.as_deref());
            }
            let groups = nest_worktree_groups(groups, &worktree_parents);
            groups
                .into_iter()
                .flat_map(|(_, rows)| rows)
                .map(|chat| chat.id)
                .collect::<Vec<_>>()
        } else {
            // Activity, then the Working section under it.
            let (working, activity): (Vec<_>, Vec<_>) = chats
                .into_iter()
                .partition(|chat| self.sidebar_group_key(state, chat).is_some());
            activity
                .into_iter()
                .filter(|_| self.sessions_open)
                .chain(working.into_iter().filter(|_| {
                    !self
                        .sidebar_collapsed_groups
                        .contains(&self.sidebar_group_collapse_key(SIDEBAR_WORKING_GROUP))
                }))
                .map(|chat| chat.id)
                .collect()
        };
        let ordered = pinned_chats
            .into_iter()
            .map(|chat| chat.id)
            .chain(ordered)
            .collect::<Vec<_>>();
        let mut visible = project_pinned_first(&ordered, pinned_order);
        if !self.pinned_open {
            let pins: HashSet<&str> = pinned_order.iter().map(String::as_str).collect();
            visible.retain(|id| !pins.contains(id.as_str()));
        }
        visible
    }

    /// Hover targets include the paged Archived shelf, unlike jump shortcuts.
    pub(super) fn sidebar_hover_card_row_visible(&self, chat_id: &str, cx: &Context<Self>) -> bool {
        if self
            .sidebar_visible_order(cx)
            .iter()
            .any(|id| id == chat_id)
        {
            if self.active_sidebar_pins(cx).iter().any(|id| id == chat_id) {
                return true;
            }
            let state = self.state.read(cx);
            return state
                .chats
                .iter()
                .find(|chat| chat.id == chat_id)
                .is_some_and(|chat| {
                    self.sidebar_group_key(state, chat).is_none_or(|group| {
                        !self
                            .sidebar_collapsed_groups
                            .contains(&self.sidebar_group_collapse_key(&group))
                    })
                });
        }
        (self.settings.sidebar_show_asleep
            && self.asleep_open
            && self
                .asleep_sidebar_chats(Utc::now(), cx)
                .iter()
                .any(|(_, chat, _)| chat.id == chat_id))
            || (self.settings.sidebar_show_archived
                && self.archived_open
                && self
                    .archived_sidebar_chats(cx)
                    .iter()
                    .take(self.archived_shown.max(ARCHIVED_INITIAL_ROWS))
                    .any(|chat| chat.id == chat_id))
    }

    /// The group a chat's row sits under when the sidebar groups by device or
    /// by project; `None` in one list.
    fn sidebar_group_key(&self, state: &AppState, chat: &commutator_proto::Chat) -> Option<String> {
        match self.sidebar_organization() {
            SidebarOrganization::ByDevice => Some(chat.device_id.clone()),
            SidebarOrganization::ByProject => Some(sidebar_project_group(state, chat).0),
            SidebarOrganization::ByWorktree => Some(sidebar_worktree_group(state, &self.settings.worktree_names, self.settings.sidebar_show_devices, chat).0),
            organization @ (SidebarOrganization::ProjectThenDevice
            | SidebarOrganization::DeviceThenProject) => {
                sidebar_nested_group(state, organization, chat).map(|(key, ..)| key)
            }
            SidebarOrganization::InOneList => sidebar_working(state.display_status_for(chat, Utc::now()))
                .then(|| SIDEBAR_WORKING_GROUP.to_owned()),
        }
    }

    /// The grouping the sidebar draws: the Projects view always nests
    /// worktrees under projects; the Chats view uses the Organize choice.
    pub(super) fn sidebar_organization(&self) -> SidebarOrganization {
        match self.settings.sidebar_view {
            SidebarView::Projects => SidebarOrganization::ByWorktree,
            SidebarView::Chats => self.settings.sidebar_organization,
        }
    }

    /// Nested group key → the outer group's key: a worktree's project, or
    /// in a two-level organization the project or device it sits under.
    fn sidebar_worktree_parents(
        &self,
        state: &AppState,
        chats: &[commutator_proto::Chat],
    ) -> HashMap<String, String> {
        if self.sidebar_organization() != SidebarOrganization::ByWorktree {
            return chats
                .iter()
                .filter_map(|chat| sidebar_nested_group(state, self.sidebar_organization(), chat))
                .map(|(key, _, parent, _)| (key, parent))
                .collect();
        }
        let mut parents: HashMap<String, String> = chats
            .iter()
            .filter_map(|chat| match sidebar_worktree_group(state, &self.settings.worktree_names, self.settings.sidebar_show_devices, chat) {
                (key, _, Some(parent)) => Some((key, parent)),
                _ => None,
            })
            .collect();
        // Every checkout's device group under its project, chats or none.
        for space in state.spaces.iter().filter(|_| self.settings.sidebar_show_devices) {
            let project = commutator_proto::view::project_key(space);
            parents.insert(sidebar_device_group_key(&project, &space.device_id), project);
        }
        parents
    }

    /// An outer group's label by key, in a two-level organization (its
    /// groups can have no chat of their own to name them).
    fn sidebar_parent_labels(
        &self,
        state: &AppState,
        chats: &[commutator_proto::Chat],
    ) -> HashMap<String, String> {
        chats
            .iter()
            .filter_map(|chat| sidebar_nested_group(state, self.sidebar_organization(), chat))
            .map(|(_, _, parent, label)| (parent, label))
            .collect()
    }

    /// Asks each shown project's checkouts for their linked worktrees, when
    /// the set changes or 15 s after the last ask. A device that is offline
    /// or a folder that is not a repository just has none to show.
    fn refresh_sidebar_worktrees(
        &mut self,
        project_keys: &HashSet<String>,
        cx: &mut Context<Self>,
    ) {
        if self.workspaces.preview {
            return; // what it last read does for a swipe's neighbour
        }
        let (spaces, local, engine) = {
            let state = self.state.read(cx);
            let spaces: Vec<commutator_proto::Space> = state
                .spaces
                .iter()
                .filter(|space| {
                    space.git_detected
                        && project_keys.contains(&commutator_proto::view::project_key(space))
                })
                .cloned()
                .collect();
            (
                spaces,
                state.local_device_id.clone(),
                state.engine().cloned(),
            )
        };
        let mut ids: Vec<String> = spaces.iter().map(|space| space.id.clone()).collect();
        ids.sort();
        let fresh = self
            .sidebar_worktrees_for
            .as_ref()
            .is_some_and(|(asked, at)| {
                *asked == ids && at.elapsed() < std::time::Duration::from_secs(15)
            });
        if fresh {
            return;
        }
        // Other workspaces' stay, for a swipe to them.
        let known = &self.state.read(cx).spaces;
        self.sidebar_worktrees
            .retain(|id, _| known.iter().any(|space| space.id == *id));
        self.sidebar_worktrees_for = Some((ids, std::time::Instant::now()));
        let Some(engine) = engine else {
            return;
        };
        for space in spaces {
            let engine = engine.clone();
            let local = local.clone();
            cx.spawn(async move |this, cx| {
                let mut params = serde_json::Map::new();
                params.insert("repoPath".into(), space.path.clone().into());
                if local.as_deref() != Some(space.device_id.as_str()) {
                    params.insert("targetDeviceId".into(), space.device_id.clone().into());
                }
                let Ok(value) = engine
                    .client()
                    .call(methods::LIST_REFS, serde_json::Value::Object(params))
                    .await
                else {
                    return;
                };
                let Ok(refs) = serde_json::from_value::<Vec<commutator_proto::RepoRef>>(value)
                else {
                    return;
                };
                let worktrees: Vec<_> = refs
                    .into_iter()
                    .filter(|r| r.worktree_path.is_some())
                    .collect();
                this.update(cx, |shell, cx| {
                    if shell.sidebar_worktrees.get(&space.id) != Some(&worktrees) {
                        shell.sidebar_worktrees.insert(space.id.clone(), worktrees);
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
        }
    }

    /// The Projects sidebar's bottom panel (Shepherd's Agents): every active
    /// chat in `agents_rank` order, each naming its project or worktree.
    pub(super) fn render_agents_panel(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.settings.sidebar_view != SidebarView::Projects {
            return None;
        }
        let now = Utc::now();
        // Pinned chats have their own rows, status included, above.
        let pins = self.active_sidebar_pins(cx);
        let (chats, selected) = {
            let state = self.state.read(cx);
            let mut chats: Vec<_> = state
                .sidebar_chats(now, self.settings.space_filter.as_deref())
                .into_iter()
                .filter(|(_, chat)| !pins.contains(&chat.id))
                .map(|(status, chat)| {
                    let place = sidebar_worktree_group(state, &self.settings.worktree_names, self.settings.sidebar_show_devices, chat).1;
                    (status, chat.clone(), place)
                })
                .collect();
            chats.sort_by(|a, b| {
                agents_rank(a.0)
                    .cmp(&agents_rank(b.0))
                    .then_with(|| compare_sidebar_chats(SidebarSort::LastUpdated, &a.1, &b.1))
            });
            (chats, state.selected_chat.clone())
        };
        if chats.is_empty() {
            return None;
        }
        let rows: Vec<AnyElement> = chats
            .into_iter()
            .map(|(status, chat, place)| {
                let title = transcript::single_line(chat.title.as_deref().unwrap_or("New session"));
                let time_ago: SharedString =
                    format_time_ago(chat.last_message_at.unwrap_or(chat.created_at), now).into();
                let title: SharedString = title.into();
                let place: SharedString = place.into();
                let harness = chat.config.as_ref().map(|config| config.harness);
                let is_selected = selected.as_deref() == Some(chat.id.as_str());
                let look: ChatDragLook = {
                    let (id, title) = (chat.id.clone(), title.clone());
                    std::rc::Rc::new(move |shell: &Shell, cx: &mut Context<Shell>| {
                        let theme = Theme::of(cx).clone();
                        shell.render_chat_row(
                            id.clone(),
                            title.clone(),
                            time_ago.clone(),
                            place.clone(),
                            None,
                            None,
                            harness,
                            status,
                            is_selected,
                            false,
                            false,
                            None,
                            None,
                            true,
                            None,
                            &theme,
                            cx,
                        )
                    })
                };
                // Not the sidebar's pin transfer: dragged onto a chat, the row
                // only mentions its chat there, and the ghost is the row itself.
                // ponytail: width is the list's (sidebar minus its padding),
                // not measured; measure the row if the list gains a margin.
                let row = look(self, cx);
                let mention = ChatMentionDrag {
                    chat_id: chat.id.clone(),
                    title,
                    shell: cx.entity(),
                    look,
                    width: Some(px(self.settings.sidebar_width - Theme::SPACE_SM * 2.0)),
                    radius: 8.0,
                };
                div()
                    .id(SharedString::from(format!("agents-panel-drag-{}", chat.id)))
                    .debug_selector(|| format!("agents-panel-drag-{}", chat.id))
                    .on_drag(mention, |payload, _, _, cx| {
                        cx.stop_propagation();
                        payload.ghost(cx)
                    })
                    .child(row)
                    .into_any_element()
            })
            .collect();
        let height = self.settings.agents_panel_height;
        // Shepherd's seam: the section's top edge drags its height, and a
        // double-click restores the default share.
        let seam_key = "sidebar-agents-resize";
        let seam_color = if self.agents_drag_anchor.is_some() {
            theme.border_strong
        } else {
            motion::hover_blend(seam_key, theme.border_strong.opacity(0.0), theme.border_strong)
        };
        let clear = seam_color.opacity(0.0);
        let seam = div()
            .id(seam_key)
            .absolute()
            .top(px(-3.0))
            .left_0()
            .right_0()
            .h(px(6.0))
            .cursor_row_resize()
            .on_hover(motion::hover_listener(seam_key))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px(3.0))
                    .h(px(1.0))
                    .flex()
                    .flex_row()
                    .child(div().flex_1().bg(gpui::linear_gradient(
                        90.0,
                        gpui::linear_color_stop(clear, 0.0),
                        gpui::linear_color_stop(seam_color, 1.0),
                    )))
                    .child(div().flex_1().bg(gpui::linear_gradient(
                        90.0,
                        gpui::linear_color_stop(seam_color, 0.0),
                        gpui::linear_color_stop(clear, 1.0),
                    ))),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    let list = f32::from(this.agents_scroll.bounds().size.height);
                    this.agents_drag_anchor = Some((f32::from(event.position.y), list));
                    cx.notify();
                }),
            )
            .on_drag(AgentsResize, |_, _point: gpui::Point<Pixels>, _, cx| {
                cx.stop_propagation();
                cx.new(|_| DragGhost)
            })
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |this, event: &gpui::MouseUpEvent, window, cx| {
                    if event.click_count == 2 {
                        this.settings.agents_panel_height = None;
                        this.schedule_save(cx);
                    }
                    this.agents_drag_anchor = None;
                    motion::set_hover(seam_key, false, this.reduced_motion);
                    window.refresh();
                    cx.notify();
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    this.agents_drag_anchor = None;
                    motion::set_hover(seam_key, false, this.reduced_motion);
                    window.refresh();
                    cx.notify();
                }),
            );
        Some(
            div()
                .relative()
                .flex_none()
                .when(height.is_none(), |el| el.max_h(gpui::relative(0.45)))
                .flex()
                .flex_col()
                .border_t_1()
                .border_color(theme.border.opacity(0.6))
                .child(
                    div()
                        .flex_none()
                        .h(px(SIDEBAR_DISCLOSURE_HEADER_HEIGHT))
                        .px(px(Theme::SPACE_SM * 2.0))
                        .flex()
                        .items_center()
                        .text_size(crate::typography::ui_rems(11.0))
                        .text_color(theme.text_muted)
                        .child("Agents"),
                )
                .child(seam)
                // Soft edges and a rubber band, as the projects list above has.
                .child(
                    crate::edge_fade::edge_faded(
                        super::SIDEBAR_GLASS_FADE_BAND,
                        true,
                        true,
                        crate::overscroll::overscroll(
                            "sidebar-agents-overscroll",
                            crate::overscroll::OverscrollSource::Handle(self.agents_scroll.clone()),
                            div()
                                .id("sidebar-agents")
                                .track_scroll(&self.agents_scroll)
                                .flex_1()
                                .min_h_0()
                                .when_some(height, |el, height| el.max_h(px(height)))
                                .overflow_y_scroll()
                                .px(px(Theme::SPACE_SM))
                                .pb(px(Theme::SPACE_SM))
                                .flex()
                                .flex_col()
                                .gap(px(SIDEBAR_LIST_GAP))
                                .children(rows),
                        ),
                    )
                    .fade_overflow_y(&self.agents_scroll),
                )
                .into_any_element(),
        )
    }

    /// Drag the Agents list's top edge: up grows it. Shepherd's bounds — at
    /// least a couple of rows, at most 60 % of the window so the projects
    /// keep room.
    pub(super) fn on_agents_drag(
        &mut self,
        event: &gpui::DragMoveEvent<AgentsResize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((anchor_y, anchor_h)) = self.agents_drag_anchor else {
            return;
        };
        let max = (f32::from(window.viewport_size().height) * 0.6).max(AGENTS_PANEL_MIN);
        let height = (anchor_h + anchor_y - f32::from(event.event.position.y))
            .clamp(AGENTS_PANEL_MIN, max);
        self.settings.agents_panel_height = Some(height);
        self.schedule_save(cx);
        cx.notify();
    }

    /// After a project's last section, its worktrees that have no chats
    /// (hidden while the project is folded).
    fn push_closed_worktrees(
        &mut self,
        rendered: &mut Vec<(String, f32, AnyElement)>,
        section_ix: usize,
        section_roots: &[Option<String>],
        // Each section's device group, and those whose tree line runs on.
        section_devices: &[Option<String>],
        devices_continued: &HashSet<String>,
        closed_worktrees: &mut HashMap<String, Vec<(String, commutator_proto::RepoRef)>>,
        // Whether the next worktree row is its device's first.
        tree_first: &mut bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) {
        let (Some(root), Some(device)) = (
            section_roots[section_ix].as_ref(),
            section_devices[section_ix].as_ref(),
        ) else {
            return;
        };
        let last_of_device = section_devices
            .get(section_ix + 1)
            .is_none_or(|next| next.as_ref() != Some(device));
        let project_open = !self
            .sidebar_collapsed_groups
            .contains(&self.sidebar_group_collapse_key(root));
        if last_of_device && project_open {
            let line_through = devices_continued.contains(device);
            for (space_id, worktree) in closed_worktrees.remove(device).unwrap_or_default() {
                rendered.push(self.render_closed_worktree_row(
                    std::mem::take(tree_first),
                    line_through,
                    space_id,
                    worktree,
                    theme,
                    cx,
                ));
            }
        }
    }

    /// A project or worktree in the Projects sidebar: its mark, name and
    /// chat count; highlighted while one of its chats is open, and a click
    /// opens its latest chat (the rest are tabs above the conversation).
    #[allow(clippy::too_many_arguments)]
    fn render_project_tree_row(
        &mut self,
        key: &str,
        label: &str,
        rows: &[ActiveChatRow],
        // 0 a project, 1 a device holding it, 2 a worktree there.
        depth: usize,
        tree_first: bool,
        // Its device has another after it: the tree line runs on past it.
        line_through: bool,
        // `Some(open)` on a project with worktrees under it: its chevron
        // folds them away (Shepherd's project fold).
        fold_open: Option<bool>,
        icon_chat: Option<String>,
        // The project's space, for a project row with no chat of its own.
        space: Option<commutator_proto::Space>,
        selected: Option<&str>,
        // The sidebar's project order, for dragging a project row.
        project_order: Option<&std::sync::Arc<Vec<String>>>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> (String, f32, AnyElement) {
        let nested = depth == 2;
        let fold = fold_open.map(|open| {
            let collapse_key = self.sidebar_group_collapse_key(key);
            let chevron =
                self.sidebar_disclosure_chevron(&format!("group:{collapse_key}"), open, theme);
            div()
                .id(SharedString::from(format!("sidebar-project-fold-{key}")))
                .flex_none()
                .size(px(20.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.0))
                .hover(|el| el.bg(theme.glass_hover()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    if !this.sidebar_collapsed_groups.remove(&collapse_key) {
                        this.sidebar_collapsed_groups.insert(collapse_key.clone());
                    }
                    cx.notify();
                }))
                .child(chevron)
                .into_any_element()
        });
        let active = rows.iter().any(|row| Some(row.chat.id.as_str()) == selected);
        let latest = rows
            .iter()
            .max_by_key(|row| row.chat.last_message_at.unwrap_or(row.chat.created_at))
            .map(|row| row.chat.id.clone());
        let label = if nested {
            label.rsplit(" / ").next().unwrap_or(label)
        } else {
            label
        };
        let compact = self.settings.sidebar_compact;
        let mark = if nested {
            Some(
                icon(icons::WORKTREE)
                    .size(px(SIDEBAR_ACTIVE_HARNESS_ICON_SIZE))
                    .text_color(sidebar_header_glyph(theme))
                    .into_any_element(),
            )
        } else if depth == 1 {
            // A device holding the project: its kind's glyph.
            let state = self.state.read(cx);
            let glyph = space
                .as_ref()
                .and_then(|space| state.devices.iter().find(|d| d.id == space.device_id))
                .map_or(icons::LAPTOP, |device| device_glyph(&device.platform));
            Some(
                icon(glyph)
                    .size(px(SIDEBAR_ACTIVE_HARNESS_ICON_SIZE))
                    .text_color(sidebar_header_glyph(theme))
                    .into_any_element(),
            )
        } else if key.starts_with("home:") {
            // No project: its dashed bubble, as a chat with none shows.
            Some(
                icon(icons::NO_PROJECT)
                    .size(px(SIDEBAR_ACTIVE_HARNESS_ICON_SIZE))
                    .text_color(theme.text_muted)
                    .into_any_element(),
            )
        } else {
            match (icon_chat, space.as_ref()) {
                (Some(chat_id), _) => Some(self.render_project_group_icon(
                    &chat_id,
                    SIDEBAR_ACTIVE_HARNESS_ICON_SIZE,
                    cx,
                )),
                (None, Some(space)) if self.settings.sidebar_show_project_icon => Some(
                    self.render_space_icon(space, SIDEBAR_ACTIVE_HARNESS_ICON_SIZE, cx),
                ),
                _ => None,
            }
        };
        let subline = (!compact)
            .then(|| rows.iter().find_map(|row| row.branch.clone()))
            .flatten()
            .map(|branch| {
                let diff = rows
                    .iter()
                    .find_map(|row| self.session_diffs.last_totals(&row.chat));
                // The chat rows' badge: pull request glyph and number,
                // tinted by state; it opens the request.
                let pr = rows.iter().find_map(|row| {
                    let summary = row.change_request.clone()?;
                    Some(crate::change_requests::pull_request_badge(
                        SharedString::from(format!("sidebar-project-pr-{key}")),
                        summary,
                        crate::change_requests::ChangeRequestBadgeSurface::Sidebar,
                        Some(row.chat.device_id.clone()),
                        theme,
                    ))
                });
                project_tree_subline(theme, branch.into(), diff, pr)
            });
        let row_height = project_tree_row_height(compact);
        // Its worktree's deletion under way: the row dims with a spinner
        // where the status sits and takes no clicks, until the host answers.
        let deleting_worktree = nested
            && rows.first().is_some_and(|row| {
                row.chat
                    .cwd
                    .as_deref()
                    .is_some_and(|cwd| self.is_deleting_worktree(&row.chat.device_id, cwd))
            });
        let creating_worktree = !nested
            && (space.as_ref().is_some_and(|space| {
                self.is_creating_worktree(&space.device_id, &space.path)
            }) || rows.first().is_some_and(|row| {
                self.state
                    .read(cx)
                    .space_for_chat(&row.chat)
                    .is_some_and(|space| {
                        self.is_creating_worktree(&space.device_id, &space.path)
                    })
            }));
        let status = if deleting_worktree || creating_worktree {
            div()
                .flex_none()
                .size(px(13.0))
                .flex()
                .items_center()
                .justify_center()
                .child(loaders::mini_mono_spinner(
                    format!("sidebar-project-{key}-worktree-operation"),
                    2.0,
                    theme.text_muted,
                    self.sidebar_pane.entity_id(),
                    cx,
                ))
                .into_any_element()
        } else {
            self.render_project_tree_status(
                key,
                project_tree_status(rows.iter().map(|row| row.status)),
                theme,
                cx,
            )
        };
        // A project's menu: New chat, Create worktree…, Reveal in Finder; a
        // worktree's swaps Create for Delete worktree…, as a faint one's.
        let menu = rows.first().map(|row| &row.chat).and_then(|chat| {
            let mut menu = self.project_row_menu(chat, cx)?;
            if nested {
                let worktree_path = chat.cwd.clone()?;
                // The project's folder is the repository the worktree hangs off.
                let repo_path = std::mem::replace(&mut menu.folder, worktree_path.clone());
                // The row reads `project / name`; Rename… edits the name.
                menu.label = label.split_once(" / ").map_or(label, |(_, name)| name).to_string();
                menu.worktree = Some((
                    rows.iter().find_map(|row| row.branch.clone()),
                    super::worktree_cleanup::WorktreeTarget {
                        device_id: chat.device_id.clone(),
                        repo_path,
                        worktree_path,
                        branch: None,
                    },
                ));
            }
            Some(menu)
        });
        let menu = menu
            .or_else(|| {
                space
                    .as_ref()
                    .filter(|_| !nested)
                    .map(super::worktree_cleanup::space_row_menu)
            })
            // A project row (not a device's) stands for all its devices:
            // Create worktree… asks which one.
            .map(|menu| super::worktree_cleanup::RowMenu {
                any_device: depth == 0,
                ..menu
            });
        // A project with no chat of its own starts one on a click.
        let new_in = latest
            .is_none()
            .then(|| menu.as_ref().map(|menu| menu.space_id.clone()))
            .flatten();
        // A project with no checkout on this machine (or another device's
        // "No project") names where it lives, muted after its name.
        let device_tag = key
            .starts_with("home:")
            .then(|| {
                let state = self.state.read(cx);
                let local = state.local_device_id.as_deref();
                if let Some(device) = key.strip_prefix("home:") {
                    return (local != Some(device)).then(|| {
                        format!("@ {}", state.device_name(device).unwrap_or("Unknown device"))
                    });
                }
                let space = space
                    .as_ref()
                    .or_else(|| rows.first().and_then(|row| state.space_for_chat(&row.chat)))?;
                let members = state.project_members(space);
                (!members.iter().any(|m| local == Some(m.device_id.as_str())))
                    .then(|| state.project_device_tag(&members, Utc::now()).0)
            })
            .flatten();
        let header = project_tree_row(
            theme,
            SharedString::from(format!("sidebar-project-{key}")),
            self.settings.sidebar_compact,
            // Without the device level, a worktree steps in just once.
            if depth == 2 && !self.settings.sidebar_show_devices { 1 } else { depth },
            tree_first,
            line_through,
            depth == 1,
            active,
            mark,
            div()
                .flex()
                .flex_row()
                .gap(px(6.0))
                .child(SharedString::from(label.to_string()))
                .children(device_tag.map(|tag| {
                    div().text_color(theme.text_muted).child(SharedString::from(tag))
                })),
            subline,
            Some(status),
            fold,
        )
        // A worktree's name truncates in the sidebar; hover shows it whole.
        .when(nested, |row| {
            row.tooltip(crate::settings::widgets::text_tooltip(label.to_string()))
        });
        let header = if deleting_worktree {
            // Inert while its folder goes.
            header.opacity(0.45)
        } else {
            header.on_click(cx.listener(move |this, _, _, cx| {
                if let Some(chat_id) = latest.clone() {
                    this.open_chat(chat_id, cx);
                } else if let Some(space_id) = new_in.clone() {
                    this.open_new_session(Some(space_id), cx);
                }
            }))
        };
        let menu = if deleting_worktree { None } else { menu };
        let header = header.when_some(menu, |row, menu| {
            row.on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                    this.worktree_menu = Some((menu.clone(), event.position));
                    cx.notify();
                }),
            )
        });
        // Projects (not worktrees) drag, with their worktrees, into a manual
        // order (`project_reorder`).
        let header = if project_order.is_some() && !nested {
            super::project_reorder::draggable(header.relative(), &self.project_reorder, key)
        } else {
            header
        };
        // The list's own SIDEBAR_LIST_GAP spaces the rows, as in Agents.
        let element = div().w_full().child(header).into_any_element();
        (format!("p:{key}"), row_height, element)
    }

    /// A project or worktree row's status glyph, the phones' accessory:
    /// the loader while working, a check when done, else a status dot.
    fn render_project_tree_status(
        &self,
        key: &str,
        status: ChatIndicator,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let color = status_dot_color(status, theme);
        let glyph = match status {
            ChatIndicator::Working => loaders::mini_glyph_spinner(
                format!("sidebar-project-{key}-working"),
                2.0,
                theme.glyph,
                self.sidebar_pane.entity_id(),
                cx,
            )
            .into_any_element(),
            ChatIndicator::Completed => icon(icons::CHECK)
                .size(px(11.0))
                .text_color(color)
                .into_any_element(),
            ChatIndicator::AwaitingInput => awaiting_input_glyph(theme).into_any_element(),
            _ => div()
                .size(px(6.0))
                .rounded_full()
                .bg(color)
                .into_any_element(),
        };
        div()
            .flex_none()
            .size(px(13.0))
            .flex()
            .items_center()
            .justify_center()
            .child(glyph)
            .into_any_element()
    }

    /// The open chat's project or worktree siblings, oldest first, for the
    /// tab strip above the conversation; empty outside the Projects sidebar.
    pub(super) fn project_chat_tabs(
        &self,
        cx: &App,
    ) -> Vec<(
        String,
        SharedString,
        Option<commutator_proto::HarnessId>,
        commutator_proto::ChatIndicator,
    )> {
        if self.settings.sidebar_view != SidebarView::Projects || self.thread_window {
            return Vec::new();
        }
        let state = self.state.read(cx);
        // A new chat started from the tabs' `+` keeps its siblings' strip
        // while the canvas stays on their project.
        let anchor = || {
            let chat = state
                .chats
                .iter()
                .find(|chat| Some(&chat.id) == self.new_chat_tabs_from.as_ref())?;
            (state.selected_chat.is_none()
                && state.space_for_chat(chat).map(|space| &space.id)
                    == state.selected_space.as_ref())
            .then_some(chat)
        };
        let Some(selected) = state.selected_chat_row().or_else(anchor) else {
            return Vec::new();
        };
        let key = self.sidebar_group_key(state, selected);
        // The open chat's, whichever workspace the sidebar shows meanwhile.
        let mut chats: Vec<_> = state
            .awake_chats(Utc::now())
            .into_iter()
            .filter(|(_, chat)| self.sidebar_group_key(state, chat) == key)
            .collect();
        chats.sort_by(|(_, a), (_, b)| {
            a.created_at
                .cmp(&b.created_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        chats
            .into_iter()
            .map(|(status, chat)| {
                (
                    chat.id.clone(),
                    SharedString::from(transcript::single_line(
                        chat.title.as_deref().unwrap_or("New session"),
                    )),
                    chat.config.as_ref().map(|config| config.harness),
                    status,
                )
            })
            .collect()
    }

    /// A worktree of the project above with no chats: faint, its branch by
    /// the worktree mark; a click starts a new chat in it.
    fn render_closed_worktree_row(
        &self,
        tree_first: bool,
        line_through: bool,
        space_id: String,
        worktree: commutator_proto::RepoRef,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> (String, f32, AnyElement) {
        let path = worktree.worktree_path.clone().unwrap_or_default();
        let branch = worktree.name;
        let compact = self.settings.sidebar_compact;
        // The worktree mark, as a worktree with chats. Non-compact: its
        // folder's name, the branch line under it; compact, a branch glyph
        // and the branch.
        let mark = Some(
            icon(icons::WORKTREE)
                .size(px(SIDEBAR_ACTIVE_HARNESS_ICON_SIZE))
                .text_color(sidebar_header_glyph(theme))
                .into_any_element(),
        );
        let named = self
            .state
            .read(cx)
            .spaces
            .iter()
            .find(|space| space.id == space_id)
            .and_then(|space| {
                let folder = path.trim().trim_end_matches(['/', '\\']);
                self.settings
                    .worktree_names
                    .get(&format!("{}:{folder}", space.device_id))
            })
            .cloned();
        let name = named.unwrap_or_else(|| {
            path.trim_end_matches(['/', '\\'])
                .rsplit(['/', '\\'])
                .next()
                .filter(|name| !name.is_empty())
                .unwrap_or(&branch)
                .to_string()
        });
        let menu_label = name.clone();
        let (label, subline) = if compact {
            let label = div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(3.0))
                .child(
                    icon(icons::GIT_BRANCH)
                        .size(px(11.0))
                        .flex_none()
                        .text_color(theme.text_muted),
                )
                .child(SharedString::from(branch.clone()));
            (label, None)
        } else {
            (
                div().child(SharedString::from(name)),
                Some(project_tree_subline(theme, branch.clone().into(), None, None)),
            )
        };
        let row_height = project_tree_row_height(compact);
        let cleanup = self.closed_worktree_target(&space_id, &path, &branch, cx);
        // Its deletion under way: dimmer still, a spinner where the merged
        // Delete chip sat, and no clicks, until the host answers.
        let deleting = cleanup.as_ref().is_some_and(|target| {
            self.is_deleting_worktree(&target.device_id, &target.worktree_path)
        });
        let deleting_spinner = deleting.then(|| {
            div()
                .flex_none()
                .size(px(13.0))
                .flex()
                .items_center()
                .justify_center()
                .child(loaders::mini_mono_spinner(
                    format!("sidebar-closed-worktree-deleting-{path}"),
                    2.0,
                    theme.text_muted,
                    self.sidebar_pane.entity_id(),
                    cx,
                ))
                .into_any_element()
        });
        // A merged pull request says the worktree has served its purpose:
        // offer the cleanup on the row itself (the dialog still checks).
        let merged_delete = (!deleting)
            .then(|| {
                cleanup
                    .clone()
                    .filter(|target| self.worktree_merged(target, cx))
                    .map(|target| {
                        div()
                            .id(SharedString::from(format!(
                                "sidebar-closed-worktree-delete-{path}"
                            )))
                            .flex_none()
                            .px(px(6.0))
                            .h(px(20.0))
                            .flex()
                            .items_center()
                            .rounded(px(5.0))
                            .text_size(crate::typography::ui_rems(11.0))
                            .text_color(theme.text_muted)
                            .bg(crate::theme::wash(0.08))
                            .hover(|el| el.bg(crate::theme::wash(0.16)))
                            .tooltip(crate::settings::widgets::text_tooltip(
                                "Its pull request is merged",
                            ))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.begin_worktree_cleanup(target.clone(), false, cx);
                            }))
                            .child("Delete")
                            .into_any_element()
                    })
            })
            .flatten();
        let header = project_tree_row(
            theme,
            SharedString::from(format!("sidebar-closed-worktree-{path}")),
            self.settings.sidebar_compact,
            if self.settings.sidebar_show_devices { 2 } else { 1 },
            tree_first,
            line_through,
            false,
            false,
            mark,
            label,
            subline,
            None,
            deleting_spinner.or(merged_delete),
        )
        .opacity(if deleting { 0.35 } else { 0.6 })
        .tooltip(crate::settings::widgets::text_tooltip(menu_label.clone()))
        .when_some(cleanup.filter(|_| !deleting), |row, target| {
            let menu = super::worktree_cleanup::RowMenu {
                space_id: space_id.clone(),
                device_id: target.device_id.clone(),
                folder: target.worktree_path.clone(),
                worktree: Some((Some(branch.clone()), target)),
                label: menu_label.clone(),
                any_device: false,
            };
            row.on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                    this.worktree_menu = Some((menu.clone(), event.position));
                    cx.notify();
                }),
            )
        });
        let header = if deleting {
            header
        } else {
            let worktree_path = path.clone();
            header.on_click(cx.listener(move |this, _, _, cx| {
                this.open_new_session(Some(space_id.clone()), cx);
                let pickers = this.composer.read(cx).pickers().clone();
                // The worktree's own path rides with the pick: the session
                // runs there even while the space's refs load.
                pickers.update(cx, |pickers, cx| {
                    pickers.use_worktree(
                        space_id.clone(),
                        branch.clone(),
                        worktree_path.clone(),
                        cx,
                    )
                });
            }))
        };
        let element = div().w_full().child(header).into_any_element();
        (format!("w:{path}"), row_height, element)
    }

    /// The Working section's group key in one list, as on iOS.
    pub(super) fn sidebar_working_row_key(&self) -> String {
        format!("g:{}", self.sidebar_group_collapse_key(SIDEBAR_WORKING_GROUP))
    }

    /// A device/project group's key in `sidebar_collapsed_groups`.
    pub(super) fn sidebar_group_collapse_key(&self, group: &str) -> String {
        let organization = match self.sidebar_organization() {
            SidebarOrganization::ByDevice => "device",
            SidebarOrganization::ByProject => "project",
            SidebarOrganization::ByWorktree => "worktree",
            SidebarOrganization::ProjectThenDevice => "project-device",
            SidebarOrganization::DeviceThenProject => "device-project",
            SidebarOrganization::InOneList => "list",
        };
        format!("{organization}:{group}")
    }

    /// Open whatever hides `chat_id`'s sidebar row — the sidebar itself, the
    /// Pinned / Sessions / Asleep / Archived disclosure, its custom section or group,
    /// the Archived page — so an inline rename has a row to draw on. Each
    /// disclosure opens with its usual motion. False when the row cannot be
    /// shown: the project filter hides it (the filter is the user's to
    /// clear), or a synced section could not be expanded. Either way the
    /// sidebar notice says why.
    pub(super) fn reveal_sidebar_chat(&mut self, chat_id: &str, cx: &mut Context<Self>) -> bool {
        self.follow_workspace_of_chat(chat_id, cx);
        if self
            .asleep_sidebar_chats(Utc::now(), cx)
            .iter()
            .any(|(_, chat, _)| chat.id == chat_id)
        {
            if !self.settings.sidebar_show_asleep {
                self.settings.sidebar_show_asleep = true;
                self.schedule_save(cx);
            }
            if !self.asleep_open {
                self.asleep_open = true;
                self.queue_sidebar_reveal("asleep");
            }
            if self.settings.sidebar_collapsed {
                self.toggle_sidebar(cx);
            }
            cx.notify();
            return true;
        }
        let (active, archived) = {
            let state = self.state.read(cx);
            let active = state
                .sidebar_chats(Utc::now(), self.settings.space_filter.as_deref())
                .into_iter()
                .find(|(_, chat)| chat.id == chat_id)
                .map(|(_, chat)| chat.clone());
            let archived = self
                .archived_sidebar_chats(cx)
                .iter()
                .position(|chat| chat.id == chat_id);
            (active, archived)
        };
        if active.is_none() && archived.is_none() {
            self.show_notice(crate::toast::ToastKind::Error, "Clear the project filter to rename this session", cx);
            return false;
        }
        if let Some(chat) = &active {
            if self.active_sidebar_pins(cx).contains(&chat.id) {
                if !self.pinned_open {
                    self.pinned_open = true;
                    self.queue_sidebar_reveal("pinned");
                }
            } else if let Some(group) = self.sidebar_group_key(self.state.read(cx), chat) {
                // Its outer group too, in two levels.
                let parent =
                    sidebar_nested_group(self.state.read(cx), self.sidebar_organization(), chat)
                        .map(|(_, _, parent, _)| self.sidebar_group_collapse_key(&parent));
                if let Some(parent) = parent
                    && self.sidebar_collapsed_groups.remove(&parent)
                {
                    self.queue_sidebar_reveal(&format!("group:{parent}"));
                }
                let collapse_key = self.sidebar_group_collapse_key(&group);
                if self.sidebar_collapsed_groups.remove(&collapse_key) {
                    self.queue_sidebar_reveal(&format!("group:{collapse_key}"));
                }
            } else if !self.sessions_open {
                self.sessions_open = true;
                self.queue_sidebar_reveal("sessions");
            }
        } else if let Some(index) = archived {
            if !self.settings.sidebar_show_archived {
                self.settings.sidebar_show_archived = true;
                self.schedule_save(cx);
            }
            if !self.archived_open {
                self.archived_open = true;
                self.archived_shown = ARCHIVED_INITIAL_ROWS;
                self.queue_sidebar_reveal("archived");
            }
            // Page the shelf just far enough to include the row, in the
            // same steps "Show more" takes.
            let shown = self.archived_shown.max(ARCHIVED_INITIAL_ROWS);
            if index >= shown {
                self.archived_shown = ARCHIVED_INITIAL_ROWS
                    + (index + 1 - ARCHIVED_INITIAL_ROWS).div_ceil(ARCHIVED_PAGE_ROWS)
                        * ARCHIVED_PAGE_ROWS;
            }
        }
        if self.settings.sidebar_collapsed {
            self.toggle_sidebar(cx);
        }
        cx.notify();
        true
    }

    /// Mark a disclosure opened for a reveal: its motion starts on the next
    /// render, where the body height is known. Like a header click, it
    /// replaces the resort glide for this movement.
    fn queue_sidebar_reveal(&mut self, key: &str) {
        self.sidebar_reveal_motions.insert(key.to_owned());
        self.sidebar_prev_order.clear();
        self.sidebar_resort.clear();
        self.sidebar_new_keys.clear();
    }

    /// Start a revealed disclosure's opening motion now that its height is
    /// known.
    pub(super) fn begin_queued_sidebar_reveal(&mut self, key: &str, open: bool, body_height: f32) {
        if open && self.sidebar_reveal_motions.remove(key) {
            self.begin_sidebar_disclosure_motion(key, 0.0, body_height);
        }
    }

    /// Shared metadata and visibility settings for active and archived sessions.
    fn sidebar_chat_data(
        &self,
        status: ChatIndicator,
        chat: commutator_proto::Chat,
        state: &AppState,
    ) -> ActiveChatRow {
        // Line 1 is "project · device" (t3code's project row); project-less
        // sessions name only their device — no project, no folder.
        let space = state.space_for_chat(&chat);
        let project = match (space, chat.space_id.as_deref()) {
            (Some(space), _) => Some(space.display_name().to_string()),
            (None, None) => None,
            (None, Some(_)) => Some("?".to_string()),
        };
        let device = state
            .device_name(&chat.device_id)
            .unwrap_or("Unknown device")
            .to_string();
        // Unknown device → no fragment, same as the archived list.
        let named = state.device_name(&chat.device_id).is_some();
        let folder = match (project, named) {
            (Some(project), true) => format!("{project} · {device}"),
            (Some(project), false) => project,
            (None, true) => device.clone(),
            (None, false) => String::new(),
        };
        // The branch shows whenever the engine has stamped one —
        // main-checkout sessions included, not just worktrees.
        let branch = crate::change_requests::conversation_branch(&chat, &state.spaces)
            .map(str::trim)
            .filter(|b| !b.is_empty())
            .map(str::to_string)
            .filter(|_| self.settings.sidebar_show_branch);
        let change_request = state
            .change_request_for_chat(&chat)
            .cloned()
            .filter(|_| self.settings.sidebar_show_pull_request);
        let group = match self.sidebar_organization() {
            SidebarOrganization::ByDevice => Some((chat.device_id.clone(), device)),
            SidebarOrganization::ByProject => Some(sidebar_project_group(state, &chat)),
            SidebarOrganization::ByWorktree => {
                let (key, label, _) = sidebar_worktree_group(state, &self.settings.worktree_names, self.settings.sidebar_show_devices, &chat);
                Some((key, label))
            }
            organization @ (SidebarOrganization::ProjectThenDevice
            | SidebarOrganization::DeviceThenProject) => {
                sidebar_nested_group(state, organization, &chat).map(|(key, label, ..)| (key, label))
            }
            SidebarOrganization::InOneList => sidebar_working(status)
                .then(|| (SIDEBAR_WORKING_GROUP.to_owned(), "Working".to_owned())),
        };
        ActiveChatRow {
            status,
            chat: chat.clone(),
            folder,
            branch,
            change_request,
            group,
        }
    }

    pub(super) fn render_active_rows(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> SidebarSessionRows {
        if self.settings.sidebar_view == SidebarView::Projects {
            self.fold_dragged_project();
        }
        let now = Utc::now();
        let filter = self.settings.space_filter.clone();
        let profile_key = self.active_sidebar_pin_profile_key(cx);
        let saved_pins = self.active_sidebar_pins(cx);
        let frozen_pinned = self
            .pinned_session_drag
            .as_ref()
            .filter(|drag| {
                drag.filter == filter && profile_key.as_deref() == Some(&drag.profile_key)
            })
            .map(|drag| drag.visible_ids.clone());
        let worktree_parents;
        let parent_labels;
        let mut rows: Vec<ActiveChatRow> = {
            let state = self.state.read(cx);
            let mut chats: Vec<_> = state
                .sidebar_chats(now, filter.as_deref())
                .into_iter()
                .map(|(status, chat)| (status, chat.clone()))
                .collect();
            chats.sort_by(|left, right| {
                compare_sidebar_chats(self.settings.sidebar_sort, &left.1, &right.1)
            });
            let plain: Vec<_> = chats.iter().map(|(_, chat)| chat.clone()).collect();
            worktree_parents = self.sidebar_worktree_parents(state, &plain);
            parent_labels = self.sidebar_parent_labels(state, &plain);
            chats
                .into_iter()
                .map(|(status, chat)| self.sidebar_chat_data(status, chat, state))
                .collect()
        };
        let pinned_order = frozen_pinned
            .as_ref()
            .map_or(saved_pins.as_slice(), |ids| ids.as_slice());
        let base_ids: Vec<String> = rows.iter().map(|row| row.chat.id.clone()).collect();
        let ordered_ids = project_pinned_first(&base_ids, pinned_order);
        let rank: std::collections::HashMap<&str, usize> = ordered_ids
            .iter()
            .enumerate()
            .map(|(ix, id)| (id.as_str(), ix))
            .collect();
        rows.sort_by_key(|row| {
            rank.get(row.chat.id.as_str())
                .copied()
                .unwrap_or(usize::MAX)
        });
        let active: HashSet<&str> = base_ids.iter().map(String::as_str).collect();
        let pinned_count = pinned_order
            .iter()
            .filter(|id| active.contains(id.as_str()))
            .collect::<HashSet<_>>()
            .len();
        let regular_rows = rows.split_off(pinned_count);
        let pinned_rows = rows;
        self.sidebar_pinned_heights = pinned_rows
            .iter()
            .map(|row| {
                sidebar_row_height(
                    self.settings.sidebar_compact,
                    self.settings.sidebar_show_project_label,
                    row.branch.is_some(),
                    row.change_request.is_some(),
                )
            })
            .collect();
        let visible_pinned_ids = std::sync::Arc::new(
            pinned_rows
                .iter()
                .map(|row| row.chat.id.clone())
                .collect::<Vec<_>>(),
        );

        let mut regular_groups: Vec<(Option<(String, String)>, Vec<ActiveChatRow>)> = Vec::new();
        for row in regular_rows {
            if let Some((_, existing)) = regular_groups
                .iter_mut()
                .find(|(group, _)| group == &row.group)
            {
                existing.push(row);
            } else {
                regular_groups.push((row.group.clone(), vec![row]));
            }
        }
        insert_parent_groups(&mut regular_groups, &worktree_parents, &parent_labels);
        if matches!(
            self.sidebar_organization(),
            SidebarOrganization::ByDevice | SidebarOrganization::DeviceThenProject
        ) {
            let local_device_id = self.state.read(cx).local_device_id.clone();
            promote_local_device_group(&mut regular_groups, local_device_id.as_deref());
        }
        // In one list: Activity (ungrouped) first, the Working group last.
        regular_groups.sort_by_key(|(group, _)| {
            group.as_ref().is_some_and(|(key, _)| key == SIDEBAR_WORKING_GROUP)
        });
        let working_count: usize = regular_groups
            .iter()
            .filter(|(group, _)| group.as_ref().is_some_and(|(key, _)| key == SIDEBAR_WORKING_GROUP))
            .map(|(_, rows)| rows.len())
            .sum();
        // The Projects sidebar keeps projects where they stand, not by chat
        // recency: the dragged order, then the order they were added; each
        // project's worktrees by name.
        if self.settings.sidebar_view == SidebarView::Projects {
            let state = self.state.read(cx);
            let added: Vec<String> = state
                .spaces
                .iter()
                .map(commutator_proto::view::project_key)
                .collect();
            // Every project gets its row, with chats or without (one whose
            // own folder has none still heads its worktrees).
            let in_scope = state.in_scope(&state.project_scope);
            for space in &state.spaces {
                if !in_scope(Some(&space.id)) {
                    continue; // another workspace's
                }
                let key = commutator_proto::view::project_key(space);
                if !regular_groups
                    .iter()
                    .any(|(group, _)| group.as_ref().is_some_and(|(k, _)| *k == key))
                {
                    let label = state.representative_space(space).display_name().to_string();
                    regular_groups.push((Some((key.clone(), label)), Vec::new()));
                }
                // And each device holding it, under it.
                let device = sidebar_device_group_key(&key, &space.device_id);
                if self.settings.sidebar_show_devices
                    && !regular_groups
                    .iter()
                    .any(|(group, _)| group.as_ref().is_some_and(|(k, _)| *k == device))
                {
                    let label = state
                        .device_name(&space.device_id)
                        .unwrap_or("Unknown device")
                        .to_string();
                    regular_groups.push((Some((device, label)), Vec::new()));
                }
            }
            let local = state.local_device_id.clone();
            let manual = &self.settings.space_order;
            let rank = |key: &str| {
                (
                    manual.iter().position(|k| k == key).unwrap_or(usize::MAX),
                    added.iter().position(|k| k == key).unwrap_or(usize::MAX),
                )
            };
            // A project, then each device holding it (this one first, then
            // by name), each followed by its worktrees by name.
            regular_groups.sort_by_cached_key(|(group, _)| match group {
                Some((key, label)) => {
                    let mut chain = vec![key.clone()];
                    while let Some(parent) = worktree_parents.get(chain.last().unwrap()) {
                        chain.push(parent.clone());
                    }
                    let root = chain.last().unwrap().clone();
                    let device = (chain.len() >= 2).then(|| chain[chain.len() - 2].clone());
                    let device_rank = device.as_ref().map(|device| {
                        let id = device.strip_prefix(&format!("{root}@")).unwrap_or(device);
                        (
                            local.as_deref() != Some(id),
                            state.device_name(id).unwrap_or_default().to_lowercase(),
                            device.clone(),
                        )
                    });
                    (rank(&root), root, device_rank, chain.len(), label.clone())
                }
                None => ((usize::MAX, usize::MAX), String::new(), None, 0, String::new()),
            });
        }
        let regular_groups = nest_worktree_groups(regular_groups, &worktree_parents);
        // Worktree groups drawn under their project: indented, branch glyph,
        // folder name only.
        let nested_groups: HashSet<String> = regular_groups
            .iter()
            .filter_map(|(group, _)| group.as_ref())
            .filter(|(key, _)| {
                worktree_parents.get(key).is_some_and(|parent| {
                    regular_groups
                        .iter()
                        .any(|(g, _)| g.as_ref().is_some_and(|(k, _)| k == parent))
                })
            })
            .map(|(key, _)| key.clone())
            .collect();
        let project_order = std::sync::Arc::new(
            regular_groups
                .iter()
                .filter_map(|(group, _)| group.as_ref().map(|(key, _)| key))
                .filter(|key| !nested_groups.contains(*key))
                .cloned()
                .collect::<Vec<_>>(),
        );
        let mut closed_worktrees = if self.settings.sidebar_view == SidebarView::Projects {
            let project_keys: HashSet<String> = regular_groups
                .iter()
                .filter_map(|(group, _)| group.as_ref().map(|(key, _)| key))
                .filter(|key| !worktree_parents.contains_key(*key))
                .cloned()
                .collect();
            self.refresh_sidebar_worktrees(&project_keys, cx);
            let group_keys: HashSet<&str> = regular_groups
                .iter()
                .filter_map(|(group, _)| group.as_ref().map(|(key, _)| key.as_str()))
                .collect();
            sidebar_closed_worktrees(
                self.settings.sidebar_show_devices,
                &self.state.read(cx).spaces,
                &self.sidebar_worktrees,
                &project_keys,
                &group_keys,
            )
        } else {
            HashMap::new()
        };
        let mut sections = Vec::with_capacity(regular_groups.len() + usize::from(pinned_count > 0));
        if !pinned_rows.is_empty() {
            sections.push((None, pinned_rows));
        }
        sections.extend(regular_groups);

        let returning = self.sidebar_session_transfer.is_none();
        let transfer = self.sidebar_session_transfer.as_mut().or_else(|| {
            self.sidebar_session_return
                .as_mut()
                .map(|state| &mut state.transfer)
        });
        if let Some(drag) = transfer {
            for (section_index, (group, rows)) in sections.iter().enumerate() {
                let Some(index) = rows
                    .iter()
                    .position(|row| row.chat.id == drag.payload.chat_id)
                else {
                    continue;
                };
                drag.source_group = if section_index == 0 && pinned_count > 0 {
                    "pinned".into()
                } else {
                    group
                        .as_ref()
                        .map_or_else(|| "regular".into(), |(key, _)| format!("regular:{key}"))
                };
                drag.source_index = index;
                drag.row_height = sidebar_row_height(
                    self.settings.sidebar_compact,
                    self.settings.sidebar_show_project_label,
                    rows[index].branch.is_some(),
                    rows[index].change_request.is_some(),
                );
                // Move the vacant slot to the destination instead of keeping two
                // holes. Sample layout and paint with the same reversible easing.
                let collapse = !returning
                    && drag
                        .preview
                        .as_ref()
                        .is_some_and(|gap| gap.group != drag.source_group);
                let target = if collapse {
                    drag.row_height
                        + if rows.len() > 1 {
                            SIDEBAR_LIST_GAP
                        } else {
                            0.0
                        }
                } else {
                    0.0
                };
                drag.source_collapse.retarget(target);
                let removed = if self.reduced_motion {
                    target
                } else {
                    drag.source_collapse.current()
                };
                if let Some(gap) = drag.preview.as_mut() {
                    let origin = f32::from(
                        drag.origin.get().y
                            - self.sidebar_scroll.bounds().top()
                            - self.sidebar_scroll.offset().y,
                    );
                    if gap.group != drag.source_group && gap.top > origin {
                        gap.top -= removed - drag.collapsed_height;
                    }
                }
                drag.collapsed_height = removed;
                let destination = drag
                    .preview
                    .as_ref()
                    .filter(|gap| !returning && gap.group != drag.source_group)
                    .map(|gap| gap.group.clone());
                if let Some(group) = &destination {
                    drag.section_gaps
                        .entry(group.clone())
                        .or_insert_with(|| SidebarSessionSlide {
                            from: 0.0,
                            to: 0.0,
                            epoch: 0,
                            started: std::time::Instant::now(),
                        });
                }
                for (group, gap) in &mut drag.section_gaps {
                    gap.retarget(if destination.as_ref() == Some(group) {
                        drag.row_height
                            + if group == "pinned" && pinned_count == 0 {
                                0.0
                            } else {
                                SIDEBAR_LIST_GAP
                            }
                    } else {
                        0.0
                    });
                }
                break;
            }
        }

        // Only the page that's open is highlighted: none of the rows while
        // Pull requests or Settings is.
        let selected = matches!(self.route, Route::Chat)
            .then(|| self.state.read(cx).selected_chat.clone())
            .flatten();
        // Re-checked at render so the chips drop the FRAME a popover opens,
        // not on the next modifier event — the jumps are suppressed under it.
        let jump_hints = self.jump_hints && !self.overlay_owns_keyboard(cx);
        let keymap = self.settings.keymap.clone();
        // Flat top-to-bottom slot across groups: the same order
        // `sidebar_visible_order` hands the jump shortcuts and cycling, so a
        // chip always names the key that opens its row.
        let visible_slots: std::collections::HashMap<_, _> = self
            .sidebar_visible_order(cx)
            .into_iter()
            .enumerate()
            .map(|(index, id)| (id, index))
            .collect();
        // Each section's project: its own key, or the project a nested
        // worktree group sits under. The project's last section is followed
        // by its worktrees that have no chats.
        // Each section's chain of drawn groups, itself first: a worktree's
        // is worktree, device, project.
        let section_chains: Vec<Vec<String>> = sections
            .iter()
            .map(|(group, _)| {
                let mut chain: Vec<String> = group.iter().map(|(key, _)| key.clone()).collect();
                while let Some(parent) = chain
                    .last()
                    .filter(|key| nested_groups.contains(*key))
                    .and_then(|key| worktree_parents.get(key))
                {
                    chain.push(parent.clone());
                }
                chain
            })
            .collect();
        let section_roots: Vec<Option<String>> =
            section_chains.iter().map(|chain| chain.last().cloned()).collect();
        // The Projects sidebar's device group each section sits in (itself
        // or its worktree's), where that device's unopened worktrees follow.
        // Without devices, its project's.
        let devices = self.settings.sidebar_show_devices;
        let section_devices: Vec<Option<String>> = section_chains
            .iter()
            .map(|chain| match devices {
                true => (chain.len() >= 2).then(|| chain[chain.len() - 2].clone()),
                false => chain.last().cloned(),
            })
            .collect();
        // Device groups with another device of their project after them:
        // the tree line runs on past their worktrees.
        let devices_continued: HashSet<String> = section_chains
            .iter()
            .enumerate()
            .filter(|(_, chain)| devices && chain.len() == 2)
            .filter(|(ix, chain)| {
                section_chains[ix + 1..]
                    .iter()
                    .any(|later| later.len() == 2 && later[1] == chain[1])
            })
            .map(|(_, chain)| chain[0].clone())
            .collect();
        // Each project-on-a-device's checkout, for its device row.
        let device_spaces: HashMap<String, commutator_proto::Space> = self
            .state
            .read(cx)
            .spaces
            .iter()
            .map(|space| {
                (
                    sidebar_device_group_key(
                        &commutator_proto::view::project_key(space),
                        &space.device_id,
                    ),
                    space.clone(),
                )
            })
            .collect();
        // A project row stands for its devices' own checkouts' chats: its
        // status, and the latest one a click opens.
        let mut device_rows: HashMap<String, Vec<ActiveChatRow>> = HashMap::new();
        if self.settings.sidebar_view == SidebarView::Projects && devices {
            for (chain, (_, rows)) in section_chains.iter().zip(&sections) {
                if chain.len() == 2 {
                    device_rows
                        .entry(chain[1].clone())
                        .or_default()
                        .extend(rows.iter().cloned());
                }
            }
        }
        // Each project's space, this device's checkout first: a project row
        // with no chat of its own takes its icon, menu and new chats from it.
        let project_spaces: HashMap<String, commutator_proto::Space> = {
            let state = self.state.read(cx);
            state
                .spaces
                .iter()
                .filter_map(|space| {
                    let first = state.project_members(space).into_iter().next()?;
                    Some((commutator_proto::view::project_key(space), first.clone()))
                })
                .collect()
        };
        // Project rows that share a name: each says where it lives.
        let project_suffixes: HashMap<String, String> = {
            let state = self.state.read(cx);
            let roots: Vec<(&String, &String, &commutator_proto::Space)> = sections
                .iter()
                .zip(&section_chains)
                .filter(|(_, chain)| chain.len() <= 1)
                .filter_map(|((group, _), _)| {
                    let (key, label) = group.as_ref()?;
                    Some((key, label, project_spaces.get(key)?))
                })
                .collect();
            let named: Vec<_> =
                roots.iter().map(|(_, label, space)| (label.as_str(), *space)).collect();
            roots
                .iter()
                .filter_map(|(key, label, space)| {
                    Some(((*key).clone(), project_suffix(&named, label, space, state)?))
                })
                .collect()
        };
        // A folded outer group counts the chats of the groups nested in it.
        let mut nested_counts: HashMap<String, usize> = HashMap::new();
        for (group, rows) in &sections {
            if let Some((key, _)) = group
                && nested_groups.contains(key)
                && let Some(parent) = worktree_parents.get(key)
            {
                *nested_counts.entry(parent.clone()).or_default() += rows.len();
            }
        }
        let organization = self.sidebar_organization();
        let two_level = matches!(
            organization,
            SidebarOrganization::ProjectThenDevice | SidebarOrganization::DeviceThenProject
        );
        // Nested groups with a sibling after them: their tree line runs on
        // past their chats to the next one's header.
        let continued: HashSet<String> = sections
            .iter()
            .zip(sections.iter().skip(1))
            .filter_map(|((group, _), (next, _))| {
                let key = &group.as_ref()?.0;
                let parent = worktree_parents.get(key)?;
                (worktree_parents.get(&next.as_ref()?.0) == Some(parent)).then(|| key.clone())
            })
            .collect();
        let tree_line = theme.text_muted.opacity(0.25);
        // Projects sidebar: whether the next device row is its project's
        // first, and the next worktree row its device's.
        let mut device_first = true;
        let mut tree_first = true;
        let mut slot = 0usize;
        let mut rendered = Vec::new();
        let mut moving_row = None;
        for (section_ix, (group, rows)) in sections.into_iter().enumerate() {
            // Under a folded outer group, a nested one is hidden whole.
            if two_level
                && let Some((key, _)) = group.as_ref()
                && nested_groups.contains(key)
                && worktree_parents.get(key).is_some_and(|parent| {
                    self.sidebar_collapsed_groups
                        .contains(&self.sidebar_group_collapse_key(parent))
                })
            {
                continue;
            }
            let pinned_group = slot < pinned_count;
            let drag_group = if pinned_group {
                "pinned".to_owned()
            } else {
                group
                    .as_ref()
                    .map_or_else(|| "regular".to_owned(), |(key, _)| format!("regular:{key}"))
            };
            // A project group wears the project icon on its header instead
            // of repeating it on every row.
            let project_group = (two_level
                || matches!(
                    organization,
                    SidebarOrganization::ByProject | SidebarOrganization::ByWorktree
                ))
                && group.is_some();
            let project_space = group
                .as_ref()
                .and_then(|(key, _)| project_spaces.get(key))
                .cloned();
            // The rows are drawn (and moved) below; the header still asks
            // after the first one's device and checkout.
            let first_chat = rows.first().map(|row| row.chat.clone());
            let header_icon_chat = (project_group && self.settings.sidebar_show_project_icon)
                .then(|| rows.first().map(|row| row.chat.id.clone()))
                .flatten();
            // The Projects sidebar lists projects and worktrees only; their
            // chats are tabs above the conversation.
            if self.settings.sidebar_view == SidebarView::Projects && project_group && !pinned_group
            {
                if let Some((key, label)) = group.as_ref() {
                    // 0 a project, 1 a device holding it, 2 a worktree there.
                    let depth = match section_chains[section_ix].len() {
                        0 | 1 => 0,
                        2 if !devices => 2,
                        len => len - 1,
                    };
                    let root = section_roots[section_ix].clone().unwrap_or_else(|| key.clone());
                    let folded = self
                        .sidebar_collapsed_groups
                        .contains(&self.sidebar_group_collapse_key(&root));
                    if depth > 0 && folded {
                        continue; // under its folded project
                    }
                    // Worktrees with no chats have no section, but fold too.
                    let has_children = closed_worktrees.contains_key(key)
                        || section_roots
                            .iter()
                            .filter(|r| r.as_deref() == Some(key.as_str()))
                            .count()
                            > 1;
                    // Tree lines: whether this row is the first under its
                    // parent, and whether its device's line runs on past it.
                    let first = match depth {
                        1 => std::mem::replace(&mut device_first, false),
                        2 => std::mem::replace(&mut tree_first, false),
                        _ => true,
                    };
                    match depth {
                        0 => (device_first, tree_first) = (true, true),
                        1 => tree_first = true,
                        _ => {}
                    }
                    let line_through = section_devices[section_ix]
                        .as_ref()
                        .is_some_and(|device| devices_continued.contains(device));
                    let (rows, space, selected) = match depth {
                        // A project stands for its devices' chats, lit only
                        // while folded (a device row is lit instead).
                        0 if devices => (
                            device_rows.remove(key).unwrap_or_default(),
                            project_space,
                            selected.as_deref().filter(|_| folded),
                        ),
                        0 => (rows, project_space, selected.as_deref()),
                        1 => (rows, device_spaces.get(key).cloned(), selected.as_deref()),
                        _ => (rows, project_space, selected.as_deref()),
                    };
                    let device_label = (depth == 1)
                        .then(|| space.as_ref())
                        .flatten()
                        .map(|space| {
                            self.state
                                .read(cx)
                                .device_name(&space.device_id)
                                .unwrap_or("Unknown device")
                                .to_string()
                        });
                    let label = match project_suffixes.get(key).filter(|_| depth == 0) {
                        Some(suffix) => format!("{label} · {suffix}"),
                        None => label.clone(),
                    };
                    let row = self.render_project_tree_row(
                        key,
                        device_label.as_deref().unwrap_or(&label),
                        &rows,
                        depth,
                        first,
                        line_through,
                        (depth == 0 && has_children).then_some(!folded),
                        header_icon_chat.filter(|_| depth == 0),
                        space,
                        selected,
                        Some(&project_order),
                        theme,
                        cx,
                    );
                    rendered.push(row);
                    self.push_closed_worktrees(
                        &mut rendered,
                        section_ix,
                        &section_roots,
                        &section_devices,
                        &devices_continued,
                        &mut closed_worktrees,
                        &mut tree_first,
                        theme,
                        cx,
                    );
                    continue;
                }
            }
            let mut rendered_rows = Vec::with_capacity(rows.len());
            for (group_index, row) in rows.into_iter().enumerate() {
                let ActiveChatRow {
                    status,
                    chat,
                    folder,
                    branch,
                    change_request,
                    group: _,
                } = row;
                let time_ago: SharedString =
                    format_time_ago(chat.last_message_at.unwrap_or(chat.created_at), now).into();
                let is_selected = selected.as_deref() == Some(chat.id.as_str());
                let harness = self
                    .settings
                    .sidebar_show_harness
                    .then(|| chat.config.as_ref().map(|c| c.harness))
                    .flatten();
                let height = sidebar_row_height(
                    self.settings.sidebar_compact,
                    self.settings.sidebar_show_project_label,
                    branch.is_some(),
                    change_request.is_some(),
                );
                // Only rows a jump slot can reach wear a chip; row 10 onward
                // keeps its time-ago.
                let jump_slot = visible_slots.get(&chat.id).copied();
                let jump_label: Option<SharedString> = if jump_hints && let Some(slot) = jump_slot {
                    let combo = keymap.get(ShortcutId::JumpSession(slot));
                    (slot < JUMP_SLOTS && !combo.is_empty()).then(|| badge_combo(combo).into())
                } else {
                    None
                };
                let drag = (self.pinned_open || slot >= pinned_count)
                    .then(|| {
                        profile_key.as_ref().map(|profile_key| SidebarSessionDrag {
                            chat_id: chat.id.clone(),
                            visible_ids: visible_pinned_ids.clone(),
                            filter: filter.clone(),
                            profile_key: profile_key.clone(),
                        })
                    })
                    .flatten();
                slot += 1;
                let origin = self
                    .sidebar_session_transfer
                    .as_ref()
                    .filter(|drag| drag.payload.chat_id == chat.id)
                    .map(|drag| drag.origin.clone())
                    .or_else(|| {
                        self.sidebar_session_return
                            .as_ref()
                            .filter(|returning| returning.transfer.payload.chat_id == chat.id)
                            .map(|returning| returning.transfer.origin.clone())
                    });
                let is_moving = origin.is_some();
                let removed = self
                    .sidebar_session_transfer
                    .as_ref()
                    .or_else(|| {
                        self.sidebar_session_return
                            .as_ref()
                            .map(|state| &state.transfer)
                    })
                    .filter(|drag| drag.payload.chat_id == chat.id)
                    .map_or(0.0, |drag| drag.collapsed_height);
                let slot_height = height - removed;
                let element = self.render_chat_row(
                    chat.id.clone(),
                    transcript::single_line(
                        &chat.title.clone().unwrap_or_else(|| "New session".into()),
                    )
                    .into(),
                    time_ago,
                    folder.into(),
                    branch.map(SharedString::from),
                    change_request,
                    harness,
                    status,
                    is_selected,
                    false,
                    is_moving,
                    if is_moving { None } else { drag },
                    jump_label,
                    self.settings.sidebar_show_project_icon && !project_group,
                    None,
                    theme,
                    cx,
                );
                // The source slot shrinks when its vacancy moves across sections.
                // Its zero-height anchor still tracks the live activity position.
                let element = if let Some(origin) = origin {
                    moving_row = Some((element, height));
                    div()
                        .child(div().h(px(slot_height.max(0.0))))
                        .on_children_prepainted(move |bounds, _, _| {
                            if let Some(bounds) = bounds.first() {
                                origin.set(bounds.origin);
                            }
                        })
                        .into_any_element()
                } else {
                    self.render_sidebar_gap_row(element, &chat.id, &drag_group, group_index)
                };
                // The hit region stays at the natural slot while its content slides;
                // preview movement must not move its own insertion thresholds.
                let target_group = drag_group.clone();
                let element = div()
                    .id(SharedString::from(format!("session-slot-{}", chat.id)))
                    .debug_selector({
                        let id = chat.id.clone();
                        move || format!("session-slot-{id}")
                    })
                    .h(px(slot_height.max(0.0)))
                    .mb(px(slot_height.min(0.0)))
                    .flex_none()
                    .child(element)
                    .on_drag_move::<SidebarSessionDrag>(cx.listener(
                        move |this, event: &gpui::DragMoveEvent<SidebarSessionDrag>, _, cx| {
                            if !event.bounds.contains(&event.event.position)
                                || !this.sidebar_scroll.bounds().contains(&event.event.position)
                            {
                                return;
                            }
                            let scroll_top = -f32::from(this.sidebar_scroll.offset().y);
                            let viewport_top = this.sidebar_scroll.bounds().top();
                            let Some(drag) = this.sidebar_session_transfer.as_mut() else {
                                return;
                            };
                            let after = event.event.position.y >= event.bounds.center().y;
                            let index = group_index + usize::from(after);
                            let mut top = f32::from(
                                if after {
                                    event.bounds.bottom() + px(SIDEBAR_LIST_GAP)
                                } else {
                                    event.bounds.top()
                                } - viewport_top,
                            ) + scroll_top;
                            if drag.source_group == target_group && index > drag.source_index {
                                top -= drag.row_height + SIDEBAR_LIST_GAP - drag.collapsed_height;
                            }
                            drag.preview = Some(SidebarSessionGap {
                                group: target_group.clone(),
                                index,
                                pinned: pinned_group,
                                top,
                            });
                            cx.notify();
                        },
                    ))
                    .into_any_element();
                rendered_rows.push((format!("c:{}", chat.id), slot_height, element));
            }

            let Some((key, label)) = group else {
                rendered.extend(rendered_rows);
                if !pinned_group {
                    let extra = self.sidebar_transfer_extra_gap(&drag_group);
                    if extra > 0.0 {
                        rendered.push((
                            format!("gap:{drag_group}"),
                            extra - SIDEBAR_LIST_GAP,
                            div()
                                .flex_none()
                                .h(px((extra - SIDEBAR_LIST_GAP).max(0.0)))
                                .mb(px((extra - SIDEBAR_LIST_GAP).min(0.0)))
                                .into_any_element(),
                        ));
                    }
                }
                continue;
            };
            let collapse_key = self.sidebar_group_collapse_key(&key);
            let motion_key = format!("group:{collapse_key}");
            let collapsed = self.sidebar_collapsed_groups.contains(&collapse_key);
            let row_count = rendered_rows.len();
            let extra_gap = self.sidebar_transfer_extra_gap(&drag_group);
            let body_height = SIDEBAR_DISCLOSURE_BODY_INSET
                + extra_gap
                + rendered_rows
                    .iter()
                    .map(|(_, height, _)| *height)
                    .sum::<f32>()
                + SIDEBAR_LIST_GAP * row_count.saturating_sub(1) as f32;
            self.begin_queued_sidebar_reveal(&motion_key, !collapsed, body_height);
            // A nested group in two levels hangs off its outer group's icon
            // by a tree line, and its chats off its own.
            let tree = two_level && nested_groups.contains(&key);
            // Down to the last chat's middle, in the body's coordinates.
            let last_row_middle = rendered_rows.last().map(|(_, last, _)| {
                SIDEBAR_DISCLOSURE_BODY_INSET
                    + rendered_rows
                        .iter()
                        .map(|(_, height, _)| height + SIDEBAR_LIST_GAP)
                        .sum::<f32>()
                    - SIDEBAR_LIST_GAP
                    - last / 2.0
            });
            let body = div()
                .w_full()
                .relative()
                .flex()
                .flex_col()
                .pt(px(SIDEBAR_DISCLOSURE_BODY_INSET))
                .gap(px(SIDEBAR_LIST_GAP))
                .when(tree, |el| el.pl(px(SIDEBAR_TREE_INDENT)))
                .when_some(last_row_middle.filter(|_| tree), |el, bottom| {
                    el.child(tree_elbow(0.0, bottom, SIDEBAR_TREE_INDENT + 2.0, tree_line))
                })
                .children(rendered_rows.into_iter().map(|(_, _, row)| row))
                .when(extra_gap > 0.0, |el| {
                    el.child(
                        div()
                            .flex_none()
                            .h(px((extra_gap - SIDEBAR_LIST_GAP).max(0.0)))
                            .mb(px((extra_gap - SIDEBAR_LIST_GAP).min(0.0))),
                    )
                });
            let nested = nested_groups.contains(&key);
            let worktree = nested && organization == SidebarOrganization::ByWorktree;
            // In two levels, a device's header: the outer one devices-first,
            // the nested one projects-first.
            let device_header = match organization {
                SidebarOrganization::ProjectThenDevice => nested,
                SidebarOrganization::DeviceThenProject => !nested,
                _ => false,
            };
            let visible_label: SharedString = if worktree {
                label
                    .rsplit(" / ")
                    .next()
                    .unwrap_or(&label)
                    .to_string()
                    .into()
            } else {
                label.into()
            };
            let chevron = self.sidebar_disclosure_chevron(&motion_key, !collapsed, theme);
            let toggle_key = collapse_key.clone();
            let toggle_motion_key = motion_key.clone();
            let group_icon = if worktree || device_header {
                let glyph = if worktree {
                    icons::WORKTREE
                } else {
                    let state = self.state.read(cx);
                    let device_id = if nested {
                        first_chat.as_ref().map(|chat| chat.device_id.as_str())
                    } else {
                        Some(key.as_str())
                    };
                    state
                        .devices
                        .iter()
                        .find(|device| Some(device.id.as_str()) == device_id)
                        .map_or(icons::LAPTOP, |device| device_glyph(&device.platform))
                };
                Some(
                    icon(glyph)
                        .size(px(SIDEBAR_ACTIVE_HARNESS_ICON_SIZE))
                        .text_color(sidebar_header_glyph(theme))
                        .into_any_element(),
                )
            } else {
                match (header_icon_chat, project_space.as_ref()) {
                    (Some(chat_id), _) => Some(self.render_project_group_icon(
                        &chat_id,
                        SIDEBAR_ACTIVE_HARNESS_ICON_SIZE,
                        cx,
                    )),
                    // An outer project with no chat of its own.
                    (None, Some(space)) if project_group && self.settings.sidebar_show_project_icon => {
                        Some(self.render_space_icon(space, SIDEBAR_ACTIVE_HARNESS_ICON_SIZE, cx))
                    }
                    _ => None,
                }
            };
            // A real project's group gets a hover-revealed `+` that opens a new
            // chat homed on it — on this device's checkout when it has one
            // (the project picker's local-first order), never silently on a
            // possibly offline machine just because it cloned first. The
            // device chip still switches among the repository's checkouts.
            let group_name = SharedString::from(format!("sidebar-group-hover-{collapse_key}"));
            let group_space = {
                let state = self.state.read(cx);
                if two_level && nested {
                    // A project on one device: that checkout.
                    first_chat
                        .as_ref()
                        .and_then(|chat| state.space_for_chat(chat))
                        .map(|space| space.id.clone())
                } else if organization == SidebarOrganization::ByProject
                    || (organization == SidebarOrganization::ProjectThenDevice && !nested)
                {
                    state
                        .spaces
                        .iter()
                        .find(|space| commutator_proto::view::project_key(space) == key)
                        .and_then(|space| state.project_members(space).first().map(|m| m.id.clone()))
                } else {
                    None
                }
            };
            let new_chat_button = group_space.map(|project| {
                div()
                    .id(SharedString::from(format!(
                        "sidebar-group-new-chat-{collapse_key}"
                    )))
                    .size(px(20.0))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.0))
                    .cursor_pointer()
                    .role(gpui::Role::Button)
                    .aria_label("New chat in project")
                    .opacity(0.0)
                    .group_hover(group_name.clone(), |style| style.opacity(1.0))
                    .hover(|el| el.bg(theme.glass_hover()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.open_new_session(Some(project.clone()), cx);
                    }))
                    .tooltip(crate::settings::widgets::text_tooltip_above(
                        "New chat in project",
                    ))
                    .child(
                        icon(icons::PLUS)
                            .size(px(14.0))
                            .text_color(sidebar_header_glyph(theme)),
                    )
                    .into_any_element()
            });
            let header =
                sidebar_disclosure_header(
                    theme,
                    group_icon,
                    visible_label,
                    collapsed.then_some(row_count + nested_counts.get(&key).copied().unwrap_or(0)),
                    new_chat_button,
                    chevron,
                )
                    .group(group_name)
                .id(SharedString::from(format!("sidebar-group-{collapse_key}")))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let was_open = !this.sidebar_collapsed_groups.contains(&toggle_key);
                    this.begin_sidebar_disclosure_motion(
                        &toggle_motion_key,
                        if was_open { body_height } else { 0.0 },
                        if was_open { 0.0 } else { body_height },
                    );
                    if was_open {
                        this.sidebar_collapsed_groups.insert(toggle_key.clone());
                    } else {
                        this.sidebar_collapsed_groups.remove(&toggle_key);
                    }
                    cx.notify();
                }));
            let body = self.render_sidebar_disclosure_body(
                &motion_key,
                !collapsed,
                body_height,
                body.into_any_element(),
            );
            // A nested group in two levels sits right under its outer one.
            let section_gap = if tree { 0.0 } else { SIDEBAR_SECTION_GAP };
            let height = SIDEBAR_DISCLOSURE_SECTION_HEIGHT - SIDEBAR_SECTION_GAP
                + section_gap
                + if collapsed { 0.0 } else { body_height };
            let element = div()
                .w_full()
                .flex()
                .flex_col()
                .pt(px(section_gap))
                .when(nested && !tree, |el| el.pl(px(SIDEBAR_WORKTREE_INDENT)))
                .when(tree, |el| {
                    let header_middle = SIDEBAR_DISCLOSURE_HEADER_HEIGHT / 2.0;
                    let header_bottom = SIDEBAR_DISCLOSURE_HEADER_HEIGHT;
                    // From under the outer header's icon, round into this
                    // header just short of its icon.
                    el.relative()
                        .pl(px(SIDEBAR_TREE_INDENT))
                        .child(tree_elbow(
                            -SIDEBAR_TREE_RISE,
                            header_middle,
                            SIDEBAR_TREE_INDENT + Theme::SPACE_SM - 3.0,
                            tree_line,
                        ))
                        .when(continued.contains(&key), |el| {
                            el.child(tree_stem(header_middle, None, tree_line))
                        })
                        // Under this header's icon, down to its body.
                        .when(!collapsed && row_count > 0, |el| {
                            el.child(
                                div().absolute().left(px(SIDEBAR_TREE_INDENT)).top_0().size_full().child(
                                    tree_stem(
                                        header_middle + SIDEBAR_TREE_ICON_GAP,
                                        Some(header_bottom - header_middle - SIDEBAR_TREE_ICON_GAP),
                                        tree_line,
                                    ),
                                ),
                            )
                        })
                })
                .child(header)
                .child(body)
                .into_any_element();
            rendered.push((format!("g:{collapse_key}"), height, element));
            self.push_closed_worktrees(
                &mut rendered,
                section_ix,
                &section_roots,
                &section_devices,
                &devices_continued,
                &mut closed_worktrees,
                &mut tree_first,
                theme,
                cx,
            );
        }
        let rendered = if self.settings.sidebar_view == SidebarView::Projects {
            self.reorder_project_rows(rendered, &project_order, theme, cx)
        } else {
            rendered
        };
        SidebarSessionRows {
            regular_count: base_ids.len().saturating_sub(pinned_count + working_count),
            rows: rendered,
            pinned_count,
            moving_row,
        }
    }

    pub(super) fn render_pinned_section(
        &mut self,
        items: Vec<AnyElement>,
        body_height: f32,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = self.pinned_open;
        self.begin_queued_sidebar_reveal("pinned", open, body_height);
        let count = (!open).then_some(items.len());
        let chevron = self.sidebar_disclosure_chevron("pinned", open, theme);
        let header = sidebar_disclosure_header(theme, None, "Pinned".into(), count, None, chevron)
            .id("pinned-toggle")
            .debug_selector(|| "pinned-toggle".into())
            .on_drag_move::<SidebarSessionDrag>(cx.listener(
                |this, event: &gpui::DragMoveEvent<SidebarSessionDrag>, _, _| {
                    if !event.bounds.contains(&event.event.position)
                        || !this.sidebar_scroll.bounds().contains(&event.event.position)
                    {
                        return;
                    }
                    let top = f32::from(event.bounds.bottom() - this.sidebar_scroll.bounds().top())
                        + SIDEBAR_DISCLOSURE_BODY_INSET
                        - f32::from(this.sidebar_scroll.offset().y);
                    if let Some(drag) = this.sidebar_session_transfer.as_mut() {
                        drag.preview = Some(SidebarSessionGap {
                            group: "pinned".into(),
                            index: 0,
                            pinned: true,
                            top,
                        });
                    }
                },
            ))
            .on_drop::<SidebarSessionDrag>(cx.listener(|this, payload, _, cx| {
                this.finish_sidebar_session_transfer(payload, SidebarSessionDrop::Pinned(0), cx);
            }))
            .on_click(cx.listener(move |this, _, _, cx| {
                let was_open = this.pinned_open;
                this.cancel_pinned_session_drag(cx);
                this.begin_sidebar_disclosure_motion(
                    "pinned",
                    if was_open { body_height } else { 0.0 },
                    if was_open { 0.0 } else { body_height },
                );
                this.pinned_open = !was_open;
                // The disclosure owns this movement; avoid a second FLIP
                // animation on the regular sessions below it.
                this.sidebar_prev_order.clear();
                this.sidebar_resort.clear();
                this.sidebar_new_keys.clear();
                cx.notify();
            }));
        let content = div()
            .pt(px(SIDEBAR_DISCLOSURE_BODY_INSET))
            .child(Self::render_pinned_session_group(
                items,
                self.sidebar_transfer_extra_gap("pinned"),
                cx,
            ))
            .into_any_element();
        let body = self.render_sidebar_disclosure_body("pinned", open, body_height, content);
        div()
            .id("sidebar-pinned-section")
            .debug_selector(|| "sidebar-pinned-section".into())
            .flex()
            .flex_col()
            .child(header)
            .child(body)
            .into_any_element()
    }

    pub(super) fn render_sessions_section(
        &mut self,
        content: AnyElement,
        body_height: f32,
        count: usize,
        follows_pinned: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.sidebar_organization() != SidebarOrganization::InOneList {
            return content;
        }
        let open = self.sessions_open;
        self.begin_queued_sidebar_reveal("sessions", open, body_height);
        let chevron = self.sidebar_disclosure_chevron("sessions", open, theme);
        let header = sidebar_disclosure_header(
            theme,
            None,
            "Activity".into(),
            (!open).then_some(count),
            None,
            chevron,
        )
            .id("sessions-toggle")
            .debug_selector(|| "sessions-toggle".into())
            .on_drag_move::<SidebarSessionDrag>(cx.listener(
                |this, event: &gpui::DragMoveEvent<SidebarSessionDrag>, _, _| {
                    if event.bounds.contains(&event.event.position) {
                        let top = f32::from(
                            event.bounds.bottom()
                                - this.sidebar_scroll.bounds().top()
                                - this.sidebar_scroll.offset().y,
                        ) + SIDEBAR_DISCLOSURE_BODY_INSET;
                        if let Some(drag) = this.sidebar_session_transfer.as_mut() {
                            drag.preview = Some(SidebarSessionGap {
                                group: "regular".into(),
                                index: 0,
                                pinned: false,
                                top,
                            });
                        }
                    }
                },
            ))
            .on_drop::<SidebarSessionDrag>(cx.listener(|this, payload, _, cx| {
                this.finish_sidebar_session_transfer(payload, SidebarSessionDrop::Regular, cx);
            }))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.cancel_sidebar_session_transfer(cx);
                let was_open = this.sessions_open;
                this.begin_sidebar_disclosure_motion(
                    "sessions",
                    if was_open { body_height } else { 0.0 },
                    if was_open { 0.0 } else { body_height },
                );
                this.sessions_open = !was_open;
                this.sidebar_prev_order.clear();
                this.sidebar_resort.clear();
                this.sidebar_new_keys.clear();
                cx.notify();
            }));
        let content = div()
            .pt(px(SIDEBAR_DISCLOSURE_BODY_INSET))
            .child(content)
            .into_any_element();
        let body = self.render_sidebar_disclosure_body("sessions", open, body_height, content);
        div()
            .id("sidebar-sessions-section")
            .debug_selector(|| "sidebar-sessions-section".into())
            .flex()
            .flex_col()
            .pt(px(if follows_pinned {
                SIDEBAR_SECTION_GAP
            } else {
                0.0
            }))
            .child(header)
            .child(body)
            .into_any_element()
    }

    /// The Archived shelf's chats under the project filter, in sidebar order.
    fn archived_sidebar_chats(&self, cx: &App) -> Vec<commutator_proto::Chat> {
        let state = self.state.read(cx);
        let in_filter = state.project_filter(self.settings.space_filter.as_deref());
        let mut rows: Vec<commutator_proto::Chat> = state
            .chats
            .iter()
            // Spawned children stay out of the Archived section too — the
            // same top-level rule as `visible_chats`.
            .filter(|c| c.archived && c.is_top_level())
            .filter(|chat| in_filter(chat))
            .cloned()
            .collect();
        rows.sort_by(|left, right| compare_sidebar_chats(self.settings.sidebar_sort, left, right));
        rows
    }

    /// Archived sessions share active-row data and layout, with a restore action.
    /// The shelf starts with ten sessions and pages by 25.
    pub(super) fn render_archived_section(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.settings.sidebar_show_archived {
            return None;
        }
        const INITIAL: usize = ARCHIVED_INITIAL_ROWS;
        const PAGE: usize = ARCHIVED_PAGE_ROWS;
        let now = Utc::now();
        let rows = self.archived_sidebar_chats(cx);
        if rows.is_empty() {
            return None;
        }
        let rows: Vec<_> = {
            let state = self.state.read(cx);
            rows.into_iter()
                .map(|chat| {
                    self.sidebar_chat_data(state.display_status_for(&chat, now), chat, state)
                })
                .collect()
        };
        let total = rows.len();
        let open = self.archived_open;
        let shown = self.archived_shown.max(INITIAL);
        let visible_count = total.min(shown);
        let has_more = total > shown;
        // "Show more" matches the row slot: compact rows are 29px, so the
        // button shrinks with them instead of towering over the list.
        let more_height = if self.settings.sidebar_compact {
            super::sidebar_row_height(true, true, false, false)
        } else {
            36.0
        };
        let body_height = SIDEBAR_DISCLOSURE_BODY_INSET
            + rows
                .iter()
                .take(shown)
                .map(|row| {
                    sidebar_row_height(
                        self.settings.sidebar_compact,
                        self.settings.sidebar_show_project_label,
                        row.branch.is_some(),
                        row.change_request.is_some(),
                    )
                })
                .sum::<f32>()
            + visible_count.saturating_sub(1) as f32 * SIDEBAR_LIST_GAP
            + if has_more {
                more_height + SIDEBAR_LIST_GAP
            } else {
                0.0
            };
        self.begin_queued_sidebar_reveal("archived", open, body_height);
        // Match Pinned: a muted label with a right-aligned disclosure chevron.
        // The count only shows while collapsed.
        let chevron = self.sidebar_disclosure_chevron("archived", open, theme);
        let header = sidebar_disclosure_header(
            theme,
            None,
            "Archived".into(),
            (!open).then_some(total),
            None,
            chevron,
        )
            .id("archived-toggle")
            .debug_selector(|| "archived-toggle".into())
            .on_click(cx.listener(move |this, _, _, cx| {
                let was_open = this.archived_open;
                this.begin_sidebar_disclosure_motion(
                    "archived",
                    if was_open { body_height } else { 0.0 },
                    if was_open { 0.0 } else { body_height },
                );
                this.archived_open = !was_open;
                this.archived_shown = INITIAL;
                cx.notify();
            }));
        let section = div().flex().flex_col().child(header);
        let body = {
            let selected = self.state.read(cx).selected_chat.clone();
            let mut list = div()
                .flex()
                .flex_col()
                .pt(px(SIDEBAR_DISCLOSURE_BODY_INSET))
                .gap(px(SIDEBAR_LIST_GAP));
            for row in rows.into_iter().take(shown) {
                let chat = row.chat;
                let is_selected = selected.as_deref() == Some(chat.id.as_str());
                let harness = self
                    .settings
                    .sidebar_show_harness
                    .then(|| chat.config.as_ref().map(|c| c.harness))
                    .flatten();
                list = list.child(
                    self.render_chat_row(
                        chat.id.clone(),
                        transcript::single_line(
                            &chat.title.clone().unwrap_or_else(|| "New session".into()),
                        )
                        .into(),
                        format_time_ago(chat.last_message_at.unwrap_or(chat.created_at), now)
                            .into(),
                        row.folder.into(),
                        row.branch.map(SharedString::from),
                        row.change_request,
                        harness,
                        row.status,
                        is_selected,
                        true,
                        false,
                        None,
                        None,
                        self.settings.sidebar_show_project_icon,
                        None,
                        theme,
                        cx,
                    ),
                );
            }
            let mut body = div().w_full().flex().flex_col().child(list);
            if has_more {
                let remaining = (total - shown).min(PAGE);
                body = body.child(
                    div()
                        .id("archived-more")
                        // Sits outside the rows' gapped column — match the
                        // list's 2px row gap or it fuses with the last row.
                        .mt(px(2.0))
                        .h(px(more_height))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .px(px(Theme::SPACE_SM))
                        .rounded(px(6.0))
                        .text_size(crate::typography::ui_rems(13.0))
                        .text_color(theme.text_muted.opacity(0.55))
                        .cursor_pointer()
                        .hover(|s| s.bg(theme.glass_hover()).text_color(theme.text))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.archived_shown = this.archived_shown.max(INITIAL) + PAGE;
                            cx.notify();
                        }))
                        .child(
                            crate::icons::icon(crate::icons::PLUS)
                                .size(px(14.0))
                                .flex_none(),
                        )
                        .child(SharedString::from(format!("Show {remaining} more"))),
                );
            }
            body.into_any_element()
        };
        let body = self.render_sidebar_disclosure_body("archived", open, body_height, body);
        // The active list already provides the spacing above Archived.
        let section = section.child(body);
        Some(section.into_any_element())
    }

    /// The Asleep shelf's chats under the project filter, soonest to wake first.
    fn asleep_sidebar_chats(
        &self,
        now: chrono::DateTime<Utc>,
        cx: &App,
    ) -> Vec<(ChatIndicator, commutator_proto::Chat, chrono::DateTime<Utc>)> {
        self.state
            .read(cx)
            .asleep_chats(now, self.settings.space_filter.as_deref())
            .into_iter()
            .map(|(status, chat, until)| (status, chat.clone(), until))
            .collect()
    }

    /// Chats put to sleep, out of the list until they wake (or ask for the
    /// person): a folded shelf like Archived, each row's corner saying how soon.
    pub(super) fn render_asleep_section(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.settings.sidebar_show_asleep {
            return None;
        }
        let now = Utc::now();
        let rows = self.asleep_sidebar_chats(now, cx);
        if rows.is_empty() {
            return None;
        }
        let rows: Vec<_> = {
            let state = self.state.read(cx);
            rows.into_iter()
                .map(|(status, chat, until)| (self.sidebar_chat_data(status, chat, state), until))
                .collect()
        };
        let total = rows.len();
        let open = self.asleep_open;
        let body_height = SIDEBAR_DISCLOSURE_BODY_INSET
            + rows
                .iter()
                .map(|(row, _)| {
                    sidebar_row_height(
                        self.settings.sidebar_compact,
                        self.settings.sidebar_show_project_label,
                        row.branch.is_some(),
                        row.change_request.is_some(),
                    )
                })
                .sum::<f32>()
            + total.saturating_sub(1) as f32 * SIDEBAR_LIST_GAP;
        self.begin_queued_sidebar_reveal("asleep", open, body_height);
        let chevron = self.sidebar_disclosure_chevron("asleep", open, theme);
        let header = sidebar_disclosure_header(
            theme,
            None,
            "Asleep".into(),
            (!open).then_some(total),
            None,
            chevron,
        )
        .id("asleep-toggle")
        .debug_selector(|| "asleep-toggle".into())
        .on_click(cx.listener(move |this, _, _, cx| {
            let was_open = this.asleep_open;
            this.begin_sidebar_disclosure_motion(
                "asleep",
                if was_open { body_height } else { 0.0 },
                if was_open { 0.0 } else { body_height },
            );
            this.asleep_open = !was_open;
            cx.notify();
        }));
        let selected = self.state.read(cx).selected_chat.clone();
        let mut list = div()
            .flex()
            .flex_col()
            .pt(px(SIDEBAR_DISCLOSURE_BODY_INSET))
            .gap(px(SIDEBAR_LIST_GAP));
        for (row, until) in rows {
            let chat = row.chat;
            let harness = self
                .settings
                .sidebar_show_harness
                .then(|| chat.config.as_ref().map(|c| c.harness))
                .flatten();
            list = list.child(self.render_chat_row(
                chat.id.clone(),
                transcript::single_line(&chat.title.clone().unwrap_or_else(|| "New session".into()))
                    .into(),
                super::sleep::wakes_in(until, now).into(),
                row.folder.into(),
                row.branch.map(SharedString::from),
                row.change_request,
                harness,
                row.status,
                selected.as_deref() == Some(chat.id.as_str()),
                false,
                false,
                None,
                None,
                self.settings.sidebar_show_project_icon,
                None,
                theme,
                cx,
            ));
        }
        let body = div().w_full().flex().flex_col().child(list).into_any_element();
        let body = self.render_sidebar_disclosure_body("asleep", open, body_height, body);
        Some(div().flex().flex_col().child(header).child(body).into_any_element())
    }

    // ---- add-space flow ----

    pub(super) fn open_add_space_on_device(&mut self, device_id: &str, cx: &mut Context<Self>) {
        let device = self
            .state
            .read(cx)
            .devices
            .iter()
            .find(|device| device.id == device_id)
            .cloned();
        self.open_add_space(cx);
        if let Some(device) = device {
            self.add_space_pick_device(device, cx);
        }
    }

    pub(super) fn open_add_space(&mut self, cx: &mut Context<Self>) {
        self.release_home_folder_search(cx);
        self.command_palette = None;
        self.project_crumb_menu = popover::Popup::default();
        // "PaletteSearch" context: navigation keys stay unbound so ↑↓/←/→/⏎
        // bubble to the palette frame (`add_space_key`) instead of moving the
        // text caret — Enter and ⌘Enter are both handled there.
        let search =
            cx.new(|cx| ComposerInput::with_context("Search devices…", "PaletteSearch", cx));
        let search_events = cx.subscribe(&search, |this: &mut Shell, _, event, cx| {
            if matches!(event, ComposerInputEvent::Edited) {
                // Typing `/` after a query that names a folder descends into
                // it — the query reads as a path segment, so the slash IS the
                // pick (shell-style). Otherwise the slash stays in the query
                // (it matches nothing, which is honest feedback).
                if this.add_space_slash_descend(cx) {
                    return;
                }
                if let Some(flow) = this.add_space.as_mut() {
                    flow.active = 0;
                    flow.list_scroll.set_offset(gpui::Point::default());
                }
                this.search_home_folders(cx);
                cx.notify();
            }
        });
        self.add_space = Some(AddSpaceFlow {
            step: ProjectStep::Devices,
            location: None,
            device: None,
            search,
            browser: Loadable::Idle,
            drives: Loadable::Idle,
            browser_path: None,
            home: None,
            browser_repo: false,
            active: 0,
            submit_busy: false,
            cloning: None,
            error: None,
            focus: cx.focus_handle(),
            list_scroll: gpui::ScrollHandle::new(),
            crumb_scroll: gpui::ScrollHandle::new(),
            crumb_key: String::new(),
            focus_pending: true,
            load_task: None,
            drives_task: None,
            submit_task: None,
            home_search: HomeFolderSearch::default(),
            _search_events: search_events,
        });
        cx.notify();
    }

    /// Close the new-project picker, releasing the host's home index.
    pub(super) fn close_add_space(&mut self, cx: &mut Context<Self>) {
        self.release_home_folder_search(cx);
        self.add_space = None;
        cx.notify();
    }

    /// Whether the picker browses the Home location, where the query also
    /// searches every folder under home.
    fn add_space_in_home(&self) -> bool {
        self.add_space.as_ref().is_some_and(|flow| {
            flow.step == ProjectStep::Folders
                && flow
                    .location
                    .as_ref()
                    .is_some_and(|(_, path)| path.is_none())
        })
    }

    /// Look the query up under the device's home. The first call in Home
    /// also starts the host's index, so the first real query is fast.
    fn search_home_folders(&mut self, cx: &mut Context<Self>) {
        let in_home = self.add_space_in_home();
        let engine = self.state.read(cx).engine().cloned();
        let local = self.state.read(cx).local_device_id.clone();
        let Some(flow) = self.add_space.as_mut() else {
            return;
        };
        let query = flow.search.read(cx).text().trim().to_owned();
        let device_id = flow.device.as_ref().map(|d| d.id.clone());
        let search = &mut flow.home_search;
        search.generation += 1;
        search.loading = false;
        search.indexing = false;
        search.task = None;
        search.results.clear();
        let Some(engine) = engine.filter(|_| in_home && !search.unsupported) else {
            return;
        };
        if !search.started {
            // Its own task: typing must not cancel it.
            search.started = true;
            search.warm_task = Some(request_home_folders(
                engine.clone(),
                device_id.clone(),
                local.clone(),
                String::new(),
                None,
                cx,
            ));
        }
        if query.chars().count() < HOME_FOLDER_MIN_QUERY_CHARS
            || crate::pickers::is_typed_path(&query)
        {
            return;
        }
        search.loading = true;
        let generation = Some(search.generation);
        search.task = Some(request_home_folders(
            engine, device_id, local, query, generation, cx,
        ));
    }

    /// Tell the host the picker is done with its home index (it stays when a
    /// projectless chat warmed it).
    fn release_home_folder_search(&mut self, cx: &mut Context<Self>) {
        let engine = self.state.read(cx).engine().cloned();
        let local = self.state.read(cx).local_device_id.clone();
        let Some(flow) = self.add_space.as_mut() else {
            return;
        };
        let search = std::mem::take(&mut flow.home_search);
        flow.home_search.unsupported = search.unsupported;
        let (true, Some(engine)) = (search.started, engine) else {
            return;
        };
        let mut params = serde_json::Map::new();
        add_space_target(
            &mut params,
            flow.device.as_ref().map(|d| d.id.as_str()),
            local.as_deref(),
        );
        cx.spawn(async move |_, _| {
            if let Err(error) = engine
                .client()
                .call(
                    methods::RELEASE_HOME_FOLDER_SEARCH,
                    serde_json::Value::Object(params),
                )
                .await
            {
                tracing::debug!(%error, "home folder search release failed");
            }
        })
        .detach();
    }

    /// A device picked in the palette: this desktop asks the system's folder
    /// panel for the project's folder; any other device browses in the palette.
    fn add_space_choose_device(&mut self, device: Device, cx: &mut Context<Self>) {
        let local = self.state.read(cx).local_device_id.clone();
        if local.as_deref() != Some(device.id.as_str()) {
            self.add_space_pick_device(device, cx);
            return;
        }
        let receiver = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose Project Folder".into()),
        });
        cx.spawn(async move |this, cx| {
            let path = match receiver.await {
                Ok(Ok(Some(mut paths))) => paths.pop(),
                _ => None,
            };
            this.update(cx, |shell, cx| {
                let engine = shell.state.read(cx).engine().cloned();
                match (path, engine) {
                    // The flow stays open until the project exists: errors show in it.
                    (Some(path), Some(engine)) => shell.add_space_create(
                        engine,
                        device,
                        path.to_string_lossy().into_owned(),
                        false,
                        cx,
                    ),
                    _ => shell.close_add_space(cx),
                }
            })
            .ok();
        })
        .detach();
    }

    /// Selecting a device advances to its locations.
    fn add_space_pick_device(&mut self, device: Device, cx: &mut Context<Self>) {
        let Some(flow) = self.add_space.as_mut() else {
            return;
        };
        flow.focus_pending = true;
        flow.step = ProjectStep::Locations;
        flow.location = None;
        flow.load_task = None;
        flow.drives_task = None;
        flow.list_scroll.set_offset(gpui::Point::default());
        flow.device = Some(device);
        flow.browser = Loadable::Idle;
        flow.drives = Loadable::Idle;
        flow.browser_path = None;
        flow.home = None;
        flow.browser_repo = false;
        flow.active = 0;
        flow.error = None;
        let search = flow.search.clone();
        search.update(cx, |input, cx| {
            input.set_placeholder("Search locations…", cx);
            input.set_text("", cx);
        });
        self.load_space_drives(cx);
        cx.notify();
    }

    fn add_space_goto_location(
        &mut self,
        name: String,
        path: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if path.is_some() {
            self.release_home_folder_search(cx);
        }
        let Some(flow) = self.add_space.as_mut() else {
            return;
        };
        flow.focus_pending = true;
        flow.step = ProjectStep::Folders;
        flow.location = Some((name, path.clone()));
        flow.browser_repo = false;
        let search = flow.search.clone();
        search.update(cx, |input, cx| {
            input.set_placeholder("Search folders…", cx);
            input.set_text("", cx);
        });
        self.load_space_folders(path, cx);
        // Entering Home starts the host's index (an empty query only warms).
        self.search_home_folders(cx);
    }

    fn add_space_back_to(&mut self, step: ProjectStep, cx: &mut Context<Self>) {
        self.release_home_folder_search(cx);
        let Some(flow) = self.add_space.as_mut() else {
            return;
        };
        flow.focus_pending = true;
        flow.step = step;
        flow.load_task = None;
        flow.browser = Loadable::Idle;
        flow.browser_path = None;
        flow.location = None;
        flow.browser_repo = false;
        flow.active = 0;
        flow.error = None;
        flow.list_scroll.set_offset(gpui::Point::default());
        if step == ProjectStep::Devices {
            flow.drives_task = None;
            flow.device = None;
            flow.drives = Loadable::Idle;
            flow.home = None;
        }
        let search = flow.search.clone();
        search.update(cx, |input, cx| {
            input.set_placeholder(
                match step {
                    ProjectStep::Devices => "Search devices…",
                    _ => "Search locations…",
                },
                cx,
            );
            input.set_text("", cx);
        });
        cx.notify();
    }

    fn add_space_devices(&self, cx: &App) -> Vec<Device> {
        let Some(flow) = &self.add_space else {
            return Vec::new();
        };
        let state = self.state.read(cx);
        let devices: Vec<Device> = state.devices.clone();
        let names: Vec<_> = devices.iter().map(|d| d.name.as_str()).collect();
        popover::filter_indices(flow.search.read(cx).text(), &names)
            .into_iter()
            .map(|ix| devices[ix].clone())
            .collect()
    }

    fn add_space_locations(&self, cx: &App) -> Vec<(String, Option<String>)> {
        let Some(flow) = &self.add_space else {
            return Vec::new();
        };
        let locations: Vec<_> = std::iter::once(("Home".to_string(), None))
            .chain(
                flow.drives
                    .ready()
                    .into_iter()
                    .flatten()
                    .map(|d| (d.name.clone(), Some(d.path.clone()))),
            )
            .collect();
        let names: Vec<_> = locations.iter().map(|(name, _)| name.as_str()).collect();
        popover::filter_indices(flow.search.read(cx).text(), &names)
            .into_iter()
            .map(|ix| locations[ix].clone())
            .collect()
    }

    /// ListDrives on the flow's device (relay-forwarded when remote).
    /// Failures stay silent — the section just shows Home; the folder
    /// browser's own error row already covers "device didn't respond".
    fn load_space_drives(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        let local = self.state.read(cx).local_device_id.clone();
        let Some(flow) = self.add_space.as_mut() else {
            return;
        };
        let device_id = flow.device.as_ref().map(|d| d.id.clone());
        flow.drives = Loadable::Loading;
        flow.drives_task = Some(cx.spawn(async move |this, cx| {
            let mut params = serde_json::Map::new();
            // Only target remote devices — local calls skip the relay.
            if let (Some(target), local) = (&device_id, &local)
                && local.as_deref() != Some(target.as_str())
            {
                params.insert(
                    "targetDeviceId".into(),
                    serde_json::Value::String(target.clone()),
                );
            }
            let result = engine
                .client()
                .call(methods::LIST_DRIVES, serde_json::Value::Object(params))
                .await;
            this.update(cx, |shell, cx| {
                if let Some(flow) = shell.add_space.as_mut() {
                    flow.drives = match result {
                        Ok(value) => match serde_json::from_value::<DriveListing>(value) {
                            Ok(listing) => Loadable::Ready(listing.drives),
                            Err(err) => Loadable::Error(err.to_string()),
                        },
                        Err(err) => Loadable::Error(err.to_string()),
                    };
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// The current listing's folder rows filtered by the search query
    /// (prefix matches first — `popover::filter_indices`).
    fn add_space_filtered(&self, cx: &App) -> Vec<commutator_proto::FolderEntry> {
        let Some(flow) = self.add_space.as_ref() else {
            return Vec::new();
        };
        if flow.step != ProjectStep::Folders {
            return Vec::new();
        }
        let Some(listing) = flow.browser.ready() else {
            return Vec::new();
        };
        let dirs = browser_rows(listing);
        let query = flow.search.read(cx).text().to_string();
        let names: Vec<&str> = dirs.iter().map(|e| e.name.as_str()).collect();
        popover::filter_indices(&query, &names)
            .into_iter()
            .map(|ix| dirs[ix].clone())
            .collect()
    }

    /// The Folders step's rows: the open folder's matching subfolders, then
    /// matches from anywhere under home not already listed.
    fn add_space_folder_rows(&self, cx: &App) -> Vec<FolderRow> {
        let local = self.add_space_filtered(cx);
        let Some(flow) = self.add_space.as_ref() else {
            return Vec::new();
        };
        let open = flow.browser.ready().map(|listing| listing.path.as_str());
        let listed: HashSet<String> = open
            .map(|open| {
                local
                    .iter()
                    .map(|entry| crate::pickers::child_path(open, &entry.name))
                    .chain(std::iter::once(open.to_owned()))
                    .map(|path| folder_path_key(&path))
                    .collect()
            })
            .unwrap_or_default();
        let home = if self.add_space_in_home() {
            flow.home_search.results.as_slice()
        } else {
            &[]
        };
        let query = flow.search.read(cx).text().trim().to_owned();
        // A pasted remote is the one thing to do: clone it here.
        if let Some(url) = git_url(&query) {
            return vec![FolderRow::Clone(CloneRow {
                label: git_url_label(&url),
                url,
                github: false,
                private: false,
            })];
        }
        local
            .into_iter()
            .map(FolderRow::Local)
            .chain(
                home.iter()
                    .filter(|found| !listed.contains(&folder_path_key(&found.path)))
                    .cloned()
                    .map(FolderRow::Home),
            )
            .collect()
    }

    /// Descend into the highlighted (filtered) folder; clears the query.
    /// A path-shaped query with no matching rows browses the typed path
    /// instead — `/disk2⏎` must work, not sit on "No folders match" (an
    /// absolute query can never match a folder name anyway).
    fn add_space_open_active(&mut self, cx: &mut Context<Self>) {
        let Some(flow) = self.add_space.as_ref() else {
            return;
        };
        match flow.step {
            ProjectStep::Devices => {
                if let Some(device) = self.add_space_devices(cx).get(flow.active).cloned() {
                    self.add_space_choose_device(device, cx);
                }
                return;
            }
            ProjectStep::Locations => {
                if let Some((name, path)) = self.add_space_locations(cx).get(flow.active).cloned() {
                    self.add_space_goto_location(name, path, cx);
                }
                return;
            }
            ProjectStep::Folders => {}
        }
        let rows = self.add_space_folder_rows(cx);
        let Some(flow) = self.add_space.as_ref() else {
            return;
        };
        if rows.is_empty() {
            let text = flow.search.read(cx).text().to_string();
            if let Some(target) = crate::pickers::typed_path_target(&text, flow.home.as_deref()) {
                self.add_space_descend(target, false, cx);
            }
            return;
        }
        let entry = match rows.get(flow.active) {
            Some(FolderRow::Local(entry)) => entry,
            Some(FolderRow::Home(found)) => {
                let (path, is_repo) = (found.path.clone(), found.is_repo);
                self.add_space_descend(path, is_repo, cx);
                return;
            }
            Some(FolderRow::Clone(clone)) => {
                let clone = clone.clone();
                self.add_space_clone(clone, cx);
                return;
            }
            None => return,
        };
        let Some(listing) = flow.browser.ready() else {
            return;
        };
        let full = crate::pickers::child_path(&listing.path, &entry.name);
        let is_repo = entry.is_repo;
        let search = flow.search.clone();
        if let Some(flow) = self.add_space.as_mut() {
            flow.browser_repo = is_repo;
        }
        search.update(cx, |input, cx| input.set_text("", cx));
        self.load_space_folders(Some(full), cx);
    }

    /// Slash-descend: when the query ends in `/` and the part before it names
    /// a folder of the current listing (exact name — matching casing wins
    /// over a case-colliding sibling — else a unique prefix), descend into it
    /// as though it were picked. Returns whether it fired —
    /// descending clears the query, so the caller must not keep acting on the
    /// old text.
    fn add_space_slash_descend(&mut self, cx: &mut Context<Self>) -> bool {
        if self
            .add_space
            .as_ref()
            .is_none_or(|f| f.step != ProjectStep::Folders)
        {
            return false;
        }
        // A typed PATH jump: an absolute (`/disk2/`), drive-rooted (`D:\x\`)
        // or home-relative (`~/x/`) query browses that path directly — mounts
        // at unconventional roots (and anywhere else) are reachable without a
        // Locations row. Same trailing-separator trigger as the folder-name
        // descend below.
        {
            let Some(flow) = self.add_space.as_ref() else {
                return false;
            };
            let text = flow.search.read(cx).text().to_string();
            if crate::pickers::is_typed_path(&text) && text.ends_with(['/', '\\']) {
                let target = crate::pickers::typed_path_target(&text, flow.home.as_deref());
                let Some(target) = target else {
                    // Path-shaped but unresolvable (`~/…` before home is
                    // known) — leave the query alone.
                    return false;
                };
                self.add_space_descend(target, false, cx);
                return true;
            }
        }
        let target = {
            let Some(flow) = self.add_space.as_ref() else {
                return false;
            };
            let text = flow.search.read(cx).text().to_string();
            let Some(query) = text.strip_suffix('/') else {
                return false;
            };
            if query.is_empty() || query.contains('/') {
                return false;
            }
            let Some(listing) = flow.browser.ready() else {
                return false;
            };
            let dirs = browser_rows(listing);
            let names: Vec<&str> = dirs.iter().map(|e| e.name.as_str()).collect();
            crate::pickers::segment_target(&names, query).map(|ix| {
                (
                    crate::pickers::child_path(&listing.path, &dirs[ix].name),
                    dirs[ix].is_repo,
                )
            })
        };
        let Some((full, is_repo)) = target else {
            return false;
        };
        self.add_space_descend(full, is_repo, cx);
        true
    }

    /// The tab-completion target: the highlighted row when the query prefixes
    /// its name, else the first prefix match (filtering ranks those first).
    /// `(full name, remaining suffix)`; `None` on an empty query or when the
    /// match is already complete.
    fn add_space_completion(&self, cx: &App) -> Option<(String, String)> {
        let flow = self.add_space.as_ref()?;
        let query = flow.search.read(cx).text().to_string();
        if query.is_empty() {
            return None;
        }
        let rows = self.add_space_filtered(cx);
        let entry = rows
            .get(flow.active)
            .filter(|e| completion_prefix_len(&e.name, &query).is_some())
            .or_else(|| {
                rows.iter()
                    .find(|e| completion_prefix_len(&e.name, &query).is_some())
            })?;
        let len = completion_prefix_len(&entry.name, &query)?;
        if len >= entry.name.len() {
            return None;
        }
        Some((entry.name.clone(), entry.name[len..].to_string()))
    }

    /// ⇥: accept the completion — the query becomes the full folder name
    /// (the ghost the input was previewing). Descending stays on `/`/⏎.
    fn add_space_accept_completion(&mut self, cx: &mut Context<Self>) {
        let Some((name, _)) = self.add_space_completion(cx) else {
            return;
        };
        if let Some(flow) = self.add_space.as_ref() {
            let search = flow.search.clone();
            search.update(cx, |input, cx| input.set_text(name, cx));
        }
    }

    /// Descend into a specific folder row (mouse path); clears the query.
    fn add_space_descend(&mut self, full: String, is_repo: bool, cx: &mut Context<Self>) {
        let Some(flow) = self.add_space.as_mut() else {
            return;
        };
        flow.browser_repo = is_repo;
        let search = flow.search.clone();
        search.update(cx, |input, cx| input.set_text("", cx));
        self.load_space_folders(Some(full), cx);
    }

    /// ListFolders on the flow's device (relay-forwarded when remote).
    pub(super) fn load_space_folders(&mut self, path: Option<String>, cx: &mut Context<Self>) {
        let engine = self.state.read(cx).engine().cloned();
        let local = self.state.read(cx).local_device_id.clone();
        let Some(flow) = self.add_space.as_mut() else {
            return;
        };
        flow.focus_pending = true;
        let device_id = flow.device.as_ref().map(|d| d.id.clone());
        let went_home = path.is_none();
        flow.browser_path = path.clone();
        flow.browser = Loadable::Loading;
        flow.active = 0;
        flow.list_scroll.set_offset(gpui::Point::default());
        let Some(engine) = engine else {
            flow.browser = Loadable::Error("Device is not connected".into());
            cx.notify();
            return;
        };
        flow.load_task = Some(cx.spawn(async move |this, cx| {
            let mut params = serde_json::Map::new();
            if let Some(p) = &path {
                params.insert("path".into(), serde_json::Value::String(p.clone()));
            }
            // Only target remote devices — local calls skip the relay.
            if let (Some(target), local) = (&device_id, &local)
                && local.as_deref() != Some(target.as_str())
            {
                params.insert(
                    "targetDeviceId".into(),
                    serde_json::Value::String(target.clone()),
                );
            }
            let result = engine
                .client()
                .call(methods::LIST_FOLDERS, serde_json::Value::Object(params))
                .await;
            this.update(cx, |shell, cx| {
                if let Some(flow) = shell.add_space.as_mut() {
                    flow.browser = match result {
                        Ok(value) => match serde_json::from_value::<FolderListing>(value) {
                            Ok(listing) => {
                                // A pathless browse resolved home — remember it
                                // so the breadcrumbs can fold it into the
                                // device crumb.
                                if went_home {
                                    flow.home = Some(listing.path.clone());
                                }
                                Loadable::Ready(listing)
                            }
                            Err(err) => Loadable::Error(err.to_string()),
                        },
                        Err(err) => Loadable::Error(err.to_string()),
                    };
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Create the space for the browser's current folder.
    fn submit_add_space(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        let Some(flow) = self.add_space.as_ref() else {
            return;
        };
        if flow.submit_busy || flow.step != ProjectStep::Folders {
            return;
        }
        let Some(device) = flow.device.clone() else {
            return;
        };
        let Some(listing) = flow.browser.ready() else {
            return;
        };
        let path = listing.path.clone();
        let git_detected = flow.browser_repo;
        self.add_space_create(engine, device, path, git_detected, cx);
    }

    /// Make `path` on `device` a project and land in it (an existing one for
    /// the same folder is reused).
    fn add_space_create(
        &mut self,
        engine: crate::state::EngineHandle,
        device: Device,
        path: String,
        git_detected: bool,
        cx: &mut Context<Self>,
    ) {
        self.add_space_create_on(engine, device, path, git_detected, cx);
    }

    fn add_space_create_on(
        &mut self,
        engine: crate::state::EngineHandle,
        device: Device,
        path: String,
        git_detected: bool,
        cx: &mut Context<Self>,
    ) {
        // Same (device, folder) already has a space → just switch to it. The
        // engine dedupes this case too (a createSpace for a duplicate pair
        // no-ops), so creating would leave the minted id dangling.
        if let Some(existing) = self
            .state
            .read(cx)
            .spaces
            .iter()
            .find(|s| s.device_id == device.id && same_folder_path(&s.path, &path))
            .map(|s| s.id.clone())
        {
            self.close_add_space(cx);
            self.land_in_space(existing, cx);
            return;
        }
        let Some(flow) = self.add_space.as_mut() else {
            return;
        };
        flow.submit_busy = true;
        flow.error = None;
        let space_id = uuid::Uuid::new_v4().to_string();
        // Optimistic echo: the watch frame carrying the real row replaces it
        // by id (apply_spaces re-sorts; same-id upsert is idempotent).
        let space = Space {
            id: space_id.clone(),
            device_id: device.id.clone(),
            path: path.clone(),
            name: None,
            icon: None,
            git_detected,
            git_checked_at: None,
            checkout_id: None,
            repository_id: None,
            github_repo: None,
            created_at: Utc::now(),
        };
        self.state.update(cx, |s, cx| {
            if !s.spaces.iter().any(|existing| existing.id == space.id) {
                s.spaces.push(space);
            }
            cx.notify();
        });
        let params = serde_json::json!({
            "op": "createSpace",
            "spaceId": space_id,
            "deviceId": device.id,
            "path": path,
            "gitDetected": git_detected,
        });
        let submit_id = space_id.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = engine.client().call(methods::MUTATE, params).await;
            this.update(cx, |shell, cx| {
                match result {
                    Ok(_) => {
                        shell.close_add_space(cx);
                        // A new project joins the workspace it was added in.
                        let ix = shell.active_workspace_ix();
                        shell.move_to_workspace(vec![submit_id.clone()], ix, cx);
                        shell.land_in_space(submit_id.clone(), cx);
                    }
                    Err(err) => {
                        // Roll the optimistic row back; surface the error inline.
                        shell.state.update(cx, |s, cx| {
                            s.spaces.retain(|space| space.id != submit_id);
                            cx.notify();
                        });
                        if let Some(flow) = shell.add_space.as_mut() {
                            flow.submit_busy = false;
                            flow.cloning = None;
                            flow.error = Some(format!("{err}").into());
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        });
        if let Some(flow) = self.add_space.as_mut() {
            flow.submit_task = Some(task);
        }
        cx.notify();
    }

    /// Clone `clone` into the open folder on the chosen device (relayed to a
    /// remote one), then make the checkout the project.
    fn add_space_clone(&mut self, clone: CloneRow, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        let local = self.state.read(cx).local_device_id.clone();
        let Some(flow) = self.add_space.as_mut() else {
            return;
        };
        if flow.submit_busy || flow.step != ProjectStep::Folders {
            return;
        }
        let (Some(device), Some(listing)) = (flow.device.clone(), flow.browser.ready()) else {
            return;
        };
        let parent = listing.path.clone();
        flow.submit_busy = true;
        flow.cloning = Some(clone.label.clone());
        flow.error = None;
        let mut params = serde_json::Map::new();
        params.insert("url".into(), clone.url.clone().into());
        params.insert("parent".into(), parent.into());
        add_space_target(&mut params, Some(&device.id), local.as_deref());
        let label = clone.label;
        let task = cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call_as::<commutator_proto::Repo>(methods::CLONE_REPO, params.into())
                .await;
            this.update(cx, |shell, cx| {
                match result {
                    Ok(repo) => shell.add_space_create(engine, device, repo.path, true, cx),
                    Err(err) => {
                        if let Some(flow) = shell.add_space.as_mut() {
                            flow.submit_busy = false;
                            flow.cloning = None;
                            flow.error = Some(format!("Couldn't clone {label}: {err}").into());
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        });
        if let Some(flow) = self.add_space.as_mut() {
            flow.submit_task = Some(task);
        }
        cx.notify();
    }

    /// Back traverses folders, then locations, then devices.
    fn add_space_go_up(&mut self, cx: &mut Context<Self>) {
        let Some(flow) = &self.add_space else {
            return;
        };
        match flow.step {
            ProjectStep::Devices => return,
            ProjectStep::Locations => self.add_space_back_to(ProjectStep::Devices, cx),
            ProjectStep::Folders => {
                let listing = flow.browser.ready();
                let root = flow
                    .location
                    .as_ref()
                    .and_then(|(_, path)| path.as_deref())
                    .or(flow.home.as_deref());
                let parent = listing
                    .filter(|l| !root.is_some_and(|root| same_folder_path(&l.path, root)))
                    .and_then(|l| parent_path(&l.path));
                if let Some(parent) = parent {
                    self.add_space_descend(parent, false, cx);
                } else {
                    self.add_space_back_to(ProjectStep::Locations, cx);
                }
            }
        }
    }

    /// Palette keys (bubbling from the focused search input) — every legend
    /// maps to a REAL key: ↑↓ (or ctrl-n/p) navigate, →/⏎ open the
    /// highlighted folder, ← up a level, ⇥ completes the query to the
    /// previewed folder name, ⌘⏎ add the OPEN folder, ⌫ (empty query) also
    /// goes up, esc closes. (Typing `/` also descends — see the Edited
    /// subscription.)
    fn add_space_key(&mut self, event: &gpui::KeyDownEvent, cx: &mut Context<Self>) {
        // ←/→ act on the FOLDERS, not the text cursor — the palette is a
        // navigator first; queries are short and edited with ⌫.
        match event.keystroke.key.as_str() {
            "right" => {
                self.add_space_open_active(cx);
                return;
            }
            "left" => {
                self.add_space_go_up(cx);
                return;
            }
            // Unbound in "PaletteSearch" (like enter), so it bubbles here
            // instead of editing text or moving focus.
            "tab" => {
                self.add_space_accept_completion(cx);
                return;
            }
            _ => {}
        }
        let key = popover::classify_key(
            event.keystroke.key.as_str(),
            event.keystroke.modifiers.platform,
            event.keystroke.modifiers.control,
        );
        match key {
            popover::MenuKey::Escape => {
                self.close_add_space(cx);
                cx.stop_propagation();
            }
            popover::MenuKey::Up | popover::MenuKey::Down => {
                let count = match self.add_space.as_ref().map(|f| f.step) {
                    Some(ProjectStep::Devices) => self.add_space_devices(cx).len(),
                    Some(ProjectStep::Locations) => self.add_space_locations(cx).len(),
                    _ => self.add_space_folder_rows(cx).len(),
                };
                let delta = if key == popover::MenuKey::Up { -1 } else { 1 };
                if let Some(flow) = self.add_space.as_mut() {
                    flow.active = popover::menu_step(Some(flow.active), count, delta).unwrap_or(0);
                    // Keep the highlighted row in view as the cursor walks
                    // past the viewport (user-reported: the list didn't
                    // follow the keyboard).
                    popover::reveal(
                        &flow.list_scroll,
                        flow.active..=flow.active,
                        popover::MENU_FADE,
                    );
                    cx.notify();
                }
            }
            // ⏎ opens the highlighted folder (an alias for →); the space is
            // added with ⌘⏎ — and the chord acts on the folder OPEN in the
            // breadcrumbs, not the highlight. The highlight auto-rests on the
            // first row, so a chord that took it would add arbitrary
            // subfolders; the usual target (a repo root full of subfolders)
            // is only ever "the folder you're standing in".
            popover::MenuKey::Enter => self.add_space_open_active(cx),
            popover::MenuKey::ModEnter => self.submit_add_space(cx),
            popover::MenuKey::Backspace => {
                let empty = self
                    .add_space
                    .as_ref()
                    .is_some_and(|f| f.search.read(cx).is_empty());
                if empty {
                    self.add_space_go_up(cx);
                }
            }
            popover::MenuKey::Other => {}
        }
    }

    pub(super) fn close_project_crumb_menu(&mut self, cx: &mut Context<Self>) {
        if self.project_crumb_menu.begin_close() {
            popover::reap_popup(cx, |shell: &mut Self| &mut shell.project_crumb_menu);
            cx.notify();
        }
    }

    /// The folders folded into the `…` crumb, in path order.
    fn render_project_crumb_menu(
        &self,
        hidden: &[(String, String)],
        closing: Option<std::time::Instant>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rows = hidden.iter().enumerate().map(|(ix, (name, full))| {
            let full = full.clone();
            popover::menu_row(theme, false, format!("project-crumb-menu-{ix}"))
                .id(("project-crumb-menu", ix))
                .child(
                    icon(icons::FOLDER)
                        .size(px(16.0))
                        .flex_none()
                        .text_color(theme.text_muted),
                )
                .child(div().min_w_0().truncate().child(name.clone()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.project_crumb_menu = popover::Popup::default();
                    this.add_space_descend(full.clone(), false, cx);
                }))
        });
        let card = popover::popover_card(theme)
            .id("project-crumb-menu")
            .min_w(px(180.0))
            .max_w(px(280.0))
            .max_h(px(280.0))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_project_crumb_menu(cx)))
            .children(rows);
        popover::anchored_menu_below_layer(
            "project-crumb-menu",
            card.into_any_element(),
            closing,
            6.0,
            3,
        )
    }

    /// The same glass, header, row rhythm, scroll gutters and footer as Cmd+K.
    pub(super) fn render_add_space_overlay(
        &mut self,
        viewport: gpui::Size<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = Theme::of(cx).for_popup();
        let flow = self.add_space.as_mut()?;
        if std::mem::take(&mut flow.focus_pending) {
            window.focus(&flow.search.focus_handle(cx), cx);
        }
        let step = flow.step;
        let search = flow.search.clone();
        let focus = flow.focus.clone();
        let scroll = flow.list_scroll.clone();
        let device = flow.device.clone();
        let listing = flow.browser.ready().cloned();
        let location = flow.location.clone();
        let home = flow.home.clone();
        let browser_path = flow.browser_path.clone();
        let load_error = flow.browser.error().map(str::to_string);
        let error = flow.error.clone();
        let busy = flow.submit_busy;
        let cloning = flow.cloning.clone();
        let active = flow.active;
        let loading = matches!(flow.browser, Loadable::Idle | Loadable::Loading);
        let drives_loading = matches!(flow.drives, Loadable::Loading);
        let home_loading = flow.home_search.loading;
        let home_status = if flow.home_search.indexing {
            Some("Indexing…")
        } else if home_loading {
            Some("Searching…")
        } else {
            None
        };
        let ghost = self
            .add_space_completion(cx)
            .map(|(_, suffix)| SharedString::from(suffix));
        search.update(cx, |input, cx| {
            input.set_ghost(ghost, cx);
        });
        let query = search.read(cx).text().to_string();
        // Cmd+K's row rhythm: 30px rows, 16px muted glyphs, 8px list gutters.
        let row = |ix: usize| {
            popover::menu_row(&theme, ix == active, format!("project-result-{ix}"))
                .id(("project-result", ix))
                .rounded(px(popover::PALETTE_ITEM_RADIUS))
                .min_h(px(30.0))
                .py(px(4.0))
                // Pointer motion moves the highlight, so hover and keyboard
                // never light two rows. Motion only: rows scrolling under a
                // resting pointer must not steal the keyboard's place.
                .on_mouse_move(cx.listener(move |this, _: &gpui::MouseMoveEvent, _, cx| {
                    if let Some(flow) = this.add_space.as_mut()
                        && flow.active != ix
                    {
                        flow.active = ix;
                        cx.notify();
                    }
                }))
        };
        let glyph_el = |glyph: &'static str| {
            icon(glyph)
                .size(px(16.0))
                .flex_none()
                .text_color(theme.text_muted)
        };
        let label_el = |label: String| {
            div().flex_1().min_w_0().child(popover::search_highlight(
                label.into(),
                Some(&query),
                &theme,
            ))
        };
        let mut rows: Vec<AnyElement> = Vec::new();
        match step {
            ProjectStep::Devices => {
                for (ix, device) in self.add_space_devices(cx).into_iter().enumerate() {
                    let online = self.state.read(cx).device_online(&device.id, Utc::now());
                    let name = device.name.clone();
                    rows.push(
                        row(ix)
                            .child(glyph_el(device_glyph(&device.platform)))
                            .child(label_el(name))
                            .child(
                                div()
                                    .size(px(5.0))
                                    .flex_none()
                                    .rounded_full()
                                    .bg(if online {
                                        theme.success
                                    } else {
                                        theme.text_faint
                                    }),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.add_space_choose_device(device.clone(), cx)
                            }))
                            .into_any_element(),
                    );
                }
            }
            ProjectStep::Locations => {
                for (ix, (name, path)) in self.add_space_locations(cx).into_iter().enumerate() {
                    let glyph = if path.is_none() {
                        icons::HOME
                    } else {
                        icons::HARD_DRIVE
                    };
                    let label = name.clone();
                    rows.push(
                        row(ix)
                            .child(glyph_el(glyph))
                            .child(label_el(label))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.add_space_goto_location(name.clone(), path.clone(), cx)
                            }))
                            .into_any_element(),
                    );
                }
            }
            ProjectStep::Folders => {
                if !loading && load_error.is_none() {
                    let base = listing.as_ref().map(|l| l.path.as_str()).unwrap_or("");
                    let mut first_home = true;
                    let mut first_github = true;
                    for (ix, folder) in self.add_space_folder_rows(cx).into_iter().enumerate() {
                        let entry = match folder {
                            FolderRow::Clone(clone) => {
                                let el = clone_row(row(ix), &clone, &query, &theme, cx);
                                rows.push(if clone.github && std::mem::take(&mut first_github) {
                                    div()
                                        .flex()
                                        .flex_col()
                                        .when(ix > 0, |el| el.pt(px(6.0)))
                                        .child(home_folders_header_titled(&theme, "From GitHub"))
                                        .child(el)
                                        .into_any_element()
                                } else {
                                    el.into_any_element()
                                });
                                continue;
                            }
                            FolderRow::Local(entry) => entry,
                            FolderRow::Home(found) => {
                                let el = home_folder_row(row(ix), &found, &query, &theme, cx);
                                rows.push(if std::mem::take(&mut first_home) {
                                    div()
                                        .flex()
                                        .flex_col()
                                        .when(ix > 0, |el| el.pt(px(6.0)))
                                        .child(home_folders_header(&theme, home_status))
                                        .child(el)
                                        .into_any_element()
                                } else {
                                    el.into_any_element()
                                });
                                continue;
                            }
                        };
                        let full = crate::pickers::child_path(base, &entry.name);
                        let is_repo = entry.is_repo;
                        rows.push(
                            row(ix)
                                .child(glyph_el(icons::FOLDER))
                                .child(label_el(entry.name))
                                .when(is_repo, |el| {
                                    el.child(
                                        icon(icons::GIT_BRANCH)
                                            .size(px(14.0))
                                            .flex_none()
                                            .text_color(theme.text_muted),
                                    )
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.add_space_descend(full.clone(), is_repo, cx)
                                }))
                                .into_any_element(),
                        );
                    }
                }
            }
        }
        if let Some(flow) = self.add_space.as_mut() {
            flow.active = flow.active.min(rows.len().saturating_sub(1));
        }
        let count = rows.len();
        // End spacing belongs to the content, so it scrolls out of the fade
        // instead of leaving a permanent gutter beside the chrome (Cmd+K).
        let rows = rows.into_iter().enumerate().map(|(ix, content)| {
            div()
                .flex_none()
                .px(px(8.0))
                .when(ix == 0, |row| row.pt(px(8.0)))
                .when(ix + 1 == count, |row| row.pb(px(8.0)))
                .child(content)
        });
        let mut results = div()
            .id("project-results")
            .min_h_0()
            .max_h(px(command_palette::palette_results_height(viewport)))
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .flex()
            .flex_col()
            .gap(px(SIDEBAR_LIST_GAP))
            .children(rows);
        if step == ProjectStep::Folders && loading {
            results = results.child(div().p(px(8.0)).child(popover::skeleton_rows(
                "project-loading",
                &theme,
                5,
                cx.entity_id(),
                cx,
            )));
        } else if let Some(message) = load_error.filter(|_| step == ProjectStep::Folders) {
            results = results.child(
                popover::error_row(&theme, &message).p(px(16.0)).child(
                    popover::btn_ghost(&theme, "Retry", "project-retry")
                        .id("project-retry")
                        .on_click(cx.listener(|this, _, _, cx| {
                            let path = this.add_space.as_ref().and_then(|f| f.browser_path.clone());
                            this.load_space_folders(path, cx);
                        })),
                ),
            );
        } else if count == 0 && !(step == ProjectStep::Locations && drives_loading) {
            let (title, hint) = match step {
                ProjectStep::Devices => ("No devices found", "Try another device name.".into()),
                ProjectStep::Locations => {
                    ("No locations found", "Try Home or a drive name.".into())
                }
                ProjectStep::Folders if query.is_empty() => (
                    "No folders here",
                    format!(
                        "Add this folder with {}, or go back with ←.",
                        crate::settings::badge_combo("mod-enter")
                    ),
                ),
                ProjectStep::Folders if home_loading => (
                    "Searching Home…",
                    "Looking for matching folders anywhere under Home.".to_string(),
                ),
                ProjectStep::Folders if home_status == Some("Indexing…") => (
                    "No folders match yet",
                    "Home is still being indexed — keep typing or try again.".to_string(),
                ),
                ProjectStep::Folders => (
                    "No folders match",
                    "Type a path like ~/code or /mnt to jump there.".to_string(),
                ),
            };
            results = results.child(command_palette::palette_empty(&theme, title, hint));
        }
        if step == ProjectStep::Locations && drives_loading {
            results = results.child(
                div()
                    .px(px(16.0))
                    .pb(px(8.0))
                    .text_color(theme.text_muted)
                    .text_size(crate::typography::ui_rems(11.0))
                    .child("Loading locations…"),
            );
        }
        let results = command_palette::palette_results_fade(results, &scroll);

        // Breadcrumbs: one line that scrolls sideways under edge fades rather
        // than wrapping, and follows the open folder as the path grows. Deep
        // paths fold their middle folders into a `…` menu.
        let mut specs: Vec<Crumb> = vec![Crumb {
            name: "New project".into(),
            glyph: None,
            current: step == ProjectStep::Devices,
            target: CrumbTarget::Devices,
        }];
        let mut crumb_key = String::new();
        if let Some(device) = device {
            crumb_key.push_str(&device.id);
            specs.push(Crumb {
                name: device.name.into(),
                glyph: Some(device_glyph(&device.platform)),
                current: step == ProjectStep::Locations,
                target: CrumbTarget::Locations,
            });
        }
        let mut hidden: Vec<(String, String)> = Vec::new();
        if let Some((name, path)) = location {
            let root = path.clone().or(home.clone());
            // While a descend loads, keep showing the REQUESTED path so the
            // trail doesn't collapse to the location and pop back.
            let open_path = listing
                .as_ref()
                .map(|l| l.path.clone())
                .or(browser_path)
                .or(root.clone());
            let at_root = open_path.is_none()
                || open_path
                    .as_deref()
                    .zip(root.as_deref())
                    .is_some_and(|(open, root)| same_folder_path(open, root));
            crumb_key.push_str(&name);
            specs.push(Crumb {
                name: name.clone().into(),
                glyph: Some(if path.is_none() {
                    icons::HOME
                } else {
                    icons::HARD_DRIVE
                }),
                current: at_root,
                target: CrumbTarget::Location(name, path),
            });
            if let Some(open_path) = open_path {
                crumb_key.push_str(&open_path);
                let mut folders: Vec<(String, String)> = breadcrumbs(&open_path)
                    .into_iter()
                    .filter(|(_, full)| !root.as_deref().is_some_and(|root| path_under(root, full)))
                    .collect();
                hidden = fold_crumb_folders(&mut folders);
                if !hidden.is_empty() {
                    specs.push(Crumb {
                        name: "…".into(),
                        glyph: None,
                        current: false,
                        target: CrumbTarget::More,
                    });
                }
                for (name, full) in folders {
                    specs.push(Crumb {
                        name: name.into(),
                        glyph: None,
                        current: same_folder_path(&full, &open_path),
                        target: CrumbTarget::Folder(full),
                    });
                }
            }
        }
        if hidden.is_empty() && self.project_crumb_menu.get().is_some() {
            self.project_crumb_menu = popover::Popup::default();
        }
        let menu_open = self.project_crumb_menu.is_open();
        let menu_closing = self.project_crumb_menu.closing_since();
        let menu_mounted = self.project_crumb_menu.get().is_some();
        let mut trail: Vec<AnyElement> = Vec::new();
        for (ix, spec) in specs.into_iter().enumerate() {
            if ix > 0 {
                trail.push(
                    icon(icons::ALT_ARROW_RIGHT)
                        .size(px(12.0))
                        .flex_none()
                        .text_color(theme.text_faint)
                        .into_any_element(),
                );
            }
            let group: SharedString = format!("project-crumb-{ix}").into();
            let more = matches!(spec.target, CrumbTarget::More);
            let color = if spec.current || (more && menu_open) {
                theme.text
            } else {
                theme.text_muted
            };
            let long = spec.name.chars().count() > 26;
            let mut el = div()
                .id(group.clone())
                .group(group.clone())
                .relative()
                .flex_none()
                .h(px(24.0))
                .px(px(6.0))
                .rounded(px(6.0))
                .flex()
                .items_center()
                .gap(px(5.0))
                .text_color(color)
                .when(more, |el| el.min_w(px(24.0)).justify_center())
                .when(more && menu_open, |el| el.bg(theme.element_hover))
                .when_some(spec.glyph, |el, glyph| {
                    el.child(
                        icon(glyph)
                            .size(px(14.0))
                            .flex_none()
                            .text_color(color)
                            .group_hover(group.clone(), |s| s.text_color(theme.text)),
                    )
                })
                .child(div().max_w(px(180.0)).truncate().child(spec.name.clone()))
                .when(long, |el| {
                    el.tooltip(crate::settings::widgets::text_tooltip(spec.name.clone()))
                });
            // The open crumb is where you already are: no hover, no click.
            if !spec.current {
                el = el
                    .cursor_pointer()
                    .role(gpui::Role::Button)
                    .aria_label(if more {
                        SharedString::from("Show hidden folders")
                    } else {
                        spec.name.clone()
                    })
                    .hover(|s| s.bg(theme.element_hover).text_color(theme.text));
                el = match spec.target {
                    CrumbTarget::Devices => el.on_click(cx.listener(|this, _, _, cx| {
                        this.add_space_back_to(ProjectStep::Devices, cx)
                    })),
                    CrumbTarget::Locations => el.on_click(cx.listener(|this, _, _, cx| {
                        this.add_space_back_to(ProjectStep::Locations, cx)
                    })),
                    CrumbTarget::Location(name, path) => {
                        el.on_click(cx.listener(move |this, _, _, cx| {
                            this.add_space_goto_location(name.clone(), path.clone(), cx)
                        }))
                    }
                    CrumbTarget::Folder(full) => el.on_click(cx.listener(move |this, _, _, cx| {
                        this.add_space_descend(full.clone(), false, cx)
                    })),
                    CrumbTarget::More => el
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(|this, _, _, _| {
                                this.project_crumb_menu.note_trigger_press()
                            }),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            // A press that found the menu open closes it.
                            if this.project_crumb_menu.take_press_was_open() {
                                this.close_project_crumb_menu(cx);
                            } else {
                                this.project_crumb_menu.open(());
                            }
                            cx.notify();
                        })),
                };
            }
            if more && menu_mounted {
                el = el.child(self.render_project_crumb_menu(&hidden, menu_closing, &theme, cx));
            }
            trail.push(el.into_any_element());
        }
        let crumb_scroll = self.add_space.as_mut().map(|flow| {
            // Reveal the open folder whenever the path changes; otherwise
            // leave the strip where the user scrolled it.
            if flow.crumb_key != crumb_key {
                flow.crumb_key = crumb_key;
                flow.crumb_scroll
                    .scroll_to_item(trail.len().saturating_sub(1));
            }
            flow.crumb_scroll.clone()
        })?;
        let trail = div()
            .id("project-crumbs")
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .items_center()
            .gap(px(2.0))
            .overflow_x_scroll()
            .track_scroll(&crumb_scroll)
            .children(trail);
        // ← mirrors the Left key: up one level, and back to Cmd+K from the
        // first step.
        let back_label = if step == ProjectStep::Devices {
            "Back to commands"
        } else {
            "Back"
        };
        let crumbs = div()
            .h(px(36.0))
            .flex_none()
            .px(px(12.0))
            .flex()
            .items_center()
            .gap(px(6.0))
            .border_b_1()
            .border_color(crate::theme::hairline(0.06))
            .text_size(crate::typography::ui_rems(12.0))
            .child(
                div()
                    .id("project-crumb-back")
                    .group("project-crumb-back")
                    .size(px(24.0))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .role(gpui::Role::Button)
                    .aria_label(back_label)
                    .tooltip(crate::settings::widgets::text_tooltip(back_label))
                    .hover(|s| s.bg(theme.element_hover))
                    .on_click(cx.listener(|this, _, window, cx| {
                        if this.add_space.as_ref().map(|f| f.step) == Some(ProjectStep::Devices) {
                            this.close_add_space(cx);
                            this.toggle_command_palette(window, cx);
                        } else {
                            this.add_space_go_up(cx);
                        }
                    }))
                    .child(
                        icon(icons::ARROW_LEFT)
                            .size(px(16.0))
                            .text_color(theme.text_muted)
                            .group_hover("project-crumb-back", |s| s.text_color(theme.text)),
                    ),
            )
            .child(
                crate::edge_fade::edge_faded(18.0, false, false, trail)
                    .fade_left(true)
                    .fade_right(true)
                    .fade_overflow_x(&crumb_scroll),
            );

        let shortcut = {
            let id = ShortcutId::NewProject;
            let combo = self.settings.keymap.get(id);
            let valid = Keystroke::parse(&platform_combo(combo)).is_ok();
            crate::settings::badge_combo(if valid { combo } else { id.default_combo() })
        };
        let can_add = !busy && listing.is_some();
        let footer = command_palette::palette_footer()
            .child(command_palette::command_key_hint(&theme, "↑ ↓", "Navigate"))
            .child(command_palette::command_key_hint(
                &theme,
                "↵",
                match step {
                    ProjectStep::Folders => "Open",
                    _ => "Select",
                },
            ))
            .when(step != ProjectStep::Devices, |el| {
                el.child(command_palette::command_key_hint(&theme, "←", "Back"))
            })
            .child(command_palette::command_key_hint(&theme, "Esc", "Close"))
            .when(step == ProjectStep::Folders, |el| {
                el.child(div().flex_1()).child(
                    div()
                        .id("project-add")
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        // Even 3px around the key chip, concentric corners
                        // (chip 5px + 3px); negative margins keep the footer
                        // height and the label on the footer's right inset.
                        .pl(px(3.0))
                        .pr(px(8.0))
                        .py(px(3.0))
                        .my(px(-3.0))
                        .mr(px(-8.0))
                        .rounded(px(8.0))
                        .role(gpui::Role::Button)
                        .aria_label("Add project")
                        .when(can_add, |el| {
                            el.cursor_pointer()
                                .hover(|s| s.bg(crate::theme::card_selected_bg()))
                                .active(|s| s.opacity(0.8))
                                .on_click(cx.listener(|this, _, _, cx| this.submit_add_space(cx)))
                        })
                        .when(!can_add, |el| el.opacity(0.5))
                        .child(popover::kbd_hint(
                            &theme,
                            &crate::settings::badge_combo("mod-enter"),
                        ))
                        .child(
                            div()
                                .text_size(crate::typography::ui_rems(10.0))
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(theme.text)
                                .child(SharedString::from(match (&cloning, busy) {
                                    (Some(label), _) => format!("Cloning {label}…"),
                                    (None, true) => "Adding…".to_string(),
                                    (None, false) => "Add project".to_string(),
                                })),
                        ),
                )
            });
        let card =
            command_palette::palette_card("add-space-palette", &focus, viewport, &theme)
                .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                    this.add_space_key(event, cx)
                }))
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    // The crumb menu floats outside the card; its own
                    // mouse-down-out dismisses it without closing the palette.
                    if this.project_crumb_menu.get().is_some() {
                        return;
                    }
                    this.close_add_space(cx);
                }))
                .child(command_palette::palette_header(
                    &theme,
                    search.into_any_element(),
                    popover::kbd_hint(&theme, &shortcut),
                ))
                .child(crumbs)
                .child(results)
                .when_some(error, |el, error| {
                    el.child(
                        div()
                            .px(px(16.0))
                            .pb(px(8.0))
                            .text_size(crate::typography::ui_rems(12.0))
                            .text_color(theme.danger)
                            .child(error),
                    )
                })
                .child(footer);
        Some(command_palette::palette_overlay(viewport, card))
    }

    // ---- space context menu / rename / delete overlays ----

    fn close_space_menu(&mut self, cx: &mut Context<Self>) {
        if self.space_menu.begin_close() {
            popover::reap_popup(cx, |shell: &mut Self| &mut shell.space_menu);
            cx.notify();
        }
    }

    pub(super) fn open_rename_space(&mut self, space_id: String, cx: &mut Context<Self>) {
        self.close_space_menu(cx);
        let current = self
            .state
            .read(cx)
            .space_row(&space_id)
            .map(|s| s.display_name().to_string())
            .unwrap_or_default();
        let input = cx.new(|cx| ComposerInput::new("Project name", cx));
        input.update(cx, |input, cx| input.set_text(current, cx));
        let events = cx.subscribe(&input, |this: &mut Shell, _, event, cx| {
            if matches!(event, ComposerInputEvent::Submitted) {
                this.submit_rename_space(cx);
            }
        });
        self.rename_space_dialog = Some(RenameSpaceDialog {
            space_id,
            worktree: None,
            input,
            focus_pending: true,
            _events: events,
        });
        cx.notify();
    }

    /// A worktree row's Rename…: its sidebar name, `current` filled in.
    pub(super) fn open_rename_worktree(
        &mut self,
        key: String,
        current: String,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| ComposerInput::new("Worktree name", cx));
        input.update(cx, |input, cx| {
            input.set_text(current, cx);
            input.select_all_text(cx);
        });
        let events = cx.subscribe(&input, |this: &mut Shell, _, event, cx| {
            if matches!(event, ComposerInputEvent::Submitted) {
                this.submit_rename_space(cx);
            }
        });
        self.rename_space_dialog = Some(RenameSpaceDialog {
            space_id: String::new(),
            worktree: Some(key),
            input,
            focus_pending: true,
            _events: events,
        });
        cx.notify();
    }

    pub(super) fn submit_rename_space(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.rename_space_dialog.take() else {
            return;
        };
        let name = dialog.input.read(cx).text().trim().to_string();
        if let Some(key) = dialog.worktree {
            // Emptied: back to the automatic name.
            if name.is_empty() {
                self.settings.worktree_names.remove(&key);
            } else {
                self.settings.worktree_names.insert(key, name);
            }
            self.schedule_save(cx);
        } else if !name.is_empty() {
            self.mutate(
                serde_json::json!({ "op": "renameSpace", "spaceId": dialog.space_id, "name": name }),
                cx,
            );
        }
        cx.notify();
    }

    pub(super) fn delete_space(&mut self, space_id: String, cx: &mut Context<Self>) {
        self.delete_space_confirm = None;
        self.mutate(
            serde_json::json!({ "op": "deleteSpace", "spaceId": space_id }),
            cx,
        );
        cx.notify();
    }

    /// Space context menu + rename dialog + delete confirm (appended to the
    /// shell's overlay list).
    pub(super) fn render_space_overlays(
        &mut self,
        viewport: gpui::Size<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = Theme::of(cx).for_popup();
        let mut overlays: Vec<AnyElement> = Vec::new();

        if let Some((space_id, position)) = self.space_menu.get().cloned() {
            let closing = self.space_menu.closing_since();
            let rename_id = space_id.clone();
            let delete_id = space_id.clone();
            let menu = popover::popover_card(&theme)
                .w(px(170.0))
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.close_space_menu(cx);
                }))
                .flex()
                .flex_col()
                .child(
                    popover::menu_row(&theme, false, format!("space-menu-rename-{space_id}"))
                        .id("space-menu-rename")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_rename_space(rename_id.clone(), cx)
                        }))
                        .child(icon(icons::PEN).size(px(16.0)).text_color(theme.text_muted))
                        .child(SharedString::from("Rename…")),
                )
                .child(popover::menu_separator())
                .child(
                    popover::menu_row(&theme, false, format!("space-menu-delete-{space_id}"))
                        .id("space-menu-delete")
                        .text_color(theme.danger)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.close_space_menu(cx);
                            this.delete_space_confirm = Some(delete_id.clone());
                            cx.notify();
                        }))
                        .child(
                            icon(icons::TRASH_BIN_MINIMALISTIC)
                                .size(px(16.0))
                                .text_color(theme.danger),
                        )
                        .child(SharedString::from("Remove…")),
                )
                .into_any_element();
            overlays.push(popover::menu_at(
                "space-context-menu",
                position,
                menu,
                closing,
            ));
        }

        if let Some(dialog) = &mut self.rename_space_dialog {
            if std::mem::take(&mut dialog.focus_pending) {
                window.focus(&dialog.input.focus_handle(cx), cx);
            }
            let input = dialog.input.clone();
            let title = if dialog.worktree.is_some() {
                "Rename worktree"
            } else {
                "Rename project"
            };
            let card = popover::dialog_card(&theme)
                .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, _, cx| {
                    if ev.keystroke.key == "escape" {
                        this.rename_space_dialog = None;
                        cx.notify();
                        cx.stop_propagation();
                    }
                }))
                .child(popover::dialog_title(&theme, title))
                .child(
                    div()
                        .mt(px(12.0))
                        .child(popover::dialog_field(input.into_any_element())),
                )
                .child(
                    div()
                        .mt(px(16.0))
                        .flex()
                        .flex_row()
                        .justify_end()
                        .gap(px(8.0))
                        .child(
                            popover::btn_ghost(&theme, "Cancel", "rename-space-cancel")
                                .id("rename-space-cancel")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.rename_space_dialog = None;
                                    cx.notify();
                                })),
                        )
                        .child(
                            popover::btn_primary(&theme, "Rename")
                                .id("rename-space-save")
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.submit_rename_space(cx)),
                                ),
                        ),
                )
                .into_any_element();
            overlays.push(popover::modal("rename-space-dialog", viewport, card));
        }

        if let Some(space_id) = self.delete_space_confirm.clone() {
            let (name, device, count) = {
                let state = self.state.read(cx);
                let space = state.space_row(&space_id);
                (
                    space
                        .map(|s| s.display_name().to_string())
                        .unwrap_or_else(|| "this project".into()),
                    space
                        .and_then(|s| state.device_name(&s.device_id))
                        .unwrap_or("its device")
                        .to_string(),
                    state.chats_in_space(&space_id).len(),
                )
            };
            let copy = if count == 1 {
                format!(
                    "Removing “{name}” permanently deletes its 1 session on {device}. This can’t be undone."
                )
            } else {
                format!(
                    "Removing “{name}” permanently deletes its {count} sessions on {device}. This can’t be undone."
                )
            };
            let card = popover::dialog_card(&theme)
                .child(popover::dialog_title(&theme, "Remove project?"))
                .child(div().mt(px(6.0)).child(popover::dialog_body(&theme, copy)))
                .child(
                    div()
                        .mt(px(16.0))
                        .flex()
                        .flex_row()
                        .justify_end()
                        .gap(px(8.0))
                        .child(
                            popover::btn_ghost(&theme, "Cancel", "delete-space-cancel")
                                .id("delete-space-cancel")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.delete_space_confirm = None;
                                    cx.notify();
                                })),
                        )
                        .child(
                            popover::btn_danger(&theme, "Remove")
                                .id("delete-space-confirm")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.delete_space(space_id.clone(), cx)
                                })),
                        ),
                )
                .into_any_element();
            overlays.push(popover::modal("delete-space-dialog", viewport, card));
        }

        overlays
    }
}

#[cfg(test)]
mod tests {
    use chrono::{TimeZone as _, Utc};

    use super::{
        compare_sidebar_chats, nest_worktree_groups, promote_local_device_group,
        sidebar_closed_worktrees,
    };
    use crate::settings::SidebarSort;

    #[test]
    fn a_project_lists_its_worktrees_without_chats_after_its_groups() {
        let space: commutator_proto::Space = serde_json::from_value(serde_json::json!({
            "id": "app", "deviceId": "mac", "path": "/src/app", "createdAt": Utc::now()
        }))
        .unwrap();
        let tree = |name: &str| commutator_proto::RepoRef {
            name: name.into(),
            current: false,
            worktree_path: Some(format!("/wt/{name}/")),
        };
        let listed = [("app".to_string(), vec![tree("busy"), tree("idle")])].into();
        let projects = ["app".to_string()].into();
        let groups = ["app", "mac:/wt/busy"].into();
        let closed = sidebar_closed_worktrees(true, &[space], &listed, &projects, &groups);
        let names: Vec<&str> = closed["app@mac"].iter().map(|(_, t)| t.name.as_str()).collect();
        assert_eq!(names, ["idle"], "a worktree with chats has its own group");

        // A worktree's group follows its project, whichever is newer.
        let parents = [("mac:/wt/busy".to_string(), "app".to_string())].into();
        let nested = nest_worktree_groups(
            vec![
                (Some(("mac:/wt/busy".into(), String::new())), vec![1]),
                (Some(("other".into(), String::new())), vec![2]),
                (Some(("app".into(), String::new())), vec![3]),
            ],
            &parents,
        );
        let order: Vec<u8> = nested.into_iter().flat_map(|(_, rows)| rows).collect();
        assert_eq!(order, [3, 1, 2]);
    }

    #[test]
    fn organize_checks_nest_and_hang_under_their_outer_group() {
        use super::{insert_parent_groups, toggle_organization};
        use std::collections::HashMap;
        use crate::settings::SidebarOrganization::*;
        assert_eq!(toggle_organization(ByProject, true), ProjectThenDevice);
        assert_eq!(toggle_organization(ByDevice, false), DeviceThenProject);
        assert_eq!(toggle_organization(ProjectThenDevice, false), ByDevice);
        assert_eq!(toggle_organization(DeviceThenProject, true), ByProject);
        assert_eq!(toggle_organization(ByProject, false), InOneList);
        assert_eq!(toggle_organization(InOneList, true), ByDevice);

        // Chats only in nested groups: each outer group gets an empty header
        // before its first, and its nested groups gather under it.
        let parents: HashMap<String, String> = [
            ("app@mac".to_string(), "app".to_string()),
            ("app@pi".to_string(), "app".to_string()),
            ("web@mac".to_string(), "web".to_string()),
        ]
        .into();
        let labels: HashMap<String, String> =
            [("app".to_string(), "App".to_string()), ("web".to_string(), "Web".to_string())].into();
        let mut groups = vec![
            (Some(("app@mac".to_string(), String::new())), vec![1u8]),
            (Some(("web@mac".to_string(), String::new())), vec![2]),
            (Some(("app@pi".to_string(), String::new())), vec![3]),
        ];
        insert_parent_groups(&mut groups, &parents, &labels);
        let keys = |groups: &[(Option<(String, String)>, Vec<u8>)]| {
            groups
                .iter()
                .map(|(group, _)| group.as_ref().unwrap().0.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(keys(&groups), ["app", "app@mac", "web", "web@mac", "app@pi"]);
        let groups = nest_worktree_groups(groups, &parents);
        assert_eq!(keys(&groups), ["app", "app@mac", "app@pi", "web", "web@mac"]);
    }

    fn group(device: &str, value: u8) -> (Option<(String, String)>, Vec<u8>) {
        (Some((device.into(), device.into())), vec![value])
    }

    fn chat(id: &str) -> commutator_proto::Chat {
        commutator_proto::Chat { child_kind: Default::default(), sleep: Default::default(),
            id: id.into(),
            device_id: "device".into(),
            title: None,
            archived: false,
            cwd: None,
            branch: None,
            checkout_id: None,
            source_context: None,
            config: None,
            last_message_preview: None,
            last_message_at: Some(Utc.timestamp_opt(10, 0).unwrap()),
            created_at: Utc.timestamp_opt(5, 0).unwrap(),
            harness_session_id: None,
            harness_session_cwd: None,
            harness_session_harness: None,
            parent_chat_id: None,
            space_id: None,
            last_seen_at: None,
            room_gen: None,
        }
    }

    #[test]
    fn equal_sidebar_timestamps_sort_by_stable_chat_id() {
        let alpha = chat("alpha");
        let beta = chat("beta");
        assert!(compare_sidebar_chats(SidebarSort::Created, &alpha, &beta).is_lt());
        assert!(compare_sidebar_chats(SidebarSort::LastUpdated, &alpha, &beta).is_lt());
    }

    #[test]
    fn agents_panel_puts_input_then_unseen_then_working_first() {
        use commutator_proto::ChatIndicator as S;
        let mut list = [S::Idle, S::Working, S::Completed, S::AwaitingInput];
        list.sort_by_key(|s| super::agents_rank(*s));
        assert_eq!(list, [S::AwaitingInput, S::Completed, S::Working, S::Idle]);
    }

    #[test]
    fn awaiting_input_wears_shepherds_red_apart_from_errored() {
        use commutator_proto::ChatIndicator as S;
        for theme in [crate::theme::Theme::dark(), crate::theme::Theme::light()] {
            let awaiting = super::status_dot_color(S::AwaitingInput, &theme);
            assert_eq!(awaiting, theme.danger);
            assert_ne!(awaiting, super::status_dot_color(S::Errored, &theme));
        }
    }

    #[test]
    fn current_device_is_promoted_without_resorting_remote_groups() {
        let mut groups = vec![
            group("recent-remote", 1),
            group("local", 2),
            group("older-remote", 3),
        ];

        promote_local_device_group(&mut groups, Some("local"));

        let order: Vec<_> = groups
            .iter()
            .map(|(group, _)| group.as_ref().unwrap().0.as_str())
            .collect();
        assert_eq!(order, ["local", "recent-remote", "older-remote"]);
    }

    #[test]
    fn missing_current_device_leaves_group_order_untouched() {
        let mut groups = vec![group("first", 1), group("second", 2)];
        let before = groups.clone();

        promote_local_device_group(&mut groups, Some("not-present"));

        assert_eq!(groups, before);
    }
}

/// Synthetic responses for the isolated native screenshot fixture only.
#[cfg(feature = "project-palette-fixture")]
impl Shell {
    pub fn fixture_project_responses(&mut self, cx: &mut Context<Self>) {
        if std::env::var_os("COMMUTATOR_FIXTURE_BACKGROUND").is_some() {
            self.composer
                .read(cx)
                .pickers()
                .clone()
                .update(cx, |pickers, cx| pickers.fixture_model_catalog(cx));
        }
        let Some(flow) = self.add_space.as_mut() else {
            return;
        };
        if flow.device.is_some() && !matches!(flow.drives, Loadable::Ready(_)) {
            flow.drives = Loadable::Ready(
                serde_json::from_value(serde_json::json!([
                    {"name":"Projects", "path":"/projects"},
                    {"name":"System", "path":"/"}
                ]))
                .unwrap(),
            );
            cx.notify();
        }
        if flow.step == ProjectStep::Folders && !matches!(flow.browser, Loadable::Ready(_)) {
            let path = flow
                .browser_path
                .clone()
                .unwrap_or_else(|| "/home/alex".into());
            if flow.browser_path.is_none() {
                flow.home = Some(path.clone());
            }
            let names = match path.as_str() {
                "/home/alex" => vec![
                    "Desktop",
                    "Documents",
                    "Downloads",
                    "Movies",
                    "Music",
                    "Pictures",
                    "Projects",
                    "Public",
                    "dotfiles",
                    "notes",
                    "sandbox",
                    "scratch",
                ],
                "/projects" | "/home/alex/Projects" => vec!["fieldnotes", "mobile-app", "website"],
                _ => vec!["assets", "docs", "src", "tests"],
            };
            flow.browser = Loadable::Ready(
                serde_json::from_value(serde_json::json!({
                    "path":path,
                    "entries":names.into_iter().map(|name| serde_json::json!({
                        "name":name,"isDir":true,"isRepo":name=="fieldnotes"
                    })).collect::<Vec<_>>()
                }))
                .unwrap(),
            );
            cx.notify();
        }
    }
}

#[cfg(test)]
mod project_flow_tests {
    use super::*;

    #[test]
    fn deep_crumb_trails_fold_all_but_the_deepest_folders() {
        let mut short = vec!["a", "b", "c"];
        assert!(fold_crumb_folders(&mut short).is_empty());
        assert_eq!(short, ["a", "b", "c"]);
        let mut deep = vec!["a", "b", "c", "d", "e"];
        assert_eq!(fold_crumb_folders(&mut deep), ["a", "b", "c"]);
        assert_eq!(deep, ["d", "e"]);
    }

    #[test]
    fn path_under_handles_posix_and_windows_drive_paths() {
        assert!(path_under("/media/a", "/"));
        assert!(path_under("/media/a", "/media"));
        assert!(!path_under("/media/ab", "/media/a"));
        // A drive-root crumb hides itself, not a sibling drive.
        assert!(path_under(r"D:\", r"D:\"));
        assert!(path_under(r"D:\Random", r"D:\"));
        assert!(!path_under(r"D:\Random2", r"D:\Random"));
        assert!(!path_under(r"C:\Random", r"D:\"));
        assert!(path_under(r"c:\Random\repo", r"C:\Random"));
        assert!(!path_under(r"C:\random\repo", r"C:\Random"));
        assert!(path_under(r"\\?\D:\Random", r"D:\"));
        assert!(path_under(r"D:\Random", r"\\?\D:\"));
        assert!(path_under(r"\\?\UNC\server\share\repo", r"\\server\share\"));
        assert!(!path_under(r"\\server\share2\repo", r"\\server\share\"));
        assert!(!path_under(r"\\other\share\repo", r"\\server\share\"));
    }

    #[gpui::test]
    fn devices_locations_folders_and_back_clear_stale_state(cx: &mut gpui::TestAppContext) {
        let data = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            gpui_base::init(cx);
            cx.set_global(Theme::default());
            crate::app_menus::init(cx);
        });
        let shell = cx.new(|cx| {
            let state = cx.new(|_| {
                let mut state = AppState::new();
                state.devices = serde_json::from_value(serde_json::json!([
                    {"id":"local","name":"Studio","platform":"macos","lastSeenAt":null},
                    {"id":"remote","name":"Server","platform":"linux","lastSeenAt":null}
                ]))
                .unwrap();
                state
            });
            Shell::new(
                state,
                EngineBootConfig {
                    data_dir: data.path().into(),
                    ipc_port: 0,
                    default_harness: commutator_proto::HarnessId::Mock,
                },
                cx,
            )
        });
        shell.update(cx, |shell, cx| {
            shell.open_add_space(cx);
            assert_eq!(shell.add_space.as_ref().unwrap().step, ProjectStep::Devices);
            assert!(shell.add_space.as_ref().unwrap().device.is_none());
            let search = shell.add_space.as_ref().unwrap().search.clone();
            search.update(cx, |input, cx| input.set_text("server", cx));
            assert_eq!(shell.add_space_devices(cx).len(), 1);
            shell.add_space_open_active(cx);
            let flow = shell.add_space.as_mut().unwrap();
            assert_eq!(flow.step, ProjectStep::Locations);
            assert_eq!(flow.device.as_ref().unwrap().id, "remote");
            assert!(flow.search.read(cx).is_empty());
            flow.drives = Loadable::Ready(vec![DriveEntry {
                name: "Projects".into(),
                path: "/projects".into(),
            }]);
            search.update(cx, |input, cx| input.set_text("projects", cx));
            shell.add_space_open_active(cx);
            let flow = shell.add_space.as_mut().unwrap();
            assert_eq!(flow.step, ProjectStep::Folders);
            assert_eq!(flow.browser_path.as_deref(), Some("/projects"));
            flow.browser = Loadable::Ready(FolderListing {
                path: "/projects".into(),
                entries: Vec::new(),
                truncated: false,
            });
            shell.add_space_go_up(cx);
            assert_eq!(
                shell.add_space.as_ref().unwrap().step,
                ProjectStep::Locations
            );
            assert!(shell.add_space.as_ref().unwrap().browser.ready().is_none());
            shell.add_space_go_up(cx);
            let flow = shell.add_space.as_ref().unwrap();
            assert_eq!(flow.step, ProjectStep::Devices);
            assert!(flow.device.is_none());
            assert!(flow.drives.ready().is_none());
            assert!(flow.search.read(cx).is_empty());
            // Slash navigation only applies to folders, never device search.
            search.update(cx, |input, cx| input.set_text("/projects/", cx));
            assert!(!shell.add_space_slash_descend(cx));
        });
    }

    #[gpui::test]
    fn this_desktop_picks_its_folder_in_the_system_panel(cx: &mut gpui::TestAppContext) {
        let data = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            gpui_base::init(cx);
            cx.set_global(Theme::default());
            crate::app_menus::init(cx);
        });
        let shell = cx.new(|cx| {
            let state = cx.new(|_| {
                let mut state = AppState::new();
                state.local_device_id = Some("local".into());
                state.devices = serde_json::from_value(serde_json::json!([
                    {"id":"local","name":"Studio","platform":"macos","lastSeenAt":null}
                ]))
                .unwrap();
                state
            });
            Shell::new(
                state,
                EngineBootConfig {
                    data_dir: data.path().into(),
                    ipc_port: 0,
                    default_harness: commutator_proto::HarnessId::Mock,
                },
                cx,
            )
        });
        shell.update(cx, |shell, cx| {
            shell.open_add_space(cx);
            shell.add_space_open_active(cx);
            assert_eq!(shell.add_space.as_ref().unwrap().step, ProjectStep::Devices);
        });
        assert!(cx.did_prompt_for_paths());
        cx.simulate_path_prompt_response(|_| None);
        cx.run_until_parked();
        shell.update(cx, |shell, _| assert!(shell.add_space.is_none()));
    }

    #[gpui::test]
    fn a_project_added_from_an_open_chat_is_the_one_selected(cx: &mut gpui::TestAppContext) {
        let data = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            crate::settings::init(crate::settings::UiSettings::default(), data.path(), cx);
            crate::history::init(
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
                cx,
            );
            gpui_base::init(cx);
            cx.set_global(Theme::default());
            crate::app_menus::init(cx);
        });
        let state = cx.new(|_| {
            let mut state = AppState::new();
            state.spaces = serde_json::from_value(serde_json::json!([
                {"id":"old","deviceId":"dev","path":"/old","createdAt":"2026-07-19T12:00:00Z"},
                {"id":"new","deviceId":"cloud-acct","path":"/home/user/new",
                 "createdAt":"2026-07-19T12:01:00Z"}
            ]))
            .unwrap();
            state.chats = serde_json::from_value(serde_json::json!([
                {"id":"chat","deviceId":"dev","spaceId":"old","archived":false,
                 "createdAt":"2026-07-19T12:00:00Z"}
            ]))
            .unwrap();
            state
        });
        let shell = cx.new(|cx| {
            Shell::new(
                state.clone(),
                EngineBootConfig {
                    data_dir: data.path().into(),
                    ipc_port: 0,
                    default_harness: commutator_proto::HarnessId::Mock,
                },
                cx,
            )
        });
        state.update(cx, |s, cx| {
            s.select_space(Some("old".into()), cx);
            s.select_chat(Some("chat".into()), cx);
        });
        // Leaving the chat restores the canvas's earlier pick ("old"); the
        // project just added must win over it.
        shell.update(cx, |shell, cx| shell.land_in_space("new".into(), cx));
        state.read_with(cx, |s, _| {
            assert_eq!(s.selected_chat, None);
            assert_eq!(s.selected_space.as_deref(), Some("new"));
        });
    }

}

#[cfg(test)]
mod home_folder_search_tests {
    use super::*;
    use gpui::TestAppContext;

    /// The engine side of a shell under test. ListFolders answers with
    /// `listing`; methods not being awaited answer `{}`.
    struct FakeEngine {
        runtime: tokio::runtime::Runtime,
        requests: tokio::sync::mpsc::Receiver<String>,
        replies: tokio::sync::mpsc::Sender<String>,
        listing: serde_json::Value,
    }

    impl FakeEngine {
        fn take(&mut self, method: &str, cx: &mut TestAppContext) -> Vec<serde_json::Value> {
            let mut found = Vec::new();
            loop {
                cx.run_until_parked();
                let Ok(request) = self.requests.try_recv() else {
                    return found;
                };
                let request: serde_json::Value = serde_json::from_str(&request).unwrap();
                if request["method"] == method {
                    found.push(request);
                } else if request["method"] == methods::LIST_FOLDERS {
                    let mut listing = self.listing.clone();
                    if let Some(path) = request["params"]["path"].as_str() {
                        listing["path"] = path.into();
                        listing["entries"] = serde_json::json!([]);
                    }
                    self.reply(&request, listing);
                } else {
                    self.reply(&request, serde_json::json!({}));
                }
            }
        }

        fn reply(&self, request: &serde_json::Value, ok: serde_json::Value) {
            self.send(serde_json::json!({ "id": request["id"], "ok": ok }));
        }

        fn fail(&self, request: &serde_json::Value, err: &str) {
            self.send(serde_json::json!({ "id": request["id"], "err": err }));
        }

        fn send(&self, reply: serde_json::Value) {
            // The client's reader task runs on this runtime: let it drain.
            self.runtime.block_on(async {
                self.replies.send(reply.to_string()).await.unwrap();
                while self.replies.capacity() < self.replies.max_capacity() {
                    tokio::task::yield_now().await;
                }
            });
        }
    }

    fn device(id: &str) -> Device {
        serde_json::from_value(serde_json::json!({
            "id": id, "name": id, "platform": "linux", "lastSeenAt": null,
        }))
        .unwrap()
    }

    /// A shell with the new-project picker open on `device` (local: "local").
    fn picker(
        cx: &mut TestAppContext,
        device_id: &str,
    ) -> (gpui::WindowHandle<Shell>, tempfile::TempDir, FakeEngine) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (out, requests) = tokio::sync::mpsc::channel(64);
        let (replies, inbound) = tokio::sync::mpsc::channel(64);
        let engine = {
            let _guard = runtime.enter();
            crate::state::EngineHandle::from_test_client(commutator_rpc::RpcClient::new(out, inbound))
        };
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            gpui_base::init(cx);
            cx.set_global(Theme::default());
            crate::app_menus::init(cx);
        });
        let data_dir = dir.path().to_path_buf();
        let window = cx.add_window(|_, cx| {
            let state = cx.new(|_| crate::state::AppState::new());
            Shell::new(
                state,
                crate::EngineBootConfig {
                    data_dir,
                    ipc_port: 0,
                    default_harness: commutator_proto::HarnessId::Mock,
                },
                cx,
            )
        });
        let picked = device(device_id);
        window
            .update(cx, |shell, _, cx| {
                shell.state.update(cx, |state, _| {
                    state.local_device_id = Some("local".into());
                    state.devices = vec![picked.clone()];
                    state.set_test_engine(engine);
                });
                shell.open_add_space(cx);
                shell.add_space_pick_device(picked, cx);
            })
            .unwrap();
        let fake = FakeEngine {
            runtime,
            requests,
            replies,
            listing: serde_json::json!({
                "path": "/home/me",
                "entries": [{ "name": "code", "isDir": true, "isRepo": false }],
            }),
        };
        (window, dir, fake)
    }

    fn go_home(window: gpui::WindowHandle<Shell>, cx: &mut TestAppContext) {
        window
            .update(cx, |shell, _, cx| {
                shell.add_space_goto_location("Home".into(), None, cx)
            })
            .unwrap();
    }

    fn type_query(window: gpui::WindowHandle<Shell>, query: &str, cx: &mut TestAppContext) {
        window
            .update(cx, |shell, _, cx| {
                let search = shell.add_space.as_ref().unwrap().search.clone();
                search.update(cx, |input, cx| input.set_text(query, cx));
            })
            .unwrap();
    }

    fn rows(window: gpui::WindowHandle<Shell>, cx: &mut TestAppContext) -> Vec<FolderRow> {
        window
            .read_with(cx, |shell, cx| shell.add_space_folder_rows(cx))
            .unwrap()
    }

    fn found(path: &str, relative: &str, is_repo: bool) -> serde_json::Value {
        serde_json::json!({ "path": path, "relative": relative, "isRepo": is_repo })
    }

    fn begin_home_search(
        cx: &mut TestAppContext,
    ) -> (
        gpui::WindowHandle<Shell>,
        tempfile::TempDir,
        FakeEngine,
        serde_json::Value,
    ) {
        let (window, dir, mut engine) = picker(cx, "remote");
        go_home(window, cx);
        let warm = engine.take(methods::SEARCH_HOME_FOLDERS, cx);
        assert_eq!(warm.len(), 1);
        engine.reply(
            &warm[0],
            serde_json::json!({ "matches": [], "indexing": true }),
        );
        cx.run_until_parked();
        // Merely warming Home must not start polling an empty query.
        cx.executor().advance_clock(Duration::from_secs(10));
        assert!(engine.take(methods::SEARCH_HOME_FOLDERS, cx).is_empty());
        type_query(window, "comet", cx);
        let request = engine.take(methods::SEARCH_HOME_FOLDERS, cx);
        assert_eq!(request.len(), 1);
        (window, dir, engine, request.into_iter().next().unwrap())
    }

    #[gpui::test]
    fn home_search_refreshes_with_capped_backoff_and_no_overlapping_requests(
        cx: &mut TestAppContext,
    ) {
        let (window, _dir, mut engine, first) = begin_home_search(cx);
        engine.reply(
            &first,
            serde_json::json!({ "matches": [], "indexing": true }),
        );
        cx.run_until_parked();
        assert!(rows(window, cx).is_empty());
        let comet = found("/home/me/dev/comet", "dev/comet", true);
        for (round, millis) in [500, 1000, 2000, 2000].into_iter().enumerate() {
            cx.executor()
                .advance_clock(Duration::from_millis(millis - 1));
            assert!(engine.take(methods::SEARCH_HOME_FOLDERS, cx).is_empty());
            cx.executor().advance_clock(Duration::from_millis(1));
            let requests = engine.take(methods::SEARCH_HOME_FOLDERS, cx);
            assert_eq!(requests.len(), 1);
            assert_eq!(requests[0]["params"], first["params"]);
            assert_eq!(requests[0]["params"]["targetDeviceId"], "remote");
            // A slow response does not queue more requests or erase rows.
            let partial = rows(window, cx);
            cx.executor().advance_clock(Duration::from_secs(10));
            assert!(engine.take(methods::SEARCH_HOME_FOLDERS, cx).is_empty());
            assert_eq!(rows(window, cx), partial);
            let matches = if round == 0 {
                vec![comet.clone()]
            } else {
                vec![
                    found("/home/me/new/comet", "new/comet", true),
                    comet.clone(),
                ]
            };
            engine.reply(
                &requests[0],
                serde_json::json!({
                    "matches": matches, "indexing": round < 3,
                }),
            );
            cx.run_until_parked();
            window
                .read_with(cx, |shell, cx| {
                    let flow = shell.add_space.as_ref().unwrap();
                    assert_eq!(flow.home_search.indexing, round < 3);
                    assert!(!flow.home_search.loading);
                    // The original selected folder survives result reordering.
                    assert!(matches!(
                        &shell.add_space_folder_rows(cx)[flow.active],
                        FolderRow::Home(found) if found.relative == "dev/comet"
                    ));
                })
                .unwrap();
        }
        assert_eq!(rows(window, cx).len(), 2);
        cx.executor().advance_clock(Duration::from_secs(10));
        assert!(engine.take(methods::SEARCH_HOME_FOLDERS, cx).is_empty());
    }

    #[gpui::test]
    fn home_search_cancels_retries_on_edits_navigation_and_close(cx: &mut TestAppContext) {
        for action in ["clear", "short", "path", "drive", "device", "close"] {
            let (window, _dir, mut engine, first) = begin_home_search(cx);
            engine.reply(
                &first,
                serde_json::json!({ "matches": [], "indexing": true }),
            );
            cx.run_until_parked();
            match action {
                "clear" => type_query(window, "", cx),
                "short" => type_query(window, "c", cx),
                "path" => type_query(window, "/mnt/data", cx),
                _ => window
                    .update(cx, |shell, _, cx| match action {
                        "drive" => shell.add_space_goto_location(
                            "Data".into(),
                            Some("/mnt/data".into()),
                            cx,
                        ),
                        "device" => {
                            shell.add_space_back_to(ProjectStep::Devices, cx);
                            shell.add_space_pick_device(device("local"), cx);
                        }
                        "close" => shell.close_add_space(cx),
                        _ => unreachable!(),
                    })
                    .unwrap(),
            }
            cx.executor().advance_clock(Duration::from_secs(10));
            assert!(
                engine.take(methods::SEARCH_HOME_FOLDERS, cx).is_empty(),
                "{action}"
            );
            window
                .read_with(cx, |shell, _| {
                    assert!(
                        !shell
                            .add_space
                            .as_ref()
                            .is_some_and(|flow| flow.home_search.indexing)
                    );
                })
                .unwrap();
        }
    }

    #[gpui::test]
    fn new_home_query_resets_backoff_and_ignores_in_flight_answers(cx: &mut TestAppContext) {
        let (window, _dir, mut engine, first) = begin_home_search(cx);
        engine.reply(
            &first,
            serde_json::json!({ "matches": [], "indexing": true }),
        );
        cx.run_until_parked();
        cx.executor().advance_clock(HOME_FOLDER_INDEX_RETRY);
        let stale = engine.take(methods::SEARCH_HOME_FOLDERS, cx);
        assert_eq!(stale.len(), 1);
        type_query(window, "updated", cx);
        let updated = engine.take(methods::SEARCH_HOME_FOLDERS, cx);
        assert_eq!(updated.len(), 1);
        assert_eq!(updated[0]["params"]["query"], "updated");
        engine.reply(
            &updated[0],
            serde_json::json!({ "matches": [], "indexing": true }),
        );
        engine.reply(
            &stale[0],
            serde_json::json!({
                "matches": [found("/home/me/dev/comet", "dev/comet", true)], "indexing": true,
            }),
        );
        cx.run_until_parked();
        assert!(rows(window, cx).is_empty());
        cx.executor()
            .advance_clock(HOME_FOLDER_INDEX_RETRY - Duration::from_millis(1));
        assert!(engine.take(methods::SEARCH_HOME_FOLDERS, cx).is_empty());
        cx.executor().advance_clock(Duration::from_millis(1));
        let retry = engine.take(methods::SEARCH_HOME_FOLDERS, cx);
        assert_eq!(retry.len(), 1);
        assert_eq!(retry[0]["params"], updated[0]["params"]);
        engine.reply(
            &retry[0],
            serde_json::json!({ "matches": [], "indexing": false }),
        );
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_secs(10));
        assert!(engine.take(methods::SEARCH_HOME_FOLDERS, cx).is_empty());
    }

    #[gpui::test]
    fn home_search_stops_retrying_after_errors(cx: &mut TestAppContext) {
        for error in ["failed", "unsupported", "decode"] {
            let (window, _dir, mut engine, first) = begin_home_search(cx);
            engine.reply(
                &first,
                serde_json::json!({ "matches": [], "indexing": true }),
            );
            cx.run_until_parked();
            cx.executor().advance_clock(HOME_FOLDER_INDEX_RETRY);
            let retry = engine.take(methods::SEARCH_HOME_FOLDERS, cx);
            assert_eq!(retry.len(), 1);
            match error {
                "failed" => engine.fail(&retry[0], "search failed"),
                "unsupported" => engine.fail(&retry[0], "unknown method: SearchHomeFolders"),
                "decode" => engine.reply(&retry[0], serde_json::json!({})),
                _ => unreachable!(),
            }
            cx.run_until_parked();
            window
                .read_with(cx, |shell, _| {
                    let search = &shell.add_space.as_ref().unwrap().home_search;
                    assert!(!search.indexing);
                    assert!(!search.loading);
                })
                .unwrap();
            cx.executor().advance_clock(Duration::from_secs(10));
            assert!(
                engine.take(methods::SEARCH_HOME_FOLDERS, cx).is_empty(),
                "{error}"
            );
        }
    }

    #[gpui::test]
    fn home_warms_on_entry_and_lists_matches_below_the_open_folder(cx: &mut TestAppContext) {
        let (window, _dir, mut engine) = picker(cx, "local");
        go_home(window, cx);
        let warm = engine.take(methods::SEARCH_HOME_FOLDERS, cx);
        assert_eq!(warm.len(), 1);
        assert_eq!(warm[0]["params"]["query"], "");
        assert!(warm[0]["params"].get("targetDeviceId").is_none());
        engine.reply(
            &warm[0],
            serde_json::json!({ "matches": [], "indexing": true }),
        );

        type_query(window, "c", cx);
        assert!(engine.take(methods::SEARCH_HOME_FOLDERS, cx).is_empty());
        type_query(window, "co", cx);
        let search = engine.take(methods::SEARCH_HOME_FOLDERS, cx);
        assert_eq!(search[0]["params"]["query"], "co");
        engine.reply(
            &search[0],
            serde_json::json!({
                "matches": [
                    found("/home/me/code", "code", false),
                    found("/home/me/dev/comet", "dev/comet", true),
                ],
                "indexing": false,
            }),
        );
        cx.run_until_parked();
        // The open folder's own `code` is listed once, as a local row.
        let rows = rows(window, cx);
        assert_eq!(rows.len(), 2);
        assert!(matches!(&rows[0], FolderRow::Local(entry) if entry.name == "code"));
        assert!(matches!(&rows[1], FolderRow::Home(m) if m.relative == "dev/comet" && m.is_repo));
    }

    #[gpui::test]
    fn remote_windows_home_matches_navigate_and_reuse_existing_spaces(cx: &mut TestAppContext) {
        for (home, extended_home) in [
            (r"C:\Users\Ana", r"\\?\C:\Users\Ana"),
            (r"\\server\share\Ana", r"\\?\UNC\server\share\Ana"),
        ] {
            let (window, _dir, mut engine) = picker(cx, "remote");
            cx.update(|cx| {
                crate::history::init(
                    Default::default(),
                    Default::default(),
                    Default::default(),
                    Default::default(),
                    cx,
                );
            });
            engine.listing["path"] = home.into();
            go_home(window, cx);
            let warm = engine.take(methods::SEARCH_HOME_FOLDERS, cx);
            engine.reply(
                &warm[0],
                serde_json::json!({ "matches": [], "indexing": false }),
            );
            type_query(window, "co", cx);
            let search = engine.take(methods::SEARCH_HOME_FOLDERS, cx);
            let code = format!("{extended_home}\\code");
            let comet = format!("{code}\\comet");
            engine.reply(
                &search[0],
                serde_json::json!({
                    "matches": [found(&code, "code", false), found(&comet, "code/comet", true)],
                    "indexing": false,
                }),
            );
            cx.run_until_parked();
            // Plain ListFolders and extended SearchHomeFolders paths refer
            // to the same local row; only the nested match is added.
            let listed = rows(window, cx);
            assert_eq!(listed.len(), 2);
            assert!(matches!(&listed[0], FolderRow::Local(entry) if entry.name == "code"));
            window
                .update(cx, |shell, _, cx| {
                    shell.add_space.as_mut().unwrap().active = 1;
                    shell.add_space_open_active(cx);
                })
                .unwrap();
            let browse = engine.take(methods::LIST_FOLDERS, cx);
            assert_eq!(browse[0]["params"]["path"], comet);
            assert_eq!(browse[0]["params"]["targetDeviceId"], "remote");
            engine.reply(
                &browse[0],
                serde_json::json!({
                    "path": comet,
                    "entries": [{ "name": "src", "isDir": true, "isRepo": false }],
                }),
            );
            cx.run_until_parked();
            window
                .update(cx, |shell, _, cx| shell.add_space_open_active(cx))
                .unwrap();
            let child = engine.take(methods::LIST_FOLDERS, cx);
            assert_eq!(child[0]["params"]["path"], format!("{comet}\\src"));
            engine.reply(
                &child[0],
                serde_json::json!({ "path": format!("{comet}\\src"), "entries": [] }),
            );
            cx.run_until_parked();
            window
                .update(cx, |shell, _, cx| shell.add_space_go_up(cx))
                .unwrap();
            let parent = engine.take(methods::LIST_FOLDERS, cx);
            assert_eq!(parent[0]["params"]["path"], comet);
            engine.reply(
                &parent[0],
                serde_json::json!({ "path": comet, "entries": [] }),
            );
            cx.run_until_parked();
            window.update(cx, |shell, _, cx| {
                shell.state.update(cx, |state, _| {
                    state.spaces.push(serde_json::from_value(serde_json::json!({
                        "id": "existing", "deviceId": "remote", "path": format!("{home}\\code\\comet"),
                        "gitDetected": true, "createdAt": "2026-09-20T00:00:00Z",
                    })).unwrap());
                });
                shell.submit_add_space(cx);
                assert!(shell.add_space.is_none());
                assert_eq!(shell.state.read(cx).selected_space.as_deref(), Some("existing"));
                assert_eq!(shell.state.read(cx).spaces.len(), 1);
            }).unwrap();
            assert!(engine.take(methods::MUTATE, cx).is_empty());
        }
    }

    #[gpui::test]
    fn opening_a_home_match_browses_it(cx: &mut TestAppContext) {
        let (window, _dir, mut engine) = picker(cx, "local");
        go_home(window, cx);
        engine.take(methods::SEARCH_HOME_FOLDERS, cx);
        type_query(window, "comet", cx);
        let search = engine.take(methods::SEARCH_HOME_FOLDERS, cx);
        engine.reply(
            &search[0],
            serde_json::json!({
                "matches": [found("/home/me/dev/comet", "dev/comet", true)],
                "indexing": false,
            }),
        );
        cx.run_until_parked();
        window
            .update(cx, |shell, _, cx| shell.add_space_open_active(cx))
            .unwrap();
        let browse = engine.take(methods::LIST_FOLDERS, cx);
        assert_eq!(browse[0]["params"]["path"], "/home/me/dev/comet");
        window
            .read_with(cx, |shell, _| {
                let flow = shell.add_space.as_ref().unwrap();
                assert!(flow.browser_repo);
            })
            .unwrap();
    }

    #[gpui::test]
    fn closing_or_leaving_home_releases_the_index(cx: &mut TestAppContext) {
        let (window, _dir, mut engine) = picker(cx, "remote");
        go_home(window, cx);
        let warm = engine.take(methods::SEARCH_HOME_FOLDERS, cx);
        assert_eq!(warm[0]["params"]["targetDeviceId"], "remote");
        // A drive location neither searches nor keeps the home index.
        window
            .update(cx, |shell, _, cx| {
                shell.add_space_goto_location("Data".into(), Some("/mnt/data".into()), cx)
            })
            .unwrap();
        let released = engine.take(methods::RELEASE_HOME_FOLDER_SEARCH, cx);
        assert_eq!(released.len(), 1);
        assert_eq!(released[0]["params"]["targetDeviceId"], "remote");
        type_query(window, "comet", cx);
        assert!(engine.take(methods::SEARCH_HOME_FOLDERS, cx).is_empty());

        go_home(window, cx);
        engine.take(methods::SEARCH_HOME_FOLDERS, cx);
        window
            .update(cx, |shell, _, cx| shell.close_add_space(cx))
            .unwrap();
        assert_eq!(
            engine.take(methods::RELEASE_HOME_FOLDER_SEARCH, cx).len(),
            1
        );
        // Nothing left to release.
        window
            .update(cx, |shell, _, cx| shell.close_add_space(cx))
            .unwrap();
        assert!(
            engine
                .take(methods::RELEASE_HOME_FOLDER_SEARCH, cx)
                .is_empty()
        );
    }

    #[gpui::test]
    fn an_older_host_is_not_asked_again(cx: &mut TestAppContext) {
        let (window, _dir, mut engine) = picker(cx, "local");
        go_home(window, cx);
        let warm = engine.take(methods::SEARCH_HOME_FOLDERS, cx);
        engine.fail(&warm[0], "unknown method: SearchHomeFolders");
        cx.run_until_parked();
        type_query(window, "comet", cx);
        assert!(engine.take(methods::SEARCH_HOME_FOLDERS, cx).is_empty());
        window
            .update(cx, |shell, _, cx| shell.close_add_space(cx))
            .unwrap();
        assert!(
            engine
                .take(methods::RELEASE_HOME_FOLDER_SEARCH, cx)
                .is_empty()
        );
    }

    #[test]
    fn a_pasted_git_remote_offers_a_clone_named_owner_slash_repo() {
        for (query, label) in [
            ("https://github.com/acme/app", "acme/app"),
            ("https://github.com/acme/app.git", "acme/app"),
            ("https://gitlab.com/acme/app/", "acme/app"),
            ("git@github.com:acme/app.git", "acme/app"),
            ("ssh://git@github.com/acme/app", "acme/app"),
        ] {
            let url = git_url(query).unwrap_or_else(|| panic!("{query} is a remote"));
            assert_eq!(git_url_label(&url), label, "{query}");
        }
        for query in [
            "app",
            "acme/app",
            "~/code",
            "/Users/me/code",
            "https://github.com/acme",
            "a b",
        ] {
            assert_eq!(git_url(query), None, "{query} is not a remote");
        }
    }
}

#[cfg(test)]
mod project_order_tests {
    use super::*;

    #[test]
    fn a_project_shows_its_most_pressing_status() {
        use ChatIndicator::*;
        assert_eq!(project_tree_status([Working, Completed, Idle]), Completed);
        assert_eq!(project_tree_status([]), Idle);
    }
}
