//! Per-turn git checkpoints of a chat's checkout (`ListCheckpoints`,
//! `GetCheckpointDiff`, `RollbackToCheckpoint`).

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// When a checkpoint was taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CheckpointPhase {
    /// As a user prompt started the turn.
    TurnStart,
    /// As the turn's `Done` closed it.
    TurnEnd,
    /// The working tree a rollback replaced: rolling back to it undoes the rollback.
    BeforeRollback,
}

/// One snapshot of a chat's working tree (tracked + untracked, not ignored).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Checkpoint {
    /// Per chat, increasing.
    pub id: u64,
    /// The chat's turn it belongs to, from 1.
    pub turn: u32,
    pub phase: CheckpointPhase,
    /// `refs/commutator/checkpoints/{chatId}/{id}` in the engine's checkpoint
    /// store for this repository (not the checkout's own refs).
    pub git_ref: String,
    pub commit: String,
    /// Worktree root the snapshot was taken of.
    pub cwd: String,
    pub created_at: DateTime<Utc>,
    /// Paths that differ from the chat's previous checkpoint in the same
    /// checkout; `None` for the first one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files_changed: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListCheckpointsRequest {
    pub chat_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListCheckpointsResponse {
    /// Oldest first.
    pub checkpoints: Vec<Checkpoint>,
}

/// Answered with a [`crate::CheckoutDiff`] (3 MiB patch cap).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GetCheckpointDiffRequest {
    pub chat_id: String,
    pub from: u64,
    /// Another checkpoint; absent: the current working tree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RollbackToCheckpointRequest {
    pub chat_id: String,
    pub checkpoint_id: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RollbackToCheckpointResponse {
    pub restored: Checkpoint,
    /// The tree the rollback replaced ([`CheckpointPhase::BeforeRollback`]).
    pub before: Checkpoint,
    /// Files written back from the checkpoint.
    pub files_restored: u32,
    /// Files removed because the checkpoint did not have them.
    pub files_deleted: u32,
}

// ---------------------------------------------------------------------------
// Checkpoints → turns
// ---------------------------------------------------------------------------

/// One finished turn the checkpoints cover.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnRange {
    pub turn: u32,
    /// The turn's start and end checkpoint ids.
    pub from: u64,
    pub to: u64,
    pub started_ms: i64,
    pub ended_ms: i64,
    /// The end checkpoint said nothing differs from the start: no diff to fetch.
    pub unchanged: bool,
}

/// Turns with both a start and an end checkpoint, oldest first.
pub fn turn_ranges(checkpoints: &[Checkpoint]) -> Vec<TurnRange> {
    let mut out = Vec::new();
    for (ix, end) in checkpoints.iter().enumerate() {
        if end.phase != CheckpointPhase::TurnEnd {
            continue;
        }
        let Some((start_ix, start)) = checkpoints[..ix]
            .iter()
            .enumerate()
            .rev()
            .find(|(_, c)| c.phase == CheckpointPhase::TurnStart && c.turn == end.turn)
        else {
            continue;
        };
        // `files_changed` counts against the previous checkpoint in the same
        // checkout; it speaks for the turn only when that one is its start.
        // A gap in the ids is a replaced end (a second Done drops the first):
        // the count then is against that end, not the start.
        let previous_is_start = end.id - start.id == (ix - start_ix) as u64
            && checkpoints[start_ix + 1..ix]
                .iter()
                .all(|c| c.cwd != end.cwd);
        out.push(TurnRange {
            turn: end.turn,
            from: start.id,
            to: end.id,
            started_ms: start.created_at.timestamp_millis(),
            ended_ms: end.created_at.timestamp_millis(),
            unchanged: previous_is_start && end.files_changed == Some(0),
        });
    }
    out.sort_by_key(|r| r.ended_ms);
    out
}

/// The message that started a turn: the last one sent before its start
/// checkpoint (`sent_ms` in transcript order). The slack absorbs clock skew
/// between the sending device and the engine.
pub fn prompt_ix(range: &TurnRange, sent_ms: &[i64]) -> Option<usize> {
    const SKEW_MS: i64 = 2_000;
    sent_ms
        .iter()
        .rposition(|&at| at <= range.started_ms + SKEW_MS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_shape_is_camel_case() {
        let value = serde_json::to_value(RollbackToCheckpointRequest {
            chat_id: "c".into(),
            checkpoint_id: 3,
        })
        .unwrap();
        assert_eq!(value, serde_json::json!({"chatId": "c", "checkpointId": 3}));
        assert_eq!(
            serde_json::to_value(CheckpointPhase::BeforeRollback).unwrap(),
            "beforeRollback"
        );
    }
}
