//! Automations (Settings → Automations): prompts this engine runs on a
//! schedule, each run a new chat on this device with the prompt as its first
//! message. Private to this engine like Project Actions; other devices reach
//! them over relay-forwarded RPCs ([`commutator_rpc::methods::LIST_AUTOMATIONS`]
//! & co.).
//!
//! The model follows Shepherd's automations extension: daily, interval, once
//! or cron in local time; a run due more than its grace ago (the machine was
//! asleep, the engine down) is recorded as missed rather than fired late; a
//! precheck command can skip a scheduled run.
//!
//! A run makes its chat through this engine's own RPCs (`CreateWorktree`,
//! `Mutate createChat`, `QueueCommand Run`), as the Commutator MCP's
//! `create_chat` does, so it is the same chat the app would make.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use chrono::{DateTime, Datelike, Local, NaiveDate, NaiveDateTime, TimeZone, Timelike, Utc};
use commutator_proto::{
    AUTOMATION_DEFAULT_GRACE_MINUTES, Automation, AutomationDraft, AutomationRun,
    AutomationRunStatus, AutomationSchedule, AutomationTrigger, AutomationsSnapshot, ChatConfig,
    RunRequest, SandboxLevel,
};
use commutator_rpc::{RpcReply, RpcService, methods};
use serde::{Deserialize, Serialize};

use crate::{WorkspaceHost, new_id};

const FILE: &str = "automations.json";
/// Runs kept per automation, newest first.
const RUNS_KEPT: usize = 50;
/// How often the scheduler looks for due automations.
const TICK: Duration = Duration::from_secs(30);
const PRECHECK_TIMEOUT: Duration = Duration::from_secs(60);
const PRECHECK_OUTPUT_CHARS: usize = 4000;
const MAX_NAME_CHARS: usize = 120;
const MAX_PROMPT_BYTES: usize = 64 * 1024;

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct State {
    #[serde(default)]
    automations: Vec<Automation>,
    #[serde(default)]
    runs: Vec<AutomationRun>,
}

#[derive(Clone)]
pub struct AutomationsStore {
    inner: Arc<Inner>,
}

struct Inner {
    path: PathBuf,
    state: Mutex<State>,
    scheduler: Mutex<Option<tokio::task::AbortHandle>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl AutomationsStore {
    /// A file that doesn't parse is set aside (`.corrupt`), not overwritten.
    pub fn open(root: &Path) -> std::io::Result<Self> {
        let path = root.join(FILE);
        let state = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|err| {
                tracing::warn!(%err, "automations.json unreadable; set aside");
                let _ = std::fs::rename(&path, path.with_extension("json.corrupt"));
                State::default()
            }),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => State::default(),
            Err(err) => return Err(err),
        };
        Ok(Self {
            inner: Arc::new(Inner {
                path,
                state: Mutex::new(state),
                scheduler: Mutex::new(None),
            }),
        })
    }

    pub fn snapshot(&self) -> AutomationsSnapshot {
        let state = lock(&self.inner.state);
        AutomationsSnapshot {
            automations: state.automations.clone(),
            runs: state.runs.clone(),
        }
    }

    /// Create (`id` none) or replace one; the next run is planned from now.
    pub fn save(
        &self,
        id: Option<&str>,
        draft: AutomationDraft,
    ) -> Result<AutomationsSnapshot, String> {
        let draft = check(draft)?;
        let now = Utc::now();
        let next_run = draft
            .enabled
            .then(|| next_run(&draft.schedule, now))
            .flatten();
        self.change(|state| {
            match id {
                Some(id) => {
                    let a = state
                        .automations
                        .iter_mut()
                        .find(|a| a.id == id)
                        .ok_or("Automation not found")?;
                    a.draft = draft;
                    a.next_run = next_run;
                }
                None => state.automations.push(Automation {
                    id: new_id(),
                    draft,
                    next_run,
                    last_run: None,
                    created_at: now,
                }),
            }
            Ok(())
        })
    }

    pub fn delete(&self, id: &str) -> Result<AutomationsSnapshot, String> {
        self.change(|state| {
            state.automations.retain(|a| a.id != id);
            state.runs.retain(|r| r.automation_id != id);
            Ok(())
        })
    }

    fn get(&self, id: &str) -> Option<Automation> {
        lock(&self.inner.state)
            .automations
            .iter()
            .find(|a| a.id == id)
            .cloned()
    }

    fn due(&self, now: DateTime<Utc>) -> Vec<Automation> {
        lock(&self.inner.state)
            .automations
            .iter()
            .filter(|a| a.draft.enabled && a.next_run.is_some_and(|t| t <= now))
            .cloned()
            .collect()
    }

    /// Record a run and plan what follows it.
    fn finish(&self, run: AutomationRun, plan: impl FnOnce(&mut Automation)) {
        let result = self.change(|state| {
            if let Some(a) = state
                .automations
                .iter_mut()
                .find(|a| a.id == run.automation_id)
            {
                plan(a);
            }
            state.runs.insert(0, run);
            let mut seen = std::collections::HashMap::<String, usize>::new();
            state.runs.retain(|r| {
                let n = seen.entry(r.automation_id.clone()).or_default();
                *n += 1;
                *n <= RUNS_KEPT
            });
            Ok(())
        });
        if let Err(err) = result {
            tracing::warn!(%err, "automation run not recorded");
        }
    }

    fn change(
        &self,
        f: impl FnOnce(&mut State) -> Result<(), String>,
    ) -> Result<AutomationsSnapshot, String> {
        let mut state = lock(&self.inner.state);
        f(&mut state)?;
        // ponytail: the whole file per change; fine for a handful of automations.
        let bytes = serde_json::to_vec_pretty(&*state).map_err(|e| e.to_string())?;
        let tmp = self.inner.path.with_extension("json.tmp");
        std::fs::write(&tmp, bytes)
            .and_then(|()| std::fs::rename(&tmp, &self.inner.path))
            .map_err(|e| format!("saving automations: {e}"))?;
        Ok(AutomationsSnapshot {
            automations: state.automations.clone(),
            runs: state.runs.clone(),
        })
    }

    /// Fire what is due every [`TICK`] until [`Self::shutdown`].
    pub fn spawn_scheduler(
        &self,
        rpc: Arc<dyn RpcService>,
        workspace: WorkspaceHost,
        device_id: String,
    ) {
        let store = self.clone();
        let task = tokio::spawn(async move {
            loop {
                store.tick(&*rpc, &workspace, &device_id, Utc::now()).await;
                tokio::time::sleep(TICK).await;
            }
        });
        if let Some(old) = lock(&self.inner.scheduler).replace(task.abort_handle()) {
            old.abort();
        }
    }

    pub fn shutdown(&self) {
        if let Some(task) = lock(&self.inner.scheduler).take() {
            task.abort();
        }
    }

    async fn tick(
        &self,
        rpc: &dyn RpcService,
        workspace: &WorkspaceHost,
        device_id: &str,
        now: DateTime<Utc>,
    ) {
        // ponytail: due runs start one after another; a slow worktree delays the next by seconds.
        for a in self.due(now) {
            let due = a.next_run;
            let plan_next = |a: &mut Automation| a.next_run = next_run(&a.draft.schedule, now);
            let grace = a
                .draft
                .grace_minutes
                .unwrap_or(AUTOMATION_DEFAULT_GRACE_MINUTES);
            if due.is_some_and(|due| now - due > chrono::Duration::minutes(grace.into())) {
                let run = skipped(&a, AutomationRunStatus::SkippedMissed, now, due);
                self.finish(run, plan_next);
                continue;
            }
            let mut checked = None;
            if let Some(cmd) = a.draft.precheck.as_deref().filter(|c| !c.trim().is_empty()) {
                let dir = run_dir(workspace, &a);
                let (ok, output) = precheck(cmd, &dir).await;
                if !ok {
                    let mut run = skipped(&a, AutomationRunStatus::SkippedPrecheck, now, due);
                    run.precheck_output = Some(output);
                    self.finish(run, plan_next);
                    continue;
                }
                checked = Some(output);
            }
            self.fire(
                rpc,
                workspace,
                device_id,
                &a,
                AutomationTrigger::Scheduled,
                due,
                checked,
            )
            .await;
        }
    }

    /// Run `id` now, its precheck skipped.
    pub async fn run_now(
        &self,
        rpc: &dyn RpcService,
        workspace: &WorkspaceHost,
        device_id: &str,
        id: &str,
    ) -> Result<AutomationsSnapshot, String> {
        let a = self.get(id).ok_or("Automation not found")?;
        self.fire(
            rpc,
            workspace,
            device_id,
            &a,
            AutomationTrigger::Manual,
            None,
            None,
        )
        .await;
        Ok(self.snapshot())
    }

    #[allow(clippy::too_many_arguments)]
    async fn fire(
        &self,
        rpc: &dyn RpcService,
        workspace: &WorkspaceHost,
        device_id: &str,
        a: &Automation,
        trigger: AutomationTrigger,
        due: Option<DateTime<Utc>>,
        precheck_output: Option<String>,
    ) {
        let now = Utc::now();
        let mut run = skipped(a, AutomationRunStatus::Started, now, due);
        run.trigger = trigger;
        run.precheck_output = precheck_output;
        if let Err(err) = start(rpc, workspace, device_id, a, &mut run.chat_id).await {
            tracing::warn!(automation = %a.id, %err, "automation run failed");
            run.status = AutomationRunStatus::Failed;
            run.error = Some(err);
        }
        let kind = a.draft.schedule.clone();
        self.finish(run, |a| {
            a.last_run = Some(now);
            match (trigger, &kind) {
                (AutomationTrigger::Scheduled, AutomationSchedule::Once { .. }) => {
                    a.draft.enabled = false;
                    a.next_run = None;
                }
                (AutomationTrigger::Scheduled, _) | (_, AutomationSchedule::Interval { .. }) => {
                    a.next_run = a
                        .draft
                        .enabled
                        .then(|| next_run(&a.draft.schedule, now))
                        .flatten();
                }
                _ => {}
            }
        });
    }
}

fn skipped(
    a: &Automation,
    status: AutomationRunStatus,
    at: DateTime<Utc>,
    due: Option<DateTime<Utc>>,
) -> AutomationRun {
    AutomationRun {
        id: new_id(),
        automation_id: a.id.clone(),
        trigger: AutomationTrigger::Scheduled,
        status,
        at,
        due,
        chat_id: None,
        precheck_output: None,
        error: None,
    }
}

fn check(mut draft: AutomationDraft) -> Result<AutomationDraft, String> {
    draft.name = draft.name.trim().to_owned();
    if draft.name.is_empty() {
        return Err("Name the automation".into());
    }
    if draft.name.chars().count() > MAX_NAME_CHARS {
        return Err(format!("A name is at most {MAX_NAME_CHARS} characters"));
    }
    if draft.prompt.trim().is_empty() {
        return Err("Write the prompt it sends".into());
    }
    if draft.prompt.len() > MAX_PROMPT_BYTES {
        return Err("The prompt is too long".into());
    }
    if draft.worktree && draft.space_id.is_none() {
        return Err("A worktree needs a project".into());
    }
    draft.precheck = draft.precheck.filter(|c| !c.trim().is_empty());
    draft.model = draft.model.filter(|m| !m.trim().is_empty());
    check_schedule(&draft.schedule)?;
    Ok(draft)
}

pub fn check_schedule(schedule: &AutomationSchedule) -> Result<(), String> {
    match schedule {
        AutomationSchedule::Interval { minutes } if *minutes < 1 => {
            Err("An interval is at least a minute".into())
        }
        AutomationSchedule::Daily { at, weekdays } => {
            clock(at)?;
            match weekdays.iter().find(|d| **d > 6) {
                Some(d) => Err(format!("Weekday {d}: 0 (Sunday) to 6")),
                None => Ok(()),
            }
        }
        AutomationSchedule::Cron { line } => Cron::parse(line).map(drop),
        _ => Ok(()),
    }
}

/// The first run after `from`; `None` for none (a once that has passed).
pub fn next_run(schedule: &AutomationSchedule, from: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let local = from.with_timezone(&Local);
    match schedule {
        AutomationSchedule::Interval { minutes } => {
            Some(from + chrono::Duration::minutes(i64::from((*minutes).max(1))))
        }
        AutomationSchedule::Once { run_at } => (*run_at > from).then_some(*run_at),
        AutomationSchedule::Daily { at, weekdays } => {
            let (h, m) = clock(at).ok()?;
            (0..=7).find_map(|i| {
                let day = local.date_naive() + chrono::Days::new(i);
                // A date, then its wall clock, so a daylight-saving day keeps the hour.
                let t = to_utc(day.and_hms_opt(h, m, 0)?)?;
                let weekday = day.weekday().num_days_from_sunday() as u8;
                (t > from && (weekdays.is_empty() || weekdays.contains(&weekday))).then_some(t)
            })
        }
        AutomationSchedule::Cron { line } => {
            let cron = Cron::parse(line).ok()?;
            let start = local.naive_local().with_second(0)?.with_nanosecond(0)?;
            // ponytail: minute by minute over a year (≤527k checks), only on save and after a run.
            (1..=366 * 24 * 60).find_map(|i| {
                let t = start + chrono::Duration::minutes(i);
                if !cron.matches(t) {
                    return None;
                }
                to_utc(t).filter(|t| *t > from)
            })
        }
    }
}

/// A local wall-clock time, the earlier one when a clock change repeats it;
/// `None` when it skips it.
fn to_utc(t: NaiveDateTime) -> Option<DateTime<Utc>> {
    Local
        .from_local_datetime(&t)
        .earliest()
        .map(|t| t.with_timezone(&Utc))
}

fn clock(at: &str) -> Result<(u32, u32), String> {
    let bad = || format!("{at:?}: a time is HH:MM");
    let (h, m) = at.trim().split_once(':').ok_or_else(bad)?;
    let (h, m): (u32, u32) = (h.parse().map_err(|_| bad())?, m.parse().map_err(|_| bad())?);
    if h > 23 || m > 59 {
        return Err(bad());
    }
    Ok((h, m))
}

/// The five fields as bit sets of the values that match.
struct Cron {
    minute: u64,
    hour: u64,
    dom: u64,
    month: u64,
    dow: u64,
    /// Cron's rule: with both day fields restricted, either matching is enough.
    dom_any: bool,
    dow_any: bool,
}

impl Cron {
    fn parse(line: &str) -> Result<Self, String> {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let [minute, hour, dom, month, dow] = fields[..] else {
            return Err(format!(
                "{line:?}: five fields, minute hour day month weekday"
            ));
        };
        let field = |f: &str, lo, hi| cron_field(f, lo, hi).map_err(|e| format!("{line:?}: {e}"));
        let mut dow_set = field(dow, 0, 7)?;
        if dow_set & (1 << 7) != 0 {
            dow_set |= 1; // 7 is Sunday too
        }
        Ok(Self {
            minute: field(minute, 0, 59)?,
            hour: field(hour, 0, 23)?,
            dom: field(dom, 1, 31)?,
            month: field(month, 1, 12)?,
            dow: dow_set,
            dom_any: dom == "*",
            dow_any: dow == "*",
        })
    }

    fn matches(&self, t: NaiveDateTime) -> bool {
        let has = |set: u64, v: u32| set & (1 << v) != 0;
        if !has(self.minute, t.minute()) || !has(self.hour, t.hour()) || !has(self.month, t.month())
        {
            return false;
        }
        let date: NaiveDate = t.date();
        let dom = has(self.dom, date.day());
        let dow = has(self.dow, date.weekday().num_days_from_sunday());
        match (self.dom_any, self.dow_any) {
            (true, true) => true,
            (true, false) => dow,
            (false, true) => dom,
            (false, false) => dom || dow,
        }
    }
}

/// `*`, `5`, `1-5`, `*/15`, `1-30/5`, `5/15` and lists of them.
fn cron_field(field: &str, lo: u32, hi: u32) -> Result<u64, String> {
    let mut set = 0u64;
    for part in field.split(',') {
        let (span, step) = match part.split_once('/') {
            Some((span, step)) => match step.parse::<u32>() {
                Ok(n) if n >= 1 => (span, n),
                _ => return Err(format!("{part:?}: a step is a number from 1")),
            },
            None => (part, 1),
        };
        let num = |s: &str| {
            s.parse::<u32>()
                .map_err(|_| format!("{part:?}: not a number"))
        };
        let (from, to) = match span {
            "*" => (lo, hi),
            _ => match span.split_once('-') {
                Some((a, b)) => (num(a)?, num(b)?),
                None if step > 1 => (num(span)?, hi),
                None => (num(span)?, num(span)?),
            },
        };
        if from < lo || to > hi || from > to {
            return Err(format!("{part:?}: {lo} to {hi}"));
        }
        for v in (from..=to).step_by(step as usize) {
            set |= 1 << v;
        }
    }
    Ok(set)
}

/// Where a run works and its precheck runs: the project's folder, else home.
fn run_dir(workspace: &WorkspaceHost, a: &Automation) -> PathBuf {
    a.draft
        .space_id
        .as_deref()
        .and_then(|id| workspace.space(id).ok().flatten())
        .map(|s| PathBuf::from(s.path))
        .unwrap_or_else(crate::repos::home_dir)
}

/// Exit 0 within [`PRECHECK_TIMEOUT`] is a yes; the output either way.
async fn precheck(cmd: &str, dir: &Path) -> (bool, String) {
    #[cfg(unix)]
    let mut command = {
        let mut c = tokio::process::Command::new("/bin/sh");
        c.arg("-c").arg(cmd);
        if let Some(path) = commutator_harness::shell_env::login_shell_path() {
            c.env("PATH", path);
        }
        c
    };
    #[cfg(windows)]
    let mut command = {
        let mut c = tokio::process::Command::new("cmd");
        c.arg("/C").arg(cmd);
        c
    };
    command
        .current_dir(dir)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    match tokio::time::timeout(PRECHECK_TIMEOUT, command.output()).await {
        Err(_) => (
            false,
            format!("timed out after {}s", PRECHECK_TIMEOUT.as_secs()),
        ),
        Ok(Err(err)) => (false, err.to_string()),
        Ok(Ok(out)) => {
            let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
            text.push_str(&String::from_utf8_lossy(&out.stderr));
            let mut text: String = text.trim().chars().take(PRECHECK_OUTPUT_CHARS).collect();
            if !out.status.success() && text.is_empty() {
                text = out.status.to_string();
            }
            (out.status.success(), text)
        }
    }
}

async fn call(
    rpc: &dyn RpcService,
    method: &str,
    params: serde_json::Value,
) -> Result<serde_json::Value, String> {
    match rpc.handle(method, params).await {
        Ok(RpcReply::Value(v)) => Ok(v),
        Ok(RpcReply::Stream(_)) => Err(format!("{method}: unexpected stream")),
        Err(err) => Err(format!("{method}: {err}")),
    }
}

/// Make the run's chat (in a new worktree when asked) and send the prompt.
/// `chat_id` is set as soon as the chat exists, so a failed send still names it.
async fn start(
    rpc: &dyn RpcService,
    workspace: &WorkspaceHost,
    device_id: &str,
    a: &Automation,
    chat_id_out: &mut Option<String>,
) -> Result<(), String> {
    let d = &a.draft;
    let space = match d.space_id.as_deref() {
        Some(id) => Some(
            workspace
                .space(id)
                .map_err(|e| e.to_string())?
                .filter(|s| s.device_id == device_id)
                .ok_or("Its project is gone from this device")?,
        ),
        None => None,
    };
    let chat_id = new_id();
    let mut cwd = None;
    let mut branch = None;
    if let (true, Some(space)) = (d.worktree, &space) {
        let name = format!("{}-{}", slug(&d.name), Local::now().format("%m%d-%H%M"));
        let reply = call(
            rpc,
            methods::CREATE_WORKTREE,
            serde_json::json!({ "repoPath": space.path, "branch": "HEAD", "spaceId": space.id, "name": name }),
        )
        .await?;
        let outcome: commutator_proto::CreateWorktreeOutcome =
            serde_json::from_value(reply).map_err(|e| e.to_string())?;
        cwd = Some(outcome.worktree.path);
        branch = Some(outcome.worktree.branch);
    }
    if space.is_none() {
        cwd = Some(commutator_proto::projectless::scratch_cwd(
            &chat_id,
            Utc::now(),
        ));
    }
    let config = ChatConfig {
        harness: d.harness,
        model: d.model.clone(),
        reasoning: None,
        model_options: Default::default(),
        sandbox: SandboxLevel::WorkspaceWrite,
        access: d.access,
        plan: false,
    };
    let mut create = serde_json::json!({
        "op": "createChat",
        "chatId": chat_id,
        "deviceId": device_id,
        "config": config,
    });
    if let Some(space) = &space {
        create["spaceId"] = space.id.clone().into();
    }
    if let Some(branch) = &branch {
        create["branch"] = branch.clone().into();
    }
    if let Some(cwd) = &cwd {
        create["cwd"] = cwd.clone().into();
    }
    call(rpc, methods::MUTATE, create).await?;
    *chat_id_out = Some(chat_id.clone());
    call(
        rpc,
        methods::MUTATE,
        serde_json::json!({ "op": "renameChat", "chatId": chat_id, "title": d.name }),
    )
    .await?;
    let request = RunRequest {
        mcp: None,
        prompt: d.prompt.clone(),
        harness: Some(d.harness),
        model: d.model.clone(),
        reasoning: None,
        model_options: Default::default(),
        cwd: cwd
            .or_else(|| space.map(|s| s.path))
            .unwrap_or_else(|| "~".into()),
        sandbox: SandboxLevel::WorkspaceWrite,
        auto_approve: false,
        access: d.access,
        plan: false,
        code_mode: false,
        commutator_mcp_only: false,
        resume: None,
        attachments: Vec::new(),
        worktree: None,
        env: Default::default(),
        extra_mcp: Vec::new(),
    };
    let command = commutator_doc::SessionCommandPayload::Run {
        request,
        message_id: new_id(),
    };
    call(
        rpc,
        methods::QUEUE_COMMAND,
        serde_json::json!({ "chatId": chat_id, "command": command }),
    )
    .await?;
    Ok(())
}

fn slug(name: &str) -> String {
    let s: String = name
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let s = s
        .split('-')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    if s.is_empty() {
        "automation".into()
    } else {
        s.chars().take(40).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> DateTime<Utc> {
        to_utc(
            NaiveDate::from_ymd_opt(y, mo, d)
                .unwrap()
                .and_hms_opt(h, mi, 0)
                .unwrap(),
        )
        .unwrap()
    }

    #[test]
    fn schedules_plan_their_next_run() {
        // 2026-12-02 is a Wednesday.
        let wed_10 = local(2026, 12, 2, 10, 0);
        let daily = |at: &str, weekdays: Vec<u8>| AutomationSchedule::Daily {
            at: at.into(),
            weekdays,
        };
        assert_eq!(
            next_run(&daily("09:30", vec![]), wed_10),
            Some(local(2026, 12, 3, 9, 30))
        );
        assert_eq!(
            next_run(&daily("11:00", vec![]), wed_10),
            Some(local(2026, 12, 2, 11, 0))
        );
        // Weekdays only: Friday 18:00 → Monday.
        assert_eq!(
            next_run(
                &daily("09:00", vec![1, 2, 3, 4, 5]),
                local(2026, 12, 4, 18, 0)
            ),
            Some(local(2026, 12, 7, 9, 0))
        );
        assert_eq!(
            next_run(&AutomationSchedule::Interval { minutes: 15 }, wed_10),
            Some(wed_10 + chrono::Duration::minutes(15))
        );
        let once = AutomationSchedule::Once { run_at: wed_10 };
        assert_eq!(
            next_run(&once, wed_10 - chrono::Duration::minutes(1)),
            Some(wed_10)
        );
        assert_eq!(next_run(&once, wed_10), None);
        let cron = |line: &str| AutomationSchedule::Cron { line: line.into() };
        assert_eq!(
            next_run(&cron("*/15 * * * *"), wed_10),
            Some(local(2026, 12, 2, 10, 15))
        );
        assert_eq!(
            next_run(&cron("0 9 * * 1-5"), local(2026, 12, 5, 8, 0)),
            Some(local(2026, 12, 7, 9, 0))
        );
        // Both day fields restricted: either matches (the 1st, or a Sunday).
        assert_eq!(
            next_run(&cron("0 0 1 * 0"), wed_10),
            Some(local(2026, 12, 6, 0, 0))
        );
        assert!(check_schedule(&cron("0 9 * *")).is_err());
        assert!(check_schedule(&cron("61 * * * *")).is_err());
        assert!(check_schedule(&daily("24:00", vec![])).is_err());
    }

    #[test]
    fn store_saves_and_keeps_runs() {
        let dir = tempfile::tempdir().unwrap();
        let store = AutomationsStore::open(dir.path()).unwrap();
        let draft = AutomationDraft {
            name: " Review PRs ".into(),
            prompt: "Review".into(),
            enabled: true,
            schedule: AutomationSchedule::Interval { minutes: 5 },
            space_id: None,
            worktree: false,
            harness: commutator_proto::HarnessId::ClaudeCode,
            model: None,
            access: Default::default(),
            precheck: Some("  ".into()),
            grace_minutes: None,
        };
        let snap = store.save(None, draft.clone()).unwrap();
        let a = &snap.automations[0];
        assert_eq!(a.draft.name, "Review PRs");
        assert_eq!(a.draft.precheck, None);
        assert!(a.next_run.is_some());
        assert!(
            store
                .save(
                    None,
                    AutomationDraft {
                        worktree: true,
                        ..draft
                    }
                )
                .is_err()
        );
        for _ in 0..RUNS_KEPT + 3 {
            store.finish(
                skipped(a, AutomationRunStatus::SkippedMissed, Utc::now(), None),
                |_| {},
            );
        }
        let reopened = AutomationsStore::open(dir.path()).unwrap().snapshot();
        assert_eq!(reopened.runs.len(), RUNS_KEPT);
        assert_eq!(reopened.automations.len(), 1);
        assert!(store.delete(&a.id).unwrap().runs.is_empty());
    }

    /// Run now over the engine's own RPCs: a chat named after it, in its project.
    #[tokio::test]
    async fn run_now_makes_a_chat() {
        let temp = tempfile::tempdir().unwrap();
        let core = crate::EngineCore::assemble(
            temp.path(),
            Arc::new(crate::HarnessRegistry::new()),
            commutator_proto::HarnessId::Mock,
        )
        .unwrap();
        core.workspace
            .create_space(
                "space",
                &core.device_id,
                &temp.path().to_string_lossy(),
                None,
                false,
            )
            .unwrap();
        let rpc = core.rpc_service();
        let reply = |r: Result<RpcReply, _>| match r {
            Ok(RpcReply::Value(v)) => serde_json::from_value::<AutomationsSnapshot>(v).unwrap(),
            other => panic!("{:?}", other.err()),
        };
        let saved = reply(
            rpc.handle(
                methods::SAVE_AUTOMATION,
                serde_json::json!({ "automation": {
                    "name": "Nightly", "prompt": "hello", "harness": "mock", "spaceId": "space",
                    "schedule": { "kind": "daily", "at": "03:00" },
                }}),
            )
            .await,
        );
        let id = saved.automations[0].id.clone();
        let ran = reply(
            rpc.handle(methods::RUN_AUTOMATION, serde_json::json!({ "id": id }))
                .await,
        );
        let run = &ran.runs[0];
        assert_eq!(run.status, AutomationRunStatus::Started, "{:?}", run.error);
        assert_eq!(run.trigger, AutomationTrigger::Manual);
        let chat = core
            .workspace
            .chat(run.chat_id.as_deref().unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(chat.title.as_deref(), Some("Nightly"));
        assert_eq!(chat.space_id.as_deref(), Some("space"));
        // A manual run leaves a daily schedule's next run where it was.
        assert_eq!(ran.automations[0].next_run, saved.automations[0].next_run);
        core.shutdown().await;
    }
}
