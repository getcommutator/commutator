//! Settings → Automations: prompts a device's engine runs on a schedule,
//! each run a new chat there (`crates/engine/src/automations.rs`).
//!
//! Per-device like Providers: the page-header device switcher retargets the
//! `ListAutomations` / `SaveAutomation` / `DeleteAutomation` / `RunAutomation`
//! calls at any registered device over the relay-forwarded RPCs.
//!
//! The look follows Shepherd's automations page: a row says when at its left
//! (the time over the week, a mark on each day it runs), then the name, where
//! and the next run, its runs opening under it. The editor is a dialog with a
//! sheet to write on at the left and, at the right, when (segments, the time
//! large over the week's days), where (a property a line) and late runs and
//! the precheck folded away; its foot says the whole of it in a sentence.
//! Its pickers are the settings selects, opened over the dialog
//! (`Select::in_dialog`); models and projects filter as typed.

use chrono::{DateTime, Local, NaiveDateTime, TimeZone, Utc};
use gpui::{
    AnyElement, Context, Entity, Focusable, IntoElement, Render, SharedString, Subscription, Task,
    Window, div, prelude::*, px,
};

use commutator_engine::registry::{HarnessDescriptor, descriptor_enabled};
use commutator_proto::{
    AUTOMATION_DEFAULT_GRACE_MINUTES, Automation, AutomationDraft, AutomationRun,
    AutomationRunStatus, AutomationSchedule, AutomationTrigger, AutomationsSnapshot, HarnessId,
    Model,
};
use commutator_rpc::methods;

use crate::composer::{ComposerInput, ComposerInputEvent};
use crate::icons::{self, icon};
use crate::popover::{self, Loadable};
use crate::settings::widgets;
use crate::state::AppState;
use crate::theme::{Theme, ink};
use crate::typography::ui_rems;

/// Runs listed under an opened automation.
const RUNS_SHOWN: usize = 20;
const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
/// The week as rows and the editor draw it, Monday first (values stay 0 = Sunday).
const WEEK: [u8; 7] = [1, 2, 3, 4, 5, 6, 0];
const GRACES: [(u32, &str); 4] = [
    (10, "10 min late"),
    (60, "1 hour late"),
    (720, "12 hours late"),
    (1440, "24 hours late"),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Daily,
    Interval,
    Cron,
    Once,
}

/// A property line's select, by its slot in [`AutomationsPage::selects`].
#[derive(Clone, Copy, PartialEq, Eq)]
enum Prop {
    Provider,
    Model,
    Project,
    Grace,
}

/// A prompt worth its tokens to start from: each names the commands it starts
/// from, what not to touch and what to end with.
struct Example {
    name: &'static str,
    kind: Kind,
    at: &'static str,
    minutes: u32,
    days: &'static [u8],
    worktree: bool,
    precheck: &'static str,
    prompt: &'static str,
}

const EXAMPLES: [Example; 5] = [
    Example {
        name: "Review PRs waiting on me",
        kind: Kind::Daily,
        at: "09:30",
        minutes: 60,
        days: &[1, 2, 3, 4, 5],
        worktree: true,
        precheck: "gh pr list --search review-requested:@me | grep -q .",
        prompt: "Review every open PR that asks for my review (`gh pr list --search review-requested:@me`). For each one: check it out here (`gh pr checkout <n>`), read its description and the whole diff, run the tests and the linter for what it touches, and look for bugs, missing tests and changes the description doesn't mention.\n\nDon't post anything. End with a section per PR: a verdict (approve or changes needed), each issue with its file:line, and the review comments you'd leave, ready for me to post.",
    },
    Example {
        name: "Answer review on my PRs",
        kind: Kind::Daily,
        at: "10:00",
        minutes: 60,
        days: &[1, 2, 3, 4, 5],
        worktree: true,
        precheck: "gh pr list --author @me --search review:changes_requested | grep -q .",
        prompt: "For each of my open PRs with changes requested (`gh pr list --author @me --search review:changes_requested`): check it out (`gh pr checkout <n>`), read the unresolved review threads (`gh pr view <n> --comments`), make the changes the reviewers asked for, run the tests, then commit and push to the PR's branch.\n\nWhere a comment is unclear or you disagree with it, leave the code alone and draft a reply instead. End with what you changed in each PR and the replies for me to post.",
    },
    Example {
        name: "Fix red CI",
        kind: Kind::Interval,
        at: "09:00",
        minutes: 60,
        days: &[1, 2, 3, 4, 5],
        worktree: true,
        precheck: "gh run list --branch \"$(gh repo view --json defaultBranchRef -q .defaultBranchRef.name)\" --limit 1 --json conclusion -q '.[0].conclusion' | grep -qx failure",
        prompt: "The last CI run on the default branch failed. Find it (`gh run list --branch <default branch> --limit 5`), read the failing step's log (`gh run view <id> --log-failed`) and reproduce the failure here.\n\nStop and say why if an open PR already fixes it, or if it is flaky: it passes locally and no recent commit explains it. Otherwise fix the cause, not the test, on a new branch, run the whole test suite, and open a PR that names the failing run and the commit that broke it.",
    },
    Example {
        name: "Morning brief",
        kind: Kind::Daily,
        at: "09:00",
        minutes: 60,
        days: &[1, 2, 3, 4, 5],
        worktree: false,
        precheck: "",
        prompt: "Brief me on this repository since the last working day: commits on the default branch, PRs merged and opened, PRs waiting on me (my review requested, or mine with new comments or failing checks), new issues, and the state of CI. Use `git log` and `gh`.\n\nLead with what needs me today, most urgent first, and keep everything else to one line each. Change nothing.",
    },
    Example {
        name: "Weekly dependency update",
        kind: Kind::Daily,
        at: "10:00",
        minutes: 60,
        days: &[1],
        worktree: true,
        precheck: "",
        prompt: "Check this project's dependencies with its package manager's own audit and outdated commands. Update those with a security advisory, and otherwise patch and minor versions; leave major versions as they are.\n\nBuild and run the tests after each group of updates, and drop an update that breaks them. Open one PR with the updates, the advisories they fix, and the major versions left out, each with what its changelog says would break.",
    },
];

struct Inputs {
    name: Entity<ComposerInput>,
    prompt: Entity<ComposerInput>,
    /// A daily time's hour and minute: two fields, the colon between them
    /// drawn, so it can't be deleted; each takes two digits at most.
    hour: Entity<ComposerInput>,
    minute: Entity<ComposerInput>,
    minutes: Entity<ComposerInput>,
    cron: Entity<ComposerInput>,
    once: Entity<ComposerInput>,
    precheck: Entity<ComposerInput>,
}

/// The open editor: a new automation (`id` none) or one being changed.
struct Editor {
    id: Option<String>,
    enabled: bool,
    kind: Kind,
    /// Never empty: none would read as every day.
    weekdays: Vec<u8>,
    space_id: Option<String>,
    worktree: bool,
    harness: HarnessId,
    /// `None`: the provider's default model.
    model: Option<String>,
    grace: u32,
    /// Late runs and precheck shown.
    advanced: bool,
    busy: bool,
    error: Option<String>,
}

pub struct AutomationsPage {
    state: Entity<AppState>,
    scroll: widgets::PageScroll,
    snapshot: Loadable<AutomationsSnapshot>,
    harnesses: Vec<HarnessDescriptor>,
    target_device: Option<String>,
    device_select: widgets::SelectState,
    /// The editor's selects, by [`Prop`].
    selects: [widgets::SelectState; 4],
    model_search: Entity<ComposerInput>,
    project_search: Entity<ComposerInput>,
    /// The target device's models, per provider, loaded as the editor asks.
    models: std::collections::HashMap<HarnessId, Loadable<Vec<Model>>>,
    model_tasks: Vec<Task<()>>,
    inputs: Inputs,
    editor: Option<Editor>,
    /// The automation whose runs are shown.
    expanded: Option<String>,
    /// Automations with a call in flight (toggle, run now, delete).
    pending: std::collections::HashSet<String>,
    focus_next: Option<Entity<ComposerInput>>,
    /// The hour as last seen: one digit becoming two moves on to the minute.
    hour_was: String,
    error: Option<String>,
    load_task: Option<Task<()>>,
    harness_task: Option<Task<()>>,
    action_tasks: Vec<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl AutomationsPage {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let mut subscriptions = vec![cx.observe(&state, |_, _, cx| cx.notify())];
        // (placeholder, text size and line height, multiline viewport height)
        let mut make = |placeholder: &str,
                        metrics: Option<(f32, f32)>,
                        lines: Option<f32>,
                        cx: &mut Context<Self>| {
            let placeholder = SharedString::from(placeholder.to_owned());
            let input = cx.new(|cx| {
                let mut input = ComposerInput::new(placeholder, cx).with_tab_stop();
                if let Some((size, line)) = metrics {
                    input = input.with_text_metrics(size, line);
                }
                match lines {
                    Some(height) => input.with_viewport_height(height),
                    None => input.with_single_line(),
                }
            });
            subscriptions.push(cx.subscribe(&input, |page: &mut Self, _, event, cx| {
                if let ComposerInputEvent::Edited = event {
                    if let Some(editor) = page.editor.as_mut() {
                        editor.error = None;
                    }
                    cx.notify();
                }
            }));
            input
        };
        let inputs = Inputs {
            name: make("Name this automation", Some((24.0, 34.0)), None, cx),
            prompt: make(
                "What should the agent do? This is its first message, so skills, file paths and slash commands work here.",
                Some((14.0, 23.0)),
                Some(300.0),
                cx,
            ),
            hour: make("09", Some((24.0, 34.0)), None, cx),
            minute: make("00", Some((24.0, 34.0)), None, cx),
            minutes: make("60", Some((24.0, 34.0)), None, cx),
            cron: make("0 9 * * 1-5", Some((18.0, 26.0)), None, cx),
            once: make("2026-12-24 09:00", Some((18.0, 26.0)), None, cx),
            precheck: make(
                "gh pr list --search review-requested:@me | grep -q .",
                Some((12.0, 18.0)),
                Some(54.0),
                cx,
            ),
        };
        // Number fields keep digits only, up to `len` of them and `max`.
        let minute = inputs.minute.clone();
        for (input, len, max) in [
            (inputs.hour.clone(), 2, 23),
            (inputs.minute.clone(), 2, 59),
            (inputs.minutes.clone(), 5, 99_999),
        ] {
            let is_hour = max == 23;
            let minute = minute.clone();
            subscriptions.push(cx.subscribe(
                &input,
                move |page: &mut Self, input, _: &ComposerInputEvent, cx| {
                    let text = input.read(cx).text().to_owned();
                    let clean = digits(&text, len, max);
                    if clean != text {
                        // A typed colon goes on to the minute, as on a clock.
                        if is_hour && text.contains(':') {
                            page.focus_next = Some(minute.clone());
                        }
                        // Its own Edited comes back with the clean text.
                        input.update(cx, |input, cx| input.set_text(clean, cx));
                        return;
                    }
                    if is_hour {
                        if page.hour_was.len() == 1 && clean.len() == 2 {
                            page.focus_next = Some(minute.clone());
                        }
                        page.hour_was = clean;
                    }
                },
            ));
        }
        let mut search = |placeholder: &'static str, cx: &mut Context<Self>| {
            let input = cx.new(|cx| ComposerInput::with_context(placeholder, "PaletteSearch", cx));
            subscriptions
                .push(cx.subscribe(&input, |_, _, _: &ComposerInputEvent, cx| cx.notify()));
            input
        };
        let model_search = search("Search models", cx);
        let project_search = search("Search projects", cx);
        let mut page = Self {
            state,
            scroll: widgets::PageScroll::default(),
            snapshot: Loadable::Idle,
            harnesses: Vec::new(),
            target_device: None,
            device_select: widgets::SelectState::default(),
            selects: Default::default(),
            model_search,
            project_search,
            models: Default::default(),
            model_tasks: Vec::new(),
            inputs,
            editor: None,
            expanded: None,
            pending: Default::default(),
            focus_next: None,
            hour_was: String::new(),
            error: None,
            load_task: None,
            harness_task: None,
            action_tasks: Vec::new(),
            _subscriptions: subscriptions,
        };
        page.load(cx);
        page
    }

    pub(crate) fn dismiss_on_escape(&mut self, cx: &mut Context<Self>) -> bool {
        if self.editor.take().is_some() {
            cx.notify();
            return true;
        }
        false
    }

    fn with_target(&self, mut value: serde_json::Value) -> serde_json::Value {
        if let (Some(target), Some(object)) = (&self.target_device, value.as_object_mut()) {
            object.insert("targetDeviceId".into(), serde_json::json!(target));
        }
        value
    }

    fn set_target_device(&mut self, target: Option<String>, cx: &mut Context<Self>) {
        widgets::close_select(self, |page: &mut Self| &mut page.device_select, cx);
        if self.target_device == target {
            return;
        }
        self.target_device = target;
        self.editor = None;
        self.expanded = None;
        self.pending.clear();
        self.models.clear();
        self.model_tasks.clear();
        self.load(cx);
    }

    /// Load the editor's provider's models on the target device, once.
    fn ensure_models(&mut self, cx: &mut Context<Self>) {
        let Some(harness) = self.editor.as_ref().map(|e| e.harness) else {
            return;
        };
        if self.models.contains_key(&harness) {
            return;
        }
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        let params = self.with_target(serde_json::json!({ "harness": harness }));
        self.models.insert(harness, Loadable::Loading);
        self.model_tasks.retain(|t| !t.is_ready());
        self.model_tasks.push(cx.spawn(async move |this, cx| {
            let result = engine.client().call(methods::LIST_MODELS, params).await;
            let _ = this.update(cx, |page, cx| {
                let loaded = match result.map(serde_json::from_value::<Vec<Model>>) {
                    Ok(Ok(models)) => {
                        Loadable::Ready(crate::pickers::normalize_model_rows(harness, models))
                    }
                    Ok(Err(err)) => Loadable::Error(err.to_string()),
                    Err(err) => Loadable::Error(err.to_string()),
                };
                page.models.insert(harness, loaded);
                cx.notify();
            });
        }));
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        let params = self.with_target(serde_json::json!({}));
        if !matches!(self.snapshot, Loadable::Ready(_)) {
            self.snapshot = Loadable::Loading;
        }
        let list = engine.clone();
        let list_params = params.clone();
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let result = list
                .client()
                .call(methods::LIST_AUTOMATIONS, list_params)
                .await;
            let _ = this.update(cx, |page, cx| {
                page.snapshot = match result.map(serde_json::from_value::<AutomationsSnapshot>) {
                    Ok(Ok(snapshot)) => Loadable::Ready(snapshot),
                    Ok(Err(err)) => Loadable::Error(err.to_string()),
                    Err(err) => Loadable::Error(err.to_string()),
                };
                cx.notify();
            });
        }));
        self.harness_task = Some(cx.spawn(async move |this, cx| {
            let result = engine.client().call(methods::LIST_HARNESSES, params).await;
            let list = result
                .ok()
                .and_then(|v| serde_json::from_value::<Vec<HarnessDescriptor>>(v).ok())
                .unwrap_or_default();
            let _ = this.update(cx, |page, cx| {
                page.harnesses = list
                    .into_iter()
                    .filter(|h| h.id != HarnessId::Mock && descriptor_enabled(h))
                    .collect();
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Call one of the automation RPCs; its reply is the new snapshot.
    fn call(
        &mut self,
        method: &'static str,
        params: serde_json::Value,
        key: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        let params = self.with_target(params);
        if let Some(key) = &key {
            self.pending.insert(key.clone());
        }
        let saving = method == methods::SAVE_AUTOMATION && key.is_none();
        self.action_tasks.retain(|t| !t.is_ready());
        self.action_tasks.push(cx.spawn(async move |this, cx| {
            let result = engine.client().call(method, params).await;
            let _ = this.update(cx, |page, cx| {
                if let Some(key) = &key {
                    page.pending.remove(key);
                }
                match result.map(serde_json::from_value::<AutomationsSnapshot>) {
                    Ok(Ok(snapshot)) => {
                        page.snapshot = Loadable::Ready(snapshot);
                        if saving {
                            page.editor = None;
                        }
                    }
                    Ok(Err(err)) => page.fail(err.to_string(), saving),
                    Err(err) => page.fail(err.to_string(), saving),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn fail(&mut self, message: String, saving: bool) {
        match self.editor.as_mut().filter(|_| saving) {
            Some(editor) => {
                editor.busy = false;
                editor.error = Some(message);
            }
            None => self.error = Some(message),
        }
    }

    fn automation(&self, id: &str) -> Option<&Automation> {
        self.snapshot
            .ready()?
            .automations
            .iter()
            .find(|a| a.id == id)
    }

    fn set_text(&self, input: &Entity<ComposerInput>, text: &str, cx: &mut Context<Self>) {
        input.update(cx, |input, cx| input.set_text(text, cx));
    }

    fn text(&self, input: &Entity<ComposerInput>, cx: &Context<Self>) -> String {
        input.read(cx).text().trim().to_owned()
    }

    /// Put "HH:MM" in the hour and minute fields.
    fn set_at(&mut self, at: &str, cx: &mut Context<Self>) {
        let (hour, minute) = at.split_once(':').unwrap_or((at, "00"));
        // Seen already, so it doesn't count as typing on into the minute.
        self.hour_was = hour.to_owned();
        self.set_text(&self.inputs.hour, hour, cx);
        self.set_text(&self.inputs.minute, minute, cx);
    }

    /// The fields' time as "HH:MM"; an empty minute is :00.
    fn at(&self, cx: &Context<Self>) -> Result<String, String> {
        let hour: u32 = self
            .text(&self.inputs.hour, cx)
            .parse()
            .map_err(|_| "Set the hour")?;
        let minute: u32 = self.text(&self.inputs.minute, cx).parse().unwrap_or(0);
        if hour > 23 || minute > 59 {
            return Err("That isn't a time".into());
        }
        Ok(format!("{hour:02}:{minute:02}"))
    }

    fn open_editor(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        let draft = id
            .as_deref()
            .and_then(|id| self.automation(id))
            .map(|a| a.draft.clone());
        let default_harness = self
            .harnesses
            .iter()
            .find(|h| h.id == HarnessId::ClaudeCode)
            .or(self.harnesses.first())
            .map_or(HarnessId::ClaudeCode, |h| h.id);
        let (name, prompt, precheck) = draft.as_ref().map_or_else(Default::default, |d| {
            (
                d.name.clone(),
                d.prompt.clone(),
                d.precheck.clone().unwrap_or_default(),
            )
        });
        self.set_text(&self.inputs.name, &name, cx);
        self.set_text(&self.inputs.prompt, &prompt, cx);
        self.set_text(&self.inputs.precheck, &precheck, cx);
        self.set_at("09:00", cx);
        self.set_text(&self.inputs.minutes, "60", cx);
        self.set_text(&self.inputs.cron, "", cx);
        let tomorrow = Local::now() + chrono::Duration::days(1);
        self.set_text(
            &self.inputs.once,
            &tomorrow.format("%Y-%m-%d 09:00").to_string(),
            cx,
        );
        let mut weekdays: Vec<u8> = (0..7).collect();
        let kind = match draft.as_ref().map(|d| &d.schedule) {
            None => Kind::Daily,
            Some(AutomationSchedule::Daily { at, weekdays: days }) => {
                self.set_at(at, cx);
                if !days.is_empty() {
                    weekdays = days.clone();
                }
                Kind::Daily
            }
            Some(AutomationSchedule::Interval { minutes }) => {
                self.set_text(&self.inputs.minutes, &minutes.to_string(), cx);
                Kind::Interval
            }
            Some(AutomationSchedule::Cron { line }) => {
                self.set_text(&self.inputs.cron, line, cx);
                Kind::Cron
            }
            Some(AutomationSchedule::Once { run_at }) => {
                let local = run_at
                    .with_timezone(&Local)
                    .format("%Y-%m-%d %H:%M")
                    .to_string();
                self.set_text(&self.inputs.once, &local, cx);
                Kind::Once
            }
        };
        let grace = draft
            .as_ref()
            .and_then(|d| d.grace_minutes)
            .unwrap_or(AUTOMATION_DEFAULT_GRACE_MINUTES);
        self.editor = Some(Editor {
            id,
            enabled: draft.as_ref().is_none_or(|d| d.enabled),
            kind,
            weekdays,
            space_id: draft.as_ref().and_then(|d| d.space_id.clone()),
            worktree: draft.as_ref().is_none_or(|d| d.worktree),
            harness: draft.as_ref().map_or(default_harness, |d| d.harness),
            model: draft.as_ref().and_then(|d| d.model.clone()),
            grace,
            advanced: draft
                .as_ref()
                .is_some_and(|d| d.precheck.is_some() || grace != AUTOMATION_DEFAULT_GRACE_MINUTES),
            busy: false,
            error: None,
        });
        self.selects = Default::default();
        self.focus_next = Some(self.inputs.name.clone());
        cx.notify();
    }

    /// Fill the sheet from an example.
    fn use_example(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(x) = EXAMPLES.get(ix) else {
            return;
        };
        self.set_text(&self.inputs.name, x.name, cx);
        self.set_text(&self.inputs.prompt, x.prompt, cx);
        self.set_at(x.at, cx);
        self.set_text(&self.inputs.minutes, &x.minutes.to_string(), cx);
        self.set_text(&self.inputs.precheck, x.precheck, cx);
        if let Some(e) = self.editor.as_mut() {
            e.kind = x.kind;
            e.weekdays = x.days.to_vec();
            e.worktree = x.worktree;
            e.advanced = !x.precheck.is_empty();
            e.error = None;
        }
        self.focus_next = Some(self.inputs.prompt.clone());
        cx.notify();
    }

    fn schedule(&self, editor: &Editor, cx: &Context<Self>) -> Result<AutomationSchedule, String> {
        Ok(match editor.kind {
            Kind::Daily => AutomationSchedule::Daily {
                at: self.at(cx)?,
                // Every day is stored as none, as the engine reads it.
                weekdays: if editor.weekdays.len() == 7 {
                    Vec::new()
                } else {
                    editor.weekdays.clone()
                },
            },
            Kind::Interval => AutomationSchedule::Interval {
                minutes: self
                    .text(&self.inputs.minutes, cx)
                    .parse()
                    .ok()
                    .filter(|m| *m > 0)
                    .ok_or("An interval is a number of minutes")?,
            },
            Kind::Cron => AutomationSchedule::Cron {
                line: self.text(&self.inputs.cron, cx),
            },
            Kind::Once => {
                let text = self.text(&self.inputs.once, cx);
                let naive = NaiveDateTime::parse_from_str(&text, "%Y-%m-%d %H:%M")
                    .map_err(|_| "A time is YYYY-MM-DD HH:MM".to_owned())?;
                let run_at = Local
                    .from_local_datetime(&naive)
                    .earliest()
                    .ok_or("That time doesn't exist here (a clock change)")?
                    .with_timezone(&Utc);
                AutomationSchedule::Once { run_at }
            }
        })
    }

    /// The editor as a draft, or what's wrong with it.
    fn draft(&self, editor: &Editor, cx: &Context<Self>) -> Result<AutomationDraft, String> {
        let schedule = self.schedule(editor, cx)?;
        let name = self.text(&self.inputs.name, cx);
        if name.is_empty() {
            return Err("Name it".into());
        }
        let prompt = self.inputs.prompt.read(cx).text().to_owned();
        if prompt.trim().is_empty() {
            return Err("Write what the agent should do".into());
        }
        let precheck = self.text(&self.inputs.precheck, cx);
        Ok(AutomationDraft {
            name,
            prompt,
            enabled: editor.enabled,
            schedule,
            space_id: editor.space_id.clone(),
            worktree: editor.worktree && editor.space_id.is_some(),
            harness: editor.harness,
            model: editor.model.clone(),
            access: Default::default(),
            precheck: (!precheck.is_empty()).then_some(precheck),
            grace_minutes: (editor.grace != AUTOMATION_DEFAULT_GRACE_MINUTES)
                .then_some(editor.grace),
        })
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.as_ref().filter(|e| !e.busy) else {
            return;
        };
        match self.draft(editor, cx) {
            Ok(draft) => {
                let id = editor.id.clone();
                if let Some(editor) = self.editor.as_mut() {
                    editor.busy = true;
                }
                self.call(
                    methods::SAVE_AUTOMATION,
                    serde_json::json!({ "id": id, "automation": draft }),
                    None,
                    cx,
                );
            }
            Err(error) => {
                if let Some(editor) = self.editor.as_mut() {
                    editor.error = Some(error);
                }
                cx.notify();
            }
        }
    }

    fn set_enabled(&mut self, id: &str, enabled: bool, cx: &mut Context<Self>) {
        let Some(a) = self.automation(id) else {
            return;
        };
        let draft = AutomationDraft {
            enabled,
            ..a.draft.clone()
        };
        self.call(
            methods::SAVE_AUTOMATION,
            serde_json::json!({ "id": id, "automation": draft }),
            Some(id.to_owned()),
            cx,
        );
    }

    fn device_spaces<'a>(&self, state: &'a AppState) -> Vec<&'a commutator_proto::Space> {
        let device = self
            .target_device
            .as_deref()
            .or(state.local_device_id.as_deref());
        state
            .spaces_sorted()
            .into_iter()
            .filter(|s| Some(s.device_id.as_str()) == device)
            .collect()
    }

    fn space_name(&self, id: &str, cx: &Context<Self>) -> String {
        self.state
            .read(cx)
            .spaces
            .iter()
            .find(|s| s.id == id)
            .map_or_else(
                || "Missing project".to_owned(),
                |s| s.display_name().to_owned(),
            )
    }

    fn harness_name(&self, id: HarnessId) -> String {
        self.harnesses
            .iter()
            .find(|h| h.id == id)
            .map_or_else(|| format!("{id:?}"), |h| h.name.clone())
    }

    /// A model's label when its provider's list is loaded, else its id.
    fn model_label(&self, harness: HarnessId, id: &str) -> String {
        self.models
            .get(&harness)
            .and_then(|m| m.ready())
            .and_then(|models| models.iter().find(|m| m.id == id))
            .map_or_else(|| id.to_owned(), |m| m.label.clone())
    }

    /// The whole of it in a sentence, as the list will have it.
    fn summary(&self, editor: &Editor, cx: &Context<Self>) -> String {
        let runs = match self.schedule(editor, cx) {
            Ok(AutomationSchedule::Daily { at, weekdays }) if at.is_empty() => days_said(&weekdays),
            Ok(AutomationSchedule::Interval { minutes: 60 }) => "Every hour".to_owned(),
            Ok(AutomationSchedule::Cron { line }) if line.is_empty() => {
                "On a cron schedule".to_owned()
            }
            Ok(AutomationSchedule::Cron { line }) => format!("On cron {line}"),
            Ok(schedule) => describe(&schedule),
            Err(_) => match editor.kind {
                Kind::Daily => days_said(&editor.weekdays),
                Kind::Interval => "On an interval".to_owned(),
                Kind::Cron => "On a cron schedule".to_owned(),
                Kind::Once => "Once".to_owned(),
            },
        };
        let place = match &editor.space_id {
            None => " in a folder of its own".to_owned(),
            Some(id) if editor.worktree => {
                format!(" in a new worktree of {}", self.space_name(id, cx))
            }
            Some(id) => format!(" in {}", self.space_name(id, cx)),
        };
        let agent = match &editor.model {
            Some(model) => format!(
                "{}, {}",
                self.harness_name(editor.harness),
                self.model_label(editor.harness, model)
            ),
            None => self.harness_name(editor.harness),
        };
        let off = if editor.enabled { "" } else { "Off. When on: " };
        format!("{off}{runs}{place}, a new chat with {agent}.")
    }

    // ---- shared pieces ----

    fn icon_button(
        theme: &Theme,
        id: impl Into<SharedString>,
        path: &'static str,
        label: &'static str,
    ) -> gpui::Stateful<gpui::Div> {
        div()
            .id(gpui::ElementId::Name(id.into()))
            .flex_none()
            .size(px(28.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(7.0))
            .cursor_pointer()
            .tab_index(0)
            .role(gpui::Role::Button)
            .aria_label(label)
            .tooltip(widgets::text_tooltip(label))
            .focus_visible(|s| s.border_2().border_color(theme.accent))
            .hover(|s| s.bg(ink(0.07)))
            .child(icon(path).size(px(16.0)).text_color(theme.text_muted))
    }

    fn button(
        theme: &Theme,
        id: impl Into<SharedString>,
        tone: widgets::ActionTone,
        label: impl Into<SharedString>,
    ) -> gpui::Stateful<gpui::Div> {
        widgets::text_action(theme, tone, label.into())
            .id(gpui::ElementId::Name(id.into()))
            .tab_index(0)
            .role(gpui::Role::Button)
            .focus_visible(|s| s.border_2().border_color(theme.accent).opacity(1.0))
    }

    fn label(theme: &Theme, label: impl Into<SharedString>) -> gpui::Div {
        div()
            .text_size(ui_rems(12.0))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(theme.text_muted)
            .child(label.into())
    }

    fn small(theme: &Theme, text: impl Into<SharedString>) -> gpui::Div {
        div()
            .text_size(ui_rems(12.0))
            .text_color(theme.text_muted)
            .child(text.into())
    }

    /// Radios under one thumb: the picked segment raised on a sunken track.
    fn segments(
        theme: &Theme,
        id: &str,
        items: Vec<(&'static str, bool, Box<dyn Fn(&mut Editor)>)>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let raised = popover::surface_bg(theme);
        let mut track = div()
            .flex()
            .flex_row()
            .p(px(2.0))
            .rounded(px(9.0))
            .bg(ink(0.06));
        for (ix, (label, on, pick)) in items.into_iter().enumerate() {
            track = track.child(
                div()
                    .id(SharedString::from(format!("{id}-{ix}")))
                    .flex_1()
                    .min_w_0()
                    .h(px(24.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(7.0))
                    .text_size(ui_rems(12.0))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .cursor_pointer()
                    .tab_index(0)
                    .role(gpui::Role::RadioButton)
                    .aria_toggled(if on {
                        gpui::Toggled::True
                    } else {
                        gpui::Toggled::False
                    })
                    .focus_visible(|s| s.border_2().border_color(theme.accent))
                    .when(on, |el| el.bg(raised).text_color(theme.text).shadow_sm())
                    .when(!on, |el| {
                        el.text_color(theme.text_muted)
                            .hover(|s| s.text_color(theme.text))
                    })
                    .on_click(cx.listener(move |page, _, _, cx| {
                        if let Some(e) = page.editor.as_mut() {
                            pick(e);
                            e.error = None;
                        }
                        cx.notify();
                    }))
                    .child(label),
            );
        }
        track.into_any_element()
    }

    // ---- the list ----

    fn render_device_switcher(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let (mut devices, local_id) = {
            let s = self.state.read(cx);
            (
                s.listed_devices().cloned().collect::<Vec<_>>(),
                s.local_device_id.clone(),
            )
        };
        devices.sort_by(|a, b| {
            a.created_at
                .cmp(&b.created_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        let effective = self.target_device.clone().or_else(|| local_id.clone());
        let mut targets: Vec<Option<String>> = Vec::new();
        let mut options = Vec::new();
        for device in &devices {
            let is_local = local_id.as_deref() == Some(device.id.as_str());
            let glyph = icons::device_glyph(&device.platform);
            let muted = theme.text_muted;
            let option = widgets::SelectOption::new(device.name.clone()).leading(move || {
                icon(glyph)
                    .size(px(16.0))
                    .flex_none()
                    .text_color(muted)
                    .into_any_element()
            });
            options.push(if is_local {
                option.detail("You")
            } else {
                option
            });
            targets.push((!is_local).then(|| device.id.clone()));
        }
        let selected = match targets
            .iter()
            .position(|t| t.as_deref().or(local_id.as_deref()) == effective.as_deref())
        {
            Some(ix) => ix,
            None => {
                let muted = theme.text_muted;
                options.push(widgets::SelectOption::new("This device").leading(move || {
                    icon(icons::LAPTOP)
                        .size(px(16.0))
                        .flex_none()
                        .text_color(muted)
                        .into_any_element()
                }));
                targets.push(self.target_device.clone());
                options.len() - 1
            }
        };
        widgets::select(
            "automations-device-switcher",
            "Device",
            theme,
            |page: &mut Self| &mut page.device_select,
        )
        .options(options, selected)
        .menu_width(260.0)
        .heading("Devices")
        .on_select(move |page, ix, _, cx| {
            if let Some(target) = targets.get(ix) {
                page.set_target_device(target.clone(), cx);
            }
        })
        .render(&self.device_select, cx)
        .into_any_element()
    }

    /// A row's left: the time over the week, a mark on each day it runs; a
    /// schedule without days says what it is.
    fn render_when(theme: &Theme, schedule: &AutomationSchedule) -> AnyElement {
        let big = |text: String| {
            div()
                .text_size(ui_rems(16.0))
                .line_height(px(20.0))
                .font_weight(gpui::FontWeight::MEDIUM)
                .whitespace_nowrap()
                .child(text)
        };
        let small = |text: String| {
            div()
                .text_size(ui_rems(11.0))
                .line_height(px(14.0))
                .text_color(theme.text_muted)
                .truncate()
                .child(text)
        };
        let column = div()
            .w(px(76.0))
            .flex_none()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(5.0));
        match schedule {
            AutomationSchedule::Daily { at, weekdays } => {
                let mut week = div().flex().flex_row().gap(px(3.0));
                for d in WEEK {
                    let due = weekdays.is_empty() || weekdays.contains(&d);
                    week = week.child(
                        div()
                            .w(px(7.0))
                            .flex()
                            .flex_col()
                            .items_center()
                            .text_size(ui_rems(9.0))
                            .line_height(px(12.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(if due {
                                theme.text_muted
                            } else {
                                theme.text_faint
                            })
                            .child(&WEEKDAYS[d as usize][..1])
                            .child(div().mt(px(2.0)).w_full().h(px(3.0)).rounded(px(2.0)).bg(
                                if due {
                                    theme.accent
                                } else {
                                    theme.border_strong
                                },
                            )),
                    );
                }
                column.child(big(at.clone())).child(week)
            }
            AutomationSchedule::Interval { minutes } => column
                .child(big(if minutes % 60 == 0 {
                    format!("{} h", minutes / 60)
                } else {
                    format!("{minutes} min")
                }))
                .child(small("between runs".into())),
            AutomationSchedule::Once { run_at } => {
                let t = run_at.with_timezone(&Local);
                column
                    .child(big(t.format("%H:%M").to_string()))
                    .child(small(t.format("once, %b %-d").to_string()))
            }
            AutomationSchedule::Cron { line } => {
                column.child(big("Cron".into())).child(small(line.clone()))
            }
        }
        .into_any_element()
    }

    fn render_row(
        &self,
        a: &Automation,
        runs: &[&AutomationRun],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = a.id.clone();
        let busy = self.pending.contains(&a.id);
        let expanded = self.expanded.as_deref() == Some(a.id.as_str());
        let on = a.draft.enabled;
        let dim = if on { 1.0 } else { 0.55 };

        let part = |path: &'static str, text: String| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .min_w_0()
                .child(icon(path).size(px(13.0)).text_color(theme.text_muted))
                .child(div().min_w_0().truncate().child(text))
        };
        let place = match &a.draft.space_id {
            Some(space) => part(
                if a.draft.worktree {
                    icons::GIT_BRANCH
                } else {
                    icons::FOLDER
                },
                self.space_name(space, cx),
            ),
            None => part(icons::FOLDER, "No project".into()),
        };
        let agent = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .min_w_0()
            .child(harness_mark(a.draft.harness, 13.0, theme.text_muted))
            .child(div().min_w_0().truncate().child(match &a.draft.model {
                Some(model) => format!(
                    "{}, {}",
                    self.harness_name(a.draft.harness),
                    self.model_label(a.draft.harness, model)
                ),
                None => self.harness_name(a.draft.harness),
            }));
        let next = match (on, a.next_run) {
            (false, _) => "Off".to_owned(),
            (true, Some(next)) => soon(next),
            (true, None) => "No next run".to_owned(),
        };

        let expand_id = id.clone();
        let summary = div()
            .id(SharedString::from(format!("automation-open-{id}")))
            .flex_1()
            .min_w_0()
            .h(px(64.0))
            .pl(px(12.0))
            .pr(px(8.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(14.0))
            .rounded(px(12.0))
            .cursor_pointer()
            .tab_index(0)
            .role(gpui::Role::Button)
            .aria_label(SharedString::from(format!("{} runs", a.draft.name)))
            .aria_expanded(expanded)
            .focus_visible(|s| s.border_2().border_color(theme.accent))
            .on_click(cx.listener(move |page, _, _, cx| {
                page.expanded = if page.expanded.as_deref() == Some(expand_id.as_str()) {
                    None
                } else {
                    Some(expand_id.clone())
                };
                cx.notify();
            }))
            .child(
                div()
                    .opacity(dim)
                    .child(Self::render_when(theme, &a.draft.schedule)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .opacity(dim)
                    .child(
                        div()
                            .text_size(ui_rems(14.0))
                            .line_height(px(20.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .truncate()
                            .child(a.draft.name.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(12.0))
                            .min_w_0()
                            .overflow_hidden()
                            .text_size(ui_rems(12.0))
                            .line_height(px(18.0))
                            .text_color(theme.text_muted)
                            .child(place)
                            .child(agent),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(ui_rems(12.0))
                    .text_color(theme.text_muted)
                    .child(next),
            )
            .child(
                icon(if expanded {
                    icons::ALT_ARROW_UP
                } else {
                    icons::ALT_ARROW_DOWN
                })
                .size(px(14.0))
                .text_color(theme.text_muted),
            );

        let run_id = id.clone();
        let edit_id = id.clone();
        let toggle_id = id.clone();
        let actions = div()
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(2.0))
            .child(
                Self::icon_button(
                    theme,
                    format!("automation-run-{id}"),
                    icons::ACTION_PLAY,
                    "Run now, without the precheck",
                )
                .when(busy, |el| el.opacity(0.4))
                .when(!busy, |el| {
                    el.on_click(cx.listener(move |page, _, _, cx| {
                        page.expanded = Some(run_id.clone());
                        page.call(
                            methods::RUN_AUTOMATION,
                            serde_json::json!({ "id": run_id }),
                            Some(run_id.clone()),
                            cx,
                        );
                    }))
                }),
            )
            .child(
                Self::icon_button(theme, format!("automation-edit-{id}"), icons::PEN, "Edit")
                    .on_click(cx.listener(move |page, _, _, cx| {
                        page.open_editor(Some(edit_id.clone()), cx)
                    })),
            )
            .child(
                widgets::toggle_switch(
                    theme,
                    on,
                    SharedString::from(format!("automation-on-{id}")),
                )
                .id(SharedString::from(format!("automation-toggle-{id}")))
                .ml(px(8.0))
                .role(gpui::Role::Switch)
                .aria_label(SharedString::from(format!("{} on", a.draft.name)))
                .aria_toggled(if on {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
                .tab_index(0)
                .focus_visible(|s| s.border_2().border_color(theme.accent))
                .when(busy, |el| el.opacity(0.5))
                .when(!busy, |el| {
                    el.cursor_pointer().on_click(
                        cx.listener(move |page, _, _, cx| page.set_enabled(&toggle_id, !on, cx)),
                    )
                }),
            );

        let row = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .pr(px(10.0))
            .rounded(px(12.0))
            .when(!expanded, |el| el.hover(|s| s.bg(ink(0.04))))
            .child(summary)
            .child(actions);

        let history = expanded.then(|| {
            let rows: Vec<AnyElement> = if runs.is_empty() {
                vec![
                    Self::small(theme, "No runs yet.")
                        .py(px(5.0))
                        .into_any_element(),
                ]
            } else {
                runs.iter()
                    .take(RUNS_SHOWN)
                    .map(|r| self.render_run(r, theme, cx))
                    .collect()
            };
            let content = div()
                .pl(px(102.0))
                .pr(px(14.0))
                .pt(px(4.0))
                .pb(px(14.0))
                .flex()
                .flex_col()
                .children(rows);
            if crate::motion::reduced_motion(cx) {
                content.into_any_element()
            } else {
                crate::motion::menu_in(SharedString::from(format!("automation-runs-{id}")), content)
                    .into_any_element()
            }
        });
        div()
            .rounded(px(12.0))
            .when(expanded, |el| el.bg(ink(0.05)))
            .child(row)
            .children(history)
            .into_any_element()
    }

    fn render_run(&self, run: &AutomationRun, theme: &Theme, cx: &Context<Self>) -> AnyElement {
        let chat = run
            .chat_id
            .as_deref()
            .and_then(|id| self.state.read(cx).chats.iter().find(|c| c.id == id))
            .and_then(|c| c.title.clone());
        let note = run
            .error
            .clone()
            .or_else(|| run.precheck_output.clone())
            .map(|n| n.trim().to_owned())
            .filter(|n| !n.is_empty());
        let failed = run.status == AutomationRunStatus::Failed;
        let t = run.at.with_timezone(&Local);
        let dot = div().flex_none().mt(px(5.0)).size(px(7.0)).rounded_full();
        let dot = match run.status {
            AutomationRunStatus::Started => dot.bg(theme.success),
            AutomationRunStatus::Failed => dot.bg(theme.danger),
            _ => dot.border(px(1.5)).border_color(theme.text_faint),
        };
        div()
            .flex()
            .flex_row()
            .items_start()
            .gap(px(10.0))
            .py(px(5.0))
            .text_size(ui_rems(12.0))
            .line_height(px(17.0))
            .child(dot)
            .child(
                div()
                    .w(px(100.0))
                    .flex_none()
                    .text_color(theme.text_muted)
                    .whitespace_nowrap()
                    .child(t.format("%b %-d, %H:%M").to_string()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .flex_wrap()
                            .gap_x(px(6.0))
                            .child(div().when(failed, |el| el.text_color(theme.danger)).child(
                                format!(
                                    "{}{}",
                                    status_label(run.status),
                                    if run.trigger == AutomationTrigger::Manual {
                                        " by hand"
                                    } else {
                                        ""
                                    }
                                ),
                            ))
                            .when_some(chat, |el, chat| {
                                el.child(div().text_color(theme.text_muted).child(chat))
                            }),
                    )
                    .when_some(note, |el, note| {
                        el.child(
                            div()
                                .mt(px(2.0))
                                .text_color(theme.text_muted)
                                .font_family(theme.font_mono.clone())
                                .line_clamp(3)
                                .child(note),
                        )
                    }),
            )
            .into_any_element()
    }

    fn render_empty(theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        div()
            .py(px(72.0))
            .px(px(16.0))
            .flex()
            .flex_col()
            .items_center()
            .text_center()
            .child(icon(icons::CLOCK_CIRCLE).size(px(32.0)).text_color(theme.text_faint))
            .child(
                div()
                    .mt(px(12.0))
                    .mb(px(4.0))
                    .text_size(ui_rems(15.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child("Nothing scheduled yet"),
            )
            .child(
                div()
                    .max_w(px(400.0))
                    .mb(px(16.0))
                    .text_size(ui_rems(13.0))
                    .text_color(theme.text_muted)
                    .child("An automation starts an agent with your prompt, in a new chat on this device, at the times you set."),
            )
            .child(
                Self::button(theme, "automation-first", widgets::ActionTone::Filled, "Create the first one")
                    .on_click(cx.listener(|page, _, _, cx| page.open_editor(None, cx))),
            )
            .into_any_element()
    }

    // ---- the editor ----

    /// A property a line: its label, then the settings select over the
    /// dialog. A choice is (label, picked, what picking it does); `marks`
    /// lead the first choices with their provider's icon.
    #[allow(clippy::too_many_arguments)]
    fn prop(
        &self,
        theme: &Theme,
        prop: Prop,
        label: &'static str,
        choices: Vec<(String, bool, Box<dyn Fn(&mut Editor)>)>,
        marks: &[HarnessId],
        search: Option<Entity<ComposerInput>>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = choices.iter().position(|(_, on, _)| *on).unwrap_or(0);
        let mut options = Vec::with_capacity(choices.len());
        let mut picks = Vec::with_capacity(choices.len());
        for (ix, (text, _, pick)) in choices.into_iter().enumerate() {
            let option = widgets::SelectOption::new(text);
            options.push(match marks.get(ix).copied() {
                Some(harness) => {
                    let muted = theme.text_muted;
                    option.leading(move || harness_mark(harness, 16.0, muted).into_any_element())
                }
                None => option,
            });
            picks.push(pick);
        }
        let slot = prop as usize;
        let select = widgets::select(
            format!("automation-{}", label.to_lowercase().replace(' ', "-")),
            label,
            theme,
            move |page: &mut Self| &mut page.selects[slot],
        )
        .options(options, selected)
        .width(240.0)
        .menu_width(260.0)
        .open_rightward()
        .in_dialog()
        .on_select(move |page, ix, _, cx| {
            if let (Some(e), Some(pick)) = (page.editor.as_mut(), picks.get(ix)) {
                pick(e);
                e.error = None;
            }
            cx.notify();
        });
        let select = match search {
            Some(input) => select.search(input),
            None => select,
        };
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .min_h(px(40.0))
            .child(Self::label(theme, label).w(px(92.0)).flex_none())
            .child(select.render(&self.selects[slot], cx))
            .into_any_element()
    }

    fn render_when_section(
        &self,
        editor: &Editor,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let kinds: Vec<(&'static str, bool, Box<dyn Fn(&mut Editor)>)> = [
            (Kind::Daily, "Days"),
            (Kind::Interval, "Interval"),
            (Kind::Cron, "Cron"),
            (Kind::Once, "Once"),
        ]
        .into_iter()
        .map(|(kind, label)| {
            (
                label,
                editor.kind == kind,
                Box::new(move |e: &mut Editor| e.kind = kind) as Box<dyn Fn(&mut Editor)>,
            )
        })
        .collect();
        // A big field: no box until pointed at, as a value to set.
        let big = |input: &Entity<ComposerInput>, width: Option<f32>| {
            div()
                .when_some(width, |el, w| el.w(px(w)))
                .when(width.is_none(), |el| el.w_full())
                .h(px(40.0))
                .px(px(6.0))
                .ml(px(-6.0))
                .flex()
                .items_center()
                .rounded(px(8.0))
                .hover(|s| s.bg(ink(0.06)))
                .text_size(ui_rems(24.0))
                .font_weight(gpui::FontWeight::MEDIUM)
                .child(input.clone())
        };
        let boxed = |input: &Entity<ComposerInput>, mono: bool| {
            div()
                .w_full()
                .h(px(40.0))
                .px(px(10.0))
                .flex()
                .items_center()
                .rounded(px(8.0))
                .border_1()
                .border_color(theme.border)
                .when(mono, |el| el.font_family(theme.font_mono.clone()))
                .child(input.clone())
        };
        let timing = match editor.kind {
            Kind::Daily => {
                let preset = |id: &'static str, label: &'static str, set: &'static [u8]| {
                    let pressed = {
                        let mut a = editor.weekdays.clone();
                        a.sort_unstable();
                        a == set
                    };
                    Self::button(
                        theme,
                        id,
                        if pressed {
                            widgets::ActionTone::Filled
                        } else {
                            widgets::ActionTone::Quiet
                        },
                        label,
                    )
                    .aria_toggled(if pressed {
                        gpui::Toggled::True
                    } else {
                        gpui::Toggled::False
                    })
                    .on_click(cx.listener(move |page, _, _, cx| {
                        if let Some(e) = page.editor.as_mut() {
                            e.weekdays = set.to_vec();
                        }
                        cx.notify();
                    }))
                };
                let mut days = div().flex().flex_row().gap(px(4.0));
                for d in WEEK {
                    let on = editor.weekdays.contains(&d);
                    days = days.child(
                        div()
                            .id(SharedString::from(format!("automation-day-{d}")))
                            .flex_1()
                            .min_w_0()
                            .h(px(40.0))
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .gap(px(5.0))
                            .rounded(px(8.0))
                            .text_size(ui_rems(11.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(if on { theme.text } else { theme.text_faint })
                            .cursor_pointer()
                            .tab_index(0)
                            .role(gpui::Role::CheckBox)
                            .aria_label(WEEKDAYS[d as usize])
                            .aria_toggled(if on {
                                gpui::Toggled::True
                            } else {
                                gpui::Toggled::False
                            })
                            .focus_visible(|s| s.border_2().border_color(theme.accent))
                            .hover(|s| s.bg(ink(0.06)))
                            .on_click(cx.listener(move |page, _, _, cx| {
                                if let Some(e) = page.editor.as_mut() {
                                    match e.weekdays.iter().position(|x| *x == d) {
                                        // One always stays picked: none would read as every day.
                                        Some(ix) if e.weekdays.len() > 1 => {
                                            e.weekdays.remove(ix);
                                        }
                                        Some(_) => {}
                                        None => {
                                            e.weekdays.push(d);
                                            e.weekdays.sort_unstable();
                                        }
                                    }
                                }
                                cx.notify();
                            }))
                            .child(WEEKDAYS[d as usize])
                            .child(div().w(px(22.0)).h(px(4.0)).rounded(px(2.0)).bg(if on {
                                theme.accent
                            } else {
                                theme.border_strong
                            })),
                    );
                }
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(2.0))
                            .child(
                                // HH:MM as two fields, the colon drawn between.
                                div()
                                    .h(px(40.0))
                                    .px(px(6.0))
                                    .ml(px(-6.0))
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .rounded(px(8.0))
                                    .hover(|s| s.bg(ink(0.06)))
                                    .text_size(ui_rems(24.0))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .child(div().w(px(34.0)).child(self.inputs.hour.clone()))
                                    .child(
                                        div().px(px(2.0)).text_color(theme.text_muted).child(":"),
                                    )
                                    .child(div().w(px(34.0)).child(self.inputs.minute.clone())),
                            )
                            .child(div().flex_1())
                            .child(preset(
                                "automation-every-day",
                                "Every day",
                                &[0, 1, 2, 3, 4, 5, 6],
                            ))
                            .child(preset("automation-weekdays", "Weekdays", &[1, 2, 3, 4, 5])),
                    )
                    .child(days)
            }
            Kind::Interval => div().child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .child(big(&self.inputs.minutes, Some(110.0)))
                    .child(Self::small(theme, "minutes between runs")),
            ),
            Kind::Cron => div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(boxed(&self.inputs.cron, true))
                .child(Self::small(
                    theme,
                    "Minute, hour, day, month, weekday, in this device's time.",
                )),
            Kind::Once => div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(boxed(&self.inputs.once, false))
                .child(Self::small(
                    theme,
                    "YYYY-MM-DD HH:MM. It runs that one time.",
                )),
        };
        div()
            .flex()
            .flex_col()
            .child(Self::section_title(theme, "When"))
            .child(Self::segments(theme, "automation-kind", kinds, cx))
            .child(div().pt(px(14.0)).px(px(3.0)).child(timing))
            .into_any_element()
    }

    fn section_title(theme: &Theme, title: &'static str) -> gpui::Div {
        div()
            .mb(px(10.0))
            .text_size(ui_rems(13.0))
            .line_height(px(20.0))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(theme.text)
            .child(title)
    }

    fn render_where_section(
        &self,
        editor: &Editor,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut providers: Vec<(String, bool, Box<dyn Fn(&mut Editor)>)> = self
            .harnesses
            .iter()
            .map(|h| {
                let id = h.id;
                (
                    h.name.clone(),
                    editor.harness == id,
                    Box::new(move |e: &mut Editor| {
                        if e.harness != id {
                            e.harness = id;
                            e.model = None;
                        }
                    }) as Box<dyn Fn(&mut Editor)>,
                )
            })
            .collect();
        let mut marks: Vec<HarnessId> = self.harnesses.iter().map(|h| h.id).collect();
        if !providers.iter().any(|(_, on, _)| *on) {
            // Not listed (off, or not loaded yet): it still reads as picked.
            providers.push((self.harness_name(editor.harness), true, Box::new(|_| {})));
            marks.push(editor.harness);
        }
        let provider = self.prop(theme, Prop::Provider, "Agent", providers, &marks, None, cx);

        let loaded = self.models.get(&editor.harness);
        let mut models: Vec<(String, bool, Box<dyn Fn(&mut Editor)>)> = vec![(
            match loaded {
                Some(Loadable::Ready(_) | Loadable::Error(_)) => "Default".to_owned(),
                _ => "Default · loading models…".to_owned(),
            },
            editor.model.is_none(),
            Box::new(|e: &mut Editor| e.model = None),
        )];
        if let Some(Loadable::Ready(list)) = loaded {
            for m in list {
                let id = m.id.clone();
                models.push((
                    m.label.clone(),
                    editor.model.as_deref() == Some(m.id.as_str()),
                    Box::new(move |e: &mut Editor| e.model = Some(id.clone())),
                ));
            }
        }
        if let Some(saved) = editor.model.clone()
            && !models.iter().any(|(_, on, _)| *on)
        {
            // A saved model the list lacks stays pickable.
            let pick = saved.clone();
            models.push((
                self.model_label(editor.harness, &saved),
                true,
                Box::new(move |e: &mut Editor| e.model = Some(pick.clone())),
            ));
        }
        let model = self.prop(
            theme,
            Prop::Model,
            "Model",
            models,
            &[],
            Some(self.model_search.clone()),
            cx,
        );

        let spaces: Vec<(String, String)> = self
            .device_spaces(self.state.read(cx))
            .into_iter()
            .map(|s| (s.id.clone(), s.display_name().to_owned()))
            .collect();
        let mut projects: Vec<(String, bool, Box<dyn Fn(&mut Editor)>)> = vec![(
            "No project".to_owned(),
            editor.space_id.is_none(),
            Box::new(|e: &mut Editor| e.space_id = None),
        )];
        for (id, name) in spaces {
            let pick = id.clone();
            projects.push((
                name,
                editor.space_id.as_deref() == Some(id.as_str()),
                Box::new(move |e: &mut Editor| e.space_id = Some(pick.clone())),
            ));
        }
        if !projects.iter().any(|(_, on, _)| *on)
            && let Some(id) = editor.space_id.clone()
        {
            projects.push((self.space_name(&id, cx), true, Box::new(|_| {})));
        }
        let project = self.prop(
            theme,
            Prop::Project,
            "Project",
            projects,
            &[],
            Some(self.project_search.clone()),
            cx,
        );

        let workspace = editor.space_id.is_some().then(|| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .min_h(px(36.0))
                .child(Self::label(theme, "Workspace").w(px(92.0)).flex_none())
                .child(div().flex_1().min_w_0().child(Self::segments(
                    theme,
                    "automation-workspace",
                    vec![
                        (
                            "Worktree",
                            editor.worktree,
                            Box::new(|e: &mut Editor| e.worktree = true),
                        ),
                        (
                            "Folder",
                            !editor.worktree,
                            Box::new(|e: &mut Editor| e.worktree = false),
                        ),
                    ],
                    cx,
                )))
        });
        let note = match loaded {
            Some(Loadable::Error(err)) => Some(format!("Couldn't list the models: {err}")),
            _ => None,
        };
        div()
            .flex()
            .flex_col()
            .child(Self::section_title(theme, "Where"))
            .child(provider)
            .child(model)
            .children(note.map(|n| Self::small(theme, n).pl(px(100.0)).pb(px(6.0))))
            .child(project)
            .children(workspace)
            .into_any_element()
    }

    fn render_advanced_section(
        &self,
        editor: &Editor,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = editor.advanced;
        let more = div()
            .id("automation-more")
            .w_full()
            .h(px(20.0))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .cursor_pointer()
            .tab_index(0)
            .role(gpui::Role::Button)
            .aria_expanded(open)
            .focus_visible(|s| s.border_2().border_color(theme.accent))
            .text_size(ui_rems(13.0))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .on_click(cx.listener(|page, _, _, cx| {
                if let Some(e) = page.editor.as_mut() {
                    e.advanced = !e.advanced;
                }
                cx.notify();
            }))
            .child("Late runs and precheck")
            .child(
                icon(if open {
                    icons::ALT_ARROW_UP
                } else {
                    icons::ALT_ARROW_DOWN
                })
                .size(px(14.0))
                .text_color(theme.text_muted),
            );
        let body = open.then(|| {
            let mut graces: Vec<(String, bool, Box<dyn Fn(&mut Editor)>)> = GRACES
                .iter()
                .map(|(minutes, label)| {
                    let minutes = *minutes;
                    (
                        (*label).to_owned(),
                        editor.grace == minutes,
                        Box::new(move |e: &mut Editor| e.grace = minutes) as Box<dyn Fn(&mut Editor)>,
                    )
                })
                .collect();
            if !GRACES.iter().any(|(m, _)| *m == editor.grace) {
                graces.push((format!("{} min late", editor.grace), true, Box::new(|_| {})));
            }
            div()
                .pt(px(10.0))
                .flex()
                .flex_col()
                .child(self.prop(theme, Prop::Grace, "Start up to", graces, &[], None, cx))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_start()
                        .gap(px(8.0))
                        .pt(px(4.0))
                        .child(Self::label(theme, "Precheck").w(px(92.0)).flex_none().pt(px(8.0)))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .px(px(8.0))
                                .py(px(6.0))
                                .rounded(px(8.0))
                                .border_1()
                                .border_color(theme.border)
                                .font_family(theme.font_mono.clone())
                                .child(self.inputs.precheck.clone()),
                        ),
                )
                .child(
                    Self::small(theme, "Runs in the project's folder first. Exit 0 starts the agent, anything else skips the run; Run now skips it.")
                        .pl(px(100.0))
                        .pt(px(6.0)),
                )
        });
        div()
            .flex()
            .flex_col()
            .child(more)
            .children(body)
            .into_any_element()
    }

    fn render_editor(
        &self,
        editor: &Editor,
        viewport: gpui::Size<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::of(cx).for_popup();
        let width = (f32::from(viewport.width) - 32.0).min(960.0);
        let height = (f32::from(viewport.height) - 32.0).min(680.0);
        let narrow = width < 720.0;
        let new = editor.id.is_none();
        let prompt_empty = self.inputs.prompt.read(cx).text().trim().is_empty();

        let examples = (new && prompt_empty).then(|| {
            let mut chips = div().flex().flex_row().flex_wrap().gap(px(6.0));
            for (ix, x) in EXAMPLES.iter().enumerate() {
                chips = chips.child(
                    div()
                        .id(SharedString::from(format!("automation-example-{ix}")))
                        .h(px(26.0))
                        .px(px(10.0))
                        .flex()
                        .items_center()
                        .rounded_full()
                        .bg(ink(0.06))
                        .hover(|s| s.bg(ink(0.10)))
                        .text_size(ui_rems(12.0))
                        .cursor_pointer()
                        .tab_index(0)
                        .role(gpui::Role::Button)
                        .focus_visible(|s| s.border_2().border_color(theme.accent))
                        .on_click(cx.listener(move |page, _, _, cx| page.use_example(ix, cx)))
                        .child(x.name),
                );
            }
            div()
                .pt(px(16.0))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(Self::label(&theme, "Or start from"))
                .child(chips)
        });
        let main = div()
            .id("automation-sheet")
            .flex_1()
            .min_w_0()
            .when(!narrow, |el| el.overflow_y_scroll())
            .pt(px(28.0))
            .px(px(28.0))
            .pb(px(20.0))
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(34.0))
                    .mr(px(32.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(self.inputs.name.clone()),
            )
            .child(
                div()
                    .mt(px(14.0))
                    .flex_1()
                    .child(self.inputs.prompt.clone()),
            )
            .children(examples);

        let section = |first: bool| {
            div()
                .px(px(20.0))
                .py(px(18.0))
                .when(first, |el| el.pt(px(16.0)))
                .when(!first, |el| el.border_t_1().border_color(theme.border))
        };
        let side = div()
            .id("automation-side")
            .when(!narrow, |el| {
                el.w(px(388.0)).flex_none().border_l_1().overflow_y_scroll()
            })
            .when(narrow, |el| el.border_t_1())
            .border_color(theme.border)
            .child(section(true).child(self.render_when_section(editor, &theme, cx)))
            .child(section(false).child(self.render_where_section(editor, &theme, cx)))
            .child(section(false).child(self.render_advanced_section(editor, &theme, cx)));

        let panes = div()
            .id("automation-panes")
            .flex_1()
            .min_h_0()
            .flex()
            .when(narrow, |el| el.flex_col().overflow_y_scroll())
            .when(!narrow, |el| el.flex_row())
            .child(main)
            .child(side);

        let error = editor.error.clone();
        let busy = editor.busy;
        let on = editor.enabled;
        let summary = self.summary(editor, cx);
        let editing = editor.id.clone();
        let footer = div()
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .min_h(px(60.0))
            .pl(px(20.0))
            .pr(px(16.0))
            .py(px(12.0))
            .border_t_1()
            .border_color(theme.border)
            .child(
                widgets::toggle_switch(&theme, on, "automation-enabled")
                    .id("automation-enabled-toggle")
                    .flex_none()
                    .role(gpui::Role::Switch)
                    .aria_label("On")
                    .aria_toggled(if on {
                        gpui::Toggled::True
                    } else {
                        gpui::Toggled::False
                    })
                    .cursor_pointer()
                    .tab_index(0)
                    .focus_visible(|s| s.border_2().border_color(theme.accent))
                    .on_click(cx.listener(|page, _, _, cx| {
                        if let Some(e) = page.editor.as_mut() {
                            e.enabled = !e.enabled;
                        }
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .mx(px(4.0))
                    .text_size(ui_rems(12.0))
                    .line_height(px(17.0))
                    .line_clamp(2)
                    .text_color(if error.is_some() {
                        theme.danger
                    } else {
                        theme.text_muted
                    })
                    .child(error.unwrap_or(summary)),
            )
            .when_some(editing.clone(), |el, id| {
                let key = id.clone();
                el.child(
                    Self::button(
                        &theme,
                        "automation-delete",
                        widgets::ActionTone::Quiet,
                        "Delete",
                    )
                    .text_color(theme.danger)
                    .on_click(cx.listener(move |page, _, _, cx| {
                        page.editor = None;
                        page.call(
                            methods::DELETE_AUTOMATION,
                            serde_json::json!({ "id": id }),
                            Some(key.clone()),
                            cx,
                        );
                    })),
                )
            })
            .child(
                Self::button(
                    &theme,
                    "automation-cancel",
                    widgets::ActionTone::Filled,
                    "Cancel",
                )
                .on_click(cx.listener(|page, _, _, cx| {
                    page.editor = None;
                    cx.notify();
                })),
            )
            .child(
                Self::button(
                    &theme,
                    "automation-save",
                    widgets::ActionTone::Solid,
                    match (busy, new) {
                        (true, _) => "Saving…",
                        (false, true) => "Create",
                        (false, false) => "Save",
                    },
                )
                .when(busy, |el| el.opacity(0.5))
                .when(!busy, |el| {
                    el.on_click(cx.listener(|page, _, _, cx| page.save(cx)))
                }),
            );

        let close = Self::icon_button(&theme, "automation-close", icons::CLOSE, "Close")
            .absolute()
            .top(px(12.0))
            .right(px(12.0))
            .on_click(cx.listener(|page, _, _, cx| {
                page.editor = None;
                cx.notify();
            }));

        let card = div()
            .id("automation-editor-card")
            .relative()
            .w(px(width))
            .h(px(height))
            .rounded(px(16.0))
            .bg(popover::surface_bg(&theme))
            .border_1()
            .border_color(crate::theme::hairline(0.10))
            .when(!theme.is_frost(), |el| el.shadow_lg())
            .overflow_hidden()
            .flex()
            .flex_col()
            .text_color(theme.text)
            .role(gpui::Role::Dialog)
            .aria_label(if new {
                "Create automation"
            } else {
                "Edit automation"
            })
            .on_key_down(cx.listener(|page, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    page.editor = None;
                    cx.notify();
                    cx.stop_propagation();
                }
            }))
            // A press on the scrim closes it, unless a select's menu (outside
            // the card, over it) took that press.
            .on_mouse_down_out(cx.listener(|page, _, _, cx| {
                if !page.selects.iter().any(|s| s.is_shown()) {
                    page.editor = None;
                    cx.notify();
                }
            }))
            .child(panes)
            .child(footer)
            .child(close)
            .into_any_element();
        popover::modal("automation-editor", viewport, card)
    }

    fn on_scroll_hovered(&mut self, hovered: &bool, _: &mut Window, cx: &mut Context<Self>) {
        if self.scroll.set_list_hovered(*hovered) {
            cx.notify();
        }
    }
}

impl popover::ScrollRailHost for AutomationsPage {
    fn rail_bar(&mut self) -> &mut popover::MenuScrollbarState {
        self.scroll.rail_bar()
    }

    fn rail_scroll(&self) -> Option<gpui::ScrollHandle> {
        self.scroll.rail_scroll()
    }
}

/// A number field's text kept to digits: `len` of them at most, and `max`.
fn digits(text: &str, len: usize, max: u32) -> String {
    let kept: String = text
        .chars()
        .filter(char::is_ascii_digit)
        .take(len)
        .collect();
    match kept.parse::<u32>() {
        Ok(n) if n > max => max.to_string(),
        _ => kept,
    }
}

/// A provider's icon, in its brand color where it has one.
fn harness_mark(harness: HarnessId, size: f32, muted: gpui::Hsla) -> gpui::Svg {
    let (path, tint) = crate::pickers::harness_brand_icon(harness);
    icon(path)
        .size(px(size))
        .flex_none()
        .text_color(tint.unwrap_or(muted))
}

/// "Weekdays", "Every day", "Mon, Wed".
fn days_said(weekdays: &[u8]) -> String {
    let mut days = weekdays.to_vec();
    days.sort_unstable();
    match days.as_slice() {
        [] | [0, 1, 2, 3, 4, 5, 6] => "Every day".to_owned(),
        [1, 2, 3, 4, 5] => "Weekdays".to_owned(),
        [0, 6] => "Weekends".to_owned(),
        _ => WEEK
            .iter()
            .filter(|d| days.contains(d))
            .map(|d| WEEKDAYS[*d as usize])
            .collect::<Vec<_>>()
            .join(", "),
    }
}

/// "Weekdays at 09:30", "Every 15 minutes", …
fn describe(schedule: &AutomationSchedule) -> String {
    match schedule {
        AutomationSchedule::Daily { at, weekdays } => format!("{} at {at}", days_said(weekdays)),
        AutomationSchedule::Interval { minutes } if minutes % 60 == 0 => {
            format!("Every {} hours", minutes / 60)
        }
        AutomationSchedule::Interval { minutes } => format!("Every {minutes} minutes"),
        AutomationSchedule::Cron { line } => format!("On cron {line}"),
        AutomationSchedule::Once { run_at } => {
            format!(
                "Once, {}",
                run_at.with_timezone(&Local).format("%b %-d at %H:%M")
            )
        }
    }
}

/// "Today 09:30", "Tomorrow 09:30", "Thu 09:30", "Dec 24 09:30".
fn soon(t: DateTime<Utc>) -> String {
    let t = t.with_timezone(&Local);
    let ahead = (t.date_naive() - Local::now().date_naive()).num_days();
    let day = match ahead {
        0 => "Today".to_owned(),
        1 => "Tomorrow".to_owned(),
        2..=6 => t.format("%a").to_string(),
        _ => t.format("%b %-d").to_string(),
    };
    format!("{day} {}", t.format("%H:%M"))
}

fn status_label(status: AutomationRunStatus) -> &'static str {
    match status {
        AutomationRunStatus::Started => "Started",
        AutomationRunStatus::SkippedPrecheck => "Skipped by the precheck",
        AutomationRunStatus::SkippedMissed => "Missed, too late to start",
        AutomationRunStatus::Failed => "Failed",
    }
}

impl Render for AutomationsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(input) = self.focus_next.take() {
            window.focus(&input.read(cx).focus_handle(cx), cx);
        }
        self.ensure_models(cx);
        let theme = Theme::of(cx).for_settings_surface();
        let switcher = self.render_device_switcher(&theme, cx);
        let new_button = Self::button(
            &theme,
            "automation-new",
            widgets::ActionTone::Filled,
            "New automation",
        )
        .gap(px(6.0))
        .on_click(cx.listener(|page, _, _, cx| page.open_editor(None, cx)));
        let header = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(12.0))
            .mt(px(4.0))
            .mb(px(24.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(widgets::page_header(&theme, "Automations", None))
                    .child(
                        div()
                            .mt(px(2.0))
                            .text_size(ui_rems(12.0))
                            .text_color(theme.text_muted)
                            .child("Each run is a new chat on this device. They run while its engine does: keep Commutator running after you quit, or use a server."),
                    ),
            )
            .child(switcher)
            .child(new_button);
        let mut column = widgets::page_column().child(header);
        match &self.snapshot {
            Loadable::Idle | Loadable::Loading => {
                column = column.child(
                    div()
                        .h(px(160.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(crate::loaders::ring_spinner(
                            "automations-loading",
                            20.0,
                            theme.text_muted,
                        )),
                );
            }
            Loadable::Error(message) => {
                column = column
                    .child(widgets::error_strip(&theme, message.clone()))
                    .child(
                        widgets::ghost_action(&theme)
                            .id("automations-retry")
                            .mt(px(8.0))
                            .on_click(cx.listener(|page, _, _, cx| page.load(cx)))
                            .child("Retry"),
                    );
            }
            Loadable::Ready(snapshot) if snapshot.automations.is_empty() => {
                column = column.child(Self::render_empty(&theme, cx));
            }
            Loadable::Ready(snapshot) => {
                let snapshot = snapshot.clone();
                let rows: Vec<AnyElement> = snapshot
                    .automations
                    .iter()
                    .map(|a| {
                        let runs: Vec<&AutomationRun> = snapshot
                            .runs
                            .iter()
                            .filter(|r| r.automation_id == a.id)
                            .collect();
                        self.render_row(a, &runs, &theme, cx)
                    })
                    .collect();
                column = column.child(div().flex().flex_col().gap(px(2.0)).children(rows));
            }
        }
        let editor = self.editor.take();
        let dialog = editor
            .as_ref()
            .map(|e| self.render_editor(e, window.viewport_size(), cx));
        self.editor = editor;
        crate::toast::take_error(&mut self.error, cx);
        let scrollbar = popover::rail(self, "automations-page-scrollbar", &theme, cx);
        div()
            .id("automations-page-host")
            .relative()
            .size_full()
            .on_hover(cx.listener(Self::on_scroll_hovered))
            .child(
                crate::edge_fade::edge_faded(
                    16.0,
                    true,
                    true,
                    div()
                        .id("automations-page")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll.scroll)
                        .child(column),
                )
                .fade_overflow_y(&self.scroll.scroll),
            )
            .children(scrollbar)
            .children(dialog)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn number_fields_keep_digits() {
        assert_eq!(super::digits("12:3", 2, 23), "12");
        assert_eq!(super::digits("фыв9", 2, 23), "9");
        assert_eq!(super::digits("99", 2, 23), "23");
        assert_eq!(super::digits("75", 2, 59), "59");
        assert_eq!(super::digits("", 2, 59), "");
    }
}
