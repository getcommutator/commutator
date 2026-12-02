//! Automations: prompts a device's engine runs on a schedule, each run a new
//! chat on that device (Settings → Automations). Private state of the engine
//! that runs them, like Project Actions: listed, saved and run over
//! relay-forwardable RPCs naming the device.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::{AccessMode, HarnessId};

/// When an automation runs, in the host's local time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AutomationSchedule {
    /// Every `minutes`, counted from the last run (or from when it was saved).
    #[serde(rename_all = "camelCase")]
    Interval { minutes: u32 },
    /// At `at` ("HH:MM") on `weekdays` (0 is Sunday; none is every day).
    #[serde(rename_all = "camelCase")]
    Daily {
        at: String,
        #[serde(default)]
        weekdays: Vec<u8>,
    },
    /// At `run_at`, then never again.
    #[serde(rename_all = "camelCase")]
    Once { run_at: DateTime<Utc> },
    /// A five-field cron line: minute hour day-of-month month day-of-week.
    #[serde(rename_all = "camelCase")]
    Cron { line: String },
}

/// What the person edits; the engine adds the id and the run times.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutomationDraft {
    pub name: String,
    pub prompt: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    pub schedule: AutomationSchedule,
    /// The project (a space on the host) a run starts in; `None` runs it
    /// project-less, in the host's home.
    #[serde(default)]
    pub space_id: Option<String>,
    /// Each run in a new worktree of the project, from its HEAD.
    #[serde(default)]
    pub worktree: bool,
    pub harness: HarnessId,
    /// `None`: the harness's default model.
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub access: AccessMode,
    /// A shell command run in the project's folder before a scheduled run:
    /// exit 0 runs it, anything else skips it. Run now skips it.
    #[serde(default)]
    pub precheck: Option<String>,
    /// How many minutes late a scheduled run may still start; later it is
    /// recorded as missed. `None`: [`AUTOMATION_DEFAULT_GRACE_MINUTES`].
    #[serde(default)]
    pub grace_minutes: Option<u32>,
}

pub const AUTOMATION_DEFAULT_GRACE_MINUTES: u32 = 10;

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Automation {
    pub id: String,
    #[serde(flatten)]
    pub draft: AutomationDraft,
    /// `None`: nothing planned (disabled, or a once that has run).
    #[serde(default)]
    pub next_run: Option<DateTime<Utc>>,
    #[serde(default)]
    pub last_run: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AutomationTrigger {
    Scheduled,
    Manual,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AutomationRunStatus {
    /// Its chat was made and the prompt sent.
    Started,
    /// The precheck said no.
    SkippedPrecheck,
    /// Due while the engine was down or asleep, past the grace.
    SkippedMissed,
    Failed,
}

/// One firing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutomationRun {
    pub id: String,
    pub automation_id: String,
    pub trigger: AutomationTrigger,
    pub status: AutomationRunStatus,
    pub at: DateTime<Utc>,
    #[serde(default)]
    pub due: Option<DateTime<Utc>>,
    /// The chat the run started.
    #[serde(default)]
    pub chat_id: Option<String>,
    /// The precheck's output, when it ran.
    #[serde(default)]
    pub precheck_output: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
}

/// A device's automations and their recent runs, newest run first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutomationsSnapshot {
    pub automations: Vec<Automation>,
    pub runs: Vec<AutomationRun>,
}
