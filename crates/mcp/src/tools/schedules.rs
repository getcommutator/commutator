//! Scheduled tasks: an agent's way to the person's Automations (Settings →
//! Automations) on this device. Each run is a new chat with the task's
//! prompt as its first message, made by the engine's scheduler.
//!
//! A task an agent makes runs with its own chat's agent, model, access mode
//! and project, so nothing it schedules can do more than it can; and it
//! changes only a task that trusts no more than its chat does (a prompt
//! swapped into a more trusting task would run with that trust).

use anyhow::{Context, bail};
use commutator_proto::{
    AccessMode, Automation, AutomationDraft, AutomationSchedule, AutomationsSnapshot,
};
use commutator_rpc::methods;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{ToolDef, Tools};

pub(super) const SCHEDULE_TASK: &str = "schedule_task";
pub(super) const LIST_SCHEDULED_TASKS: &str = "list_scheduled_tasks";
pub(super) const DELETE_SCHEDULED_TASK: &str = "delete_scheduled_task";
/// All offered to a chat's agent only: a task takes its chat's settings.
pub(super) const NAMES: [&str; 3] = [SCHEDULE_TASK, LIST_SCHEDULED_TASKS, DELETE_SCHEDULED_TASK];

pub(super) fn catalog() -> Vec<ToolDef> {
    vec![
        ToolDef {
            name: SCHEDULE_TASK,
            description: concat!(
                "Schedule a prompt to run on this device (an Automation, in Settings → Automations): each run starts a new chat with `prompt` as its first message, ",
                "in this chat's project (in a fresh worktree of it with `worktree`), with this chat's agent, model and access mode. ",
                "Write the prompt for a chat that remembers nothing of this one. Times are this device's local time. ",
                "`task_id` (from list_scheduled_tasks) changes one: only the fields given; `enabled: false` pauses it. Returns its next run."
            ),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "task_id": { "type": "string", "description": "Change this task instead of making one." },
                    "name": { "type": "string", "description": "Shown in Automations and as each run's chat title, at most 120 characters." },
                    "prompt": { "type": "string", "description": "Each run's first message." },
                    "schedule": {
                        "type": "object",
                        "description": "{kind: \"interval\", minutes} counted from the last run; {kind: \"daily\", at: \"HH:MM\", weekdays: [0-6, 0 is Sunday; empty is every day]}; {kind: \"once\", runAt: RFC 3339}; {kind: \"cron\", line: \"m h dom mon dow\"}.",
                        "properties": { "kind": { "type": "string", "enum": ["interval", "daily", "once", "cron"] } },
                        "required": ["kind"]
                    },
                    "enabled": { "type": "boolean", "description": "Default true; false pauses it." },
                    "worktree": { "type": "boolean", "description": "Each run in a new worktree of the project (default false)." },
                    "precheck": { "type": "string", "description": "A shell command run in the project before a scheduled run: exit 0 runs it, anything else skips it." }
                }
            }),
        },
        ToolDef {
            name: LIST_SCHEDULED_TASKS,
            description: "This device's scheduled tasks (Automations): each with its id, name, prompt, schedule, whether it's on, its next and last run, and its latest runs (status, and the chat each made).",
            input_schema: json!({ "type": "object", "properties": {} }),
        },
        ToolDef {
            name: DELETE_SCHEDULED_TASK,
            description: "Delete a scheduled task by id (from list_scheduled_tasks): it never runs again. To pause one instead, schedule_task with enabled: false.",
            input_schema: json!({
                "type": "object",
                "properties": { "task_id": { "type": "string" } },
                "required": ["task_id"]
            }),
        },
    ]
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ScheduleArgs {
    #[serde(default)]
    task_id: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    prompt: Option<String>,
    #[serde(default)]
    schedule: Option<AutomationSchedule>,
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(default)]
    worktree: Option<bool>,
    #[serde(default)]
    precheck: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DeleteArgs {
    task_id: String,
}

/// How much a mode trusts the agent, least first.
fn trust(access: AccessMode) -> usize {
    AccessMode::WITH_AUTO
        .iter()
        .position(|a| *a == access)
        .unwrap_or(usize::MAX)
}

/// Runs kept per task in a list.
const RUNS_LISTED: usize = 3;

impl Tools {
    #[inline(never)]
    pub(super) fn schedules_boxed<'a>(
        &'a self,
        tool: &'a str,
        args: Value,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Value, String>> + Send + 'a>>
    {
        Box::pin(async move {
            let args = if args.is_null() { json!({}) } else { args };
            let invalid = |e: serde_json::Error| format!("invalid arguments: {e}");
            let result = match tool {
                SCHEDULE_TASK => {
                    self.schedule_task(serde_json::from_value(args).map_err(invalid)?)
                        .await
                }
                LIST_SCHEDULED_TASKS => self.automations().await.map(|s| listed(&s)),
                _ => {
                    let args: DeleteArgs = serde_json::from_value(args).map_err(invalid)?;
                    self.automation_rpc(methods::DELETE_AUTOMATION, json!({ "id": args.task_id }))
                        .await
                        .map(|s| listed(&s))
                }
            };
            result.map_err(|e| format!("{e:#}"))
        })
    }

    async fn schedule_task(&self, args: ScheduleArgs) -> anyhow::Result<Value> {
        let chat_id = self.commutator.origin().chat_id.clone().context(
            "only a chat's agent can schedule a task: it runs with that chat's settings",
        )?;
        let chat = self.commutator.resolve_chat(&chat_id).await?;
        let config = chat
            .config
            .context("this chat has no agent settings yet to schedule with")?;
        let draft = match &args.task_id {
            Some(id) => {
                let current = self
                    .automations()
                    .await?
                    .automations
                    .into_iter()
                    .find(|a| &a.id == id)
                    .with_context(|| format!("no scheduled task {id}: see list_scheduled_tasks"))?;
                if trust(current.draft.access) > trust(config.access) {
                    bail!(
                        "{id} runs with more access than this chat has: change it in Settings → Automations"
                    );
                }
                current.draft
            }
            None => AutomationDraft {
                name: args.name.clone().context("name: what to call it")?,
                prompt: args
                    .prompt
                    .clone()
                    .context("prompt: each run's first message")?,
                enabled: true,
                schedule: args.schedule.clone().context("schedule: when it runs")?,
                space_id: chat.space_id.clone(),
                worktree: false,
                harness: config.harness,
                model: config.model.clone(),
                access: config.access,
                precheck: None,
                grace_minutes: None,
            },
        };
        let draft = AutomationDraft {
            name: args.name.unwrap_or(draft.name),
            prompt: args.prompt.unwrap_or(draft.prompt),
            enabled: args.enabled.unwrap_or(draft.enabled),
            schedule: args.schedule.unwrap_or(draft.schedule),
            worktree: args.worktree.unwrap_or(draft.worktree),
            precheck: args.precheck.or(draft.precheck),
            ..draft
        };
        let before: Vec<String> = match &args.task_id {
            Some(_) => Vec::new(),
            None => self
                .automations()
                .await?
                .automations
                .into_iter()
                .map(|a| a.id)
                .collect(),
        };
        let snapshot = self
            .automation_rpc(
                methods::SAVE_AUTOMATION,
                json!({ "id": args.task_id, "automation": draft }),
            )
            .await?;
        // The one saved: by id, or the one that wasn't there before.
        let saved = snapshot
            .automations
            .iter()
            .find(|a| match &args.task_id {
                Some(id) => &a.id == id,
                None => !before.contains(&a.id),
            })
            .context("saved, but it isn't listed: see list_scheduled_tasks")?;
        Ok(task(saved, &snapshot))
    }

    async fn automations(&self) -> anyhow::Result<AutomationsSnapshot> {
        self.automation_rpc(methods::LIST_AUTOMATIONS, json!({}))
            .await
    }

    async fn automation_rpc(
        &self,
        method: &str,
        params: Value,
    ) -> anyhow::Result<AutomationsSnapshot> {
        let value = self
            .commutator
            .call_rpc(method, params)
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        serde_json::from_value(value).context("automations: unexpected shape")
    }
}

fn listed(snapshot: &AutomationsSnapshot) -> Value {
    json!({
        "tasks": snapshot.automations.iter().map(|a| task(a, snapshot)).collect::<Vec<_>>()
    })
}

fn task(a: &Automation, snapshot: &AutomationsSnapshot) -> Value {
    let runs: Vec<Value> = snapshot
        .runs
        .iter()
        .filter(|r| r.automation_id == a.id)
        .take(RUNS_LISTED)
        .map(|r| serde_json::to_value(r).unwrap_or(Value::Null))
        .collect();
    json!({
        "id": a.id,
        "name": a.draft.name,
        "prompt": a.draft.prompt,
        "schedule": a.draft.schedule,
        "enabled": a.draft.enabled,
        "worktree": a.draft.worktree,
        "projectId": a.draft.space_id,
        "harness": a.draft.harness,
        "model": a.draft.model,
        "access": a.draft.access,
        "precheck": a.draft.precheck,
        "nextRun": a.next_run,
        "lastRun": a.last_run,
        "runs": runs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_names_match() {
        assert_eq!(catalog().iter().map(|d| d.name).collect::<Vec<_>>(), NAMES);
    }

    #[test]
    fn trust_follows_the_pickers_order() {
        assert!(trust(AccessMode::Supervised) < trust(AccessMode::AutoAcceptEdits));
        assert!(trust(AccessMode::AutoAcceptEdits) < trust(AccessMode::Auto));
        assert!(trust(AccessMode::Auto) < trust(AccessMode::FullAccess));
    }

    #[test]
    fn schedules_parse_as_the_engine_reads_them() {
        let args: ScheduleArgs = serde_json::from_value(json!({
            "name": "n", "prompt": "p", "schedule": {"kind": "daily", "at": "09:30", "weekdays": [1, 5]}
        }))
        .unwrap();
        assert_eq!(
            args.schedule,
            Some(AutomationSchedule::Daily {
                at: "09:30".into(),
                weekdays: vec![1, 5]
            })
        );
        // Access is never the agent's to set.
        assert!(serde_json::from_value::<ScheduleArgs>(json!({"access": "full-access"})).is_err());
    }
}
