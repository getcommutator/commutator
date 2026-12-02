//! Settings → Automations: prompts a device's engine runs on a schedule,
//! each run a new chat there (`crates/engine/src/automations.rs`).
//!
//! Per-device like Providers: the page-header device switcher retargets the
//! `ListAutomations` / `SaveAutomation` / `DeleteAutomation` / `RunAutomation`
//! calls at any registered device over the relay-forwarded RPCs. The editor
//! opens above the list, not in a dialog, so a long prompt scrolls with the
//! page.

use chrono::{DateTime, Local, NaiveDateTime, TimeZone, Utc};
use gpui::{
    AnyElement, Context, Entity, Focusable, IntoElement, Render, SharedString, Subscription, Task,
    Window, div, prelude::*, px,
};

use commutator_engine::registry::{HarnessDescriptor, descriptor_enabled};
use commutator_proto::{
    Automation, AutomationDraft, AutomationRun, AutomationRunStatus, AutomationSchedule,
    AutomationTrigger, AutomationsSnapshot, HarnessId, Model,
};
use commutator_rpc::methods;

use crate::composer::{ComposerInput, ComposerInputEvent};
use crate::popover::{self, Loadable};
use crate::settings::widgets;
use crate::state::AppState;
use crate::theme::Theme;

/// Runs listed under an opened automation.
const RUNS_SHOWN: usize = 10;
const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Daily,
    Interval,
    Cron,
    Once,
}

const KINDS: [(Kind, &str); 4] = [
    (Kind::Daily, "Daily"),
    (Kind::Interval, "Interval"),
    (Kind::Cron, "Cron"),
    (Kind::Once, "Once"),
];

struct Inputs {
    name: Entity<ComposerInput>,
    prompt: Entity<ComposerInput>,
    at: Entity<ComposerInput>,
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
    weekdays: Vec<u8>,
    space_id: Option<String>,
    worktree: bool,
    harness: HarnessId,
    /// `None`: the provider's default model.
    model: Option<String>,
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
    /// The target device's models, per provider, loaded as the editor asks.
    models: std::collections::HashMap<HarnessId, Loadable<Vec<Model>>>,
    model_select: widgets::SelectState,
    model_tasks: Vec<Task<()>>,
    inputs: Inputs,
    editor: Option<Editor>,
    /// The automation whose runs are shown.
    expanded: Option<String>,
    /// Automations with a call in flight (toggle, run now, delete).
    pending: std::collections::HashSet<String>,
    focus_next: Option<Entity<ComposerInput>>,
    error: Option<String>,
    load_task: Option<Task<()>>,
    harness_task: Option<Task<()>>,
    action_tasks: Vec<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl AutomationsPage {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let mut subscriptions = vec![cx.observe(&state, |_, _, cx| cx.notify())];
        let mut make = |placeholder: &str, lines: bool, cx: &mut Context<Self>| {
            let placeholder = SharedString::from(placeholder.to_owned());
            let input = cx.new(|cx| {
                let input = ComposerInput::new(placeholder, cx).with_tab_stop();
                if lines {
                    input.with_viewport_height(120.0)
                } else {
                    input.with_single_line()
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
            name: make("Review PRs", false, cx),
            prompt: make("Review the pull requests that ask for my review", true, cx),
            at: make("09:30", false, cx),
            minutes: make("60", false, cx),
            cron: make("0 9 * * 1-5", false, cx),
            once: make("2026-12-24 09:00", false, cx),
            precheck: make(
                "gh pr list --search review-requested:@me | grep -q .",
                false,
                cx,
            ),
        };
        let mut page = Self {
            state,
            scroll: widgets::PageScroll::default(),
            snapshot: Loadable::Idle,
            harnesses: Vec::new(),
            target_device: None,
            device_select: widgets::SelectState::default(),
            models: Default::default(),
            model_select: widgets::SelectState::default(),
            model_tasks: Vec::new(),
            inputs,
            editor: None,
            expanded: None,
            pending: Default::default(),
            focus_next: None,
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

    /// The editor's model picker: Default, then the provider's models.
    fn render_model_select(
        &self,
        editor: &Editor,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let models: Vec<(String, String)> = match self.models.get(&editor.harness) {
            Some(Loadable::Ready(models)) => models
                .iter()
                .map(|m| (m.id.clone(), m.label.clone()))
                .collect(),
            _ => Vec::new(),
        };
        let mut ids: Vec<Option<String>> = vec![None];
        let mut options = vec![widgets::SelectOption::new("Default")];
        for (id, label) in models {
            ids.push(Some(id));
            options.push(widgets::SelectOption::new(label));
        }
        // A saved model the list doesn't (yet) have stays pickable.
        if let Some(saved) = editor
            .model
            .as_ref()
            .filter(|m| !ids.contains(&Some((*m).clone())))
        {
            ids.push(Some(saved.clone()));
            options.push(widgets::SelectOption::new(saved.clone()));
        }
        let selected = ids.iter().position(|id| *id == editor.model).unwrap_or(0);
        let loading = matches!(
            self.models.get(&editor.harness),
            Some(Loadable::Loading) | None
        );
        let hint = match self.models.get(&editor.harness) {
            Some(Loadable::Error(err)) => Some(format!("Couldn't list its models: {err}")),
            _ if loading => Some("Loading models…".to_owned()),
            _ => None,
        };
        let select = widgets::select("automation-model", "Model", theme, |page: &mut Self| {
            &mut page.model_select
        })
        .options(options, selected)
        .menu_width(280.0)
        .on_select(move |page, ix, _, cx| {
            if let (Some(editor), Some(id)) = (page.editor.as_mut(), ids.get(ix)) {
                editor.model = id.clone();
                editor.error = None;
            }
            cx.notify();
        })
        .render(&self.model_select, cx);
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(Self::label(theme, "Model"))
            .child(div().flex().child(select))
            .when_some(hint, |el, hint| el.child(Self::hint(theme, hint)))
            .into_any_element()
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
        let saving = method == methods::SAVE_AUTOMATION;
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

    fn open_editor(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        let existing = id.as_deref().and_then(|id| self.automation(id)).cloned();
        let draft = existing.map(|a| a.draft);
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
        self.set_text(&self.inputs.at, "09:00", cx);
        self.set_text(&self.inputs.minutes, "60", cx);
        self.set_text(&self.inputs.cron, "", cx);
        let tomorrow = Local::now() + chrono::Duration::days(1);
        self.set_text(
            &self.inputs.once,
            &tomorrow.format("%Y-%m-%d 09:00").to_string(),
            cx,
        );
        let mut weekdays = vec![1, 2, 3, 4, 5];
        let kind = match draft.as_ref().map(|d| &d.schedule) {
            None => Kind::Daily,
            Some(AutomationSchedule::Daily { at, weekdays: days }) => {
                self.set_text(&self.inputs.at, at, cx);
                weekdays = if days.is_empty() {
                    (0..7).collect()
                } else {
                    days.clone()
                };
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
        self.editor = Some(Editor {
            id,
            enabled: draft.as_ref().is_none_or(|d| d.enabled),
            kind,
            weekdays,
            space_id: draft.as_ref().and_then(|d| d.space_id.clone()),
            worktree: draft.as_ref().is_some_and(|d| d.worktree),
            harness: draft.as_ref().map_or(default_harness, |d| d.harness),
            model: draft.as_ref().and_then(|d| d.model.clone()),
            busy: false,
            error: None,
        });
        self.focus_next = Some(self.inputs.name.clone());
        cx.notify();
    }

    /// The editor as a draft, or what's wrong with it.
    fn draft(&self, editor: &Editor, cx: &Context<Self>) -> Result<AutomationDraft, String> {
        let schedule = match editor.kind {
            Kind::Daily => {
                if editor.weekdays.is_empty() {
                    return Err("Pick at least one day".into());
                }
                AutomationSchedule::Daily {
                    at: self.text(&self.inputs.at, cx),
                    // Every day is stored as none, as the engine reads it.
                    weekdays: if editor.weekdays.len() == 7 {
                        Vec::new()
                    } else {
                        editor.weekdays.clone()
                    },
                }
            }
            Kind::Interval => AutomationSchedule::Interval {
                minutes: self
                    .text(&self.inputs.minutes, cx)
                    .parse()
                    .map_err(|_| "An interval is a number of minutes".to_owned())?,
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
        };
        let precheck = self.text(&self.inputs.precheck, cx);
        Ok(AutomationDraft {
            name: self.text(&self.inputs.name, cx),
            prompt: self.inputs.prompt.read(cx).text().to_owned(),
            enabled: editor.enabled,
            schedule,
            space_id: editor.space_id.clone(),
            worktree: editor.worktree && editor.space_id.is_some(),
            harness: editor.harness,
            model: editor.model.clone(),
            access: Default::default(),
            precheck: (!precheck.is_empty()).then_some(precheck),
            grace_minutes: None,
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

    // ---- rendering ----

    fn render_device_switcher(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        use crate::icons::{self, icon};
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

    fn button(
        theme: &Theme,
        id: impl Into<SharedString>,
        tone: widgets::ActionTone,
        label: &'static str,
    ) -> gpui::Stateful<gpui::Div> {
        widgets::text_action(theme, tone, label)
            .id(gpui::ElementId::Name(id.into()))
            .tab_index(0)
            .role(gpui::Role::Button)
            .focus_visible(|s| s.border_2().border_color(theme.accent).opacity(1.0))
    }

    fn chip(
        theme: &Theme,
        id: String,
        label: impl Into<SharedString>,
        selected: bool,
        cx: &mut Context<Self>,
        pick: impl Fn(&mut Editor) + 'static,
    ) -> AnyElement {
        let label: SharedString = label.into();
        widgets::text_action(
            theme,
            if selected {
                widgets::ActionTone::Filled
            } else {
                widgets::ActionTone::Quiet
            },
            label,
        )
        .id(SharedString::from(id))
        .min_h(px(28.0))
        .when(selected, |el| el.font_weight(gpui::FontWeight::MEDIUM))
        .tab_index(0)
        .role(gpui::Role::RadioButton)
        .aria_toggled(if selected {
            gpui::Toggled::True
        } else {
            gpui::Toggled::False
        })
        .focus_visible(|s| s.border_2().border_color(theme.accent))
        .on_click(cx.listener(move |page, _, _, cx| {
            if let Some(editor) = page.editor.as_mut() {
                pick(editor);
                editor.error = None;
            }
            cx.notify();
        }))
        .into_any_element()
    }

    fn label(theme: &Theme, label: &str) -> gpui::Div {
        div()
            .text_size(crate::typography::ui_rems(12.0))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(theme.text_muted)
            .child(SharedString::from(label.to_owned()))
    }

    fn hint(theme: &Theme, hint: impl Into<SharedString>) -> gpui::Div {
        div()
            .text_size(crate::typography::ui_rems(11.5))
            .text_color(theme.text_muted.opacity(0.75))
            .child(hint.into())
    }

    fn field(
        &self,
        theme: &Theme,
        label: &str,
        input: &Entity<ComposerInput>,
        mono: bool,
        hint: Option<&str>,
    ) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(Self::label(theme, label))
            .child(
                popover::dialog_field(input.clone().into_any_element())
                    .text_size(crate::typography::ui_rems(13.0))
                    .when(mono, |el| el.font_family(theme.font_mono.clone())),
            )
            .when_some(hint, |el, hint| {
                el.child(Self::hint(theme, hint.to_owned()))
            })
            .into_any_element()
    }

    fn chips(theme: &Theme, label: &str, chips: Vec<AnyElement>) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(Self::label(theme, label))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(6.0))
                    .children(chips),
            )
            .into_any_element()
    }

    fn render_editor(&self, editor: &Editor, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let mut fields: Vec<AnyElement> = vec![
            self.field(theme, "Name", &self.inputs.name, false, None),
            self.field(
                theme,
                "Prompt",
                &self.inputs.prompt,
                false,
                Some("Sent as the first message of a new chat each run."),
            ),
        ];

        let kinds = KINDS
            .iter()
            .map(|(kind, label)| {
                let kind = *kind;
                Self::chip(
                    theme,
                    format!("automation-kind-{label}"),
                    *label,
                    editor.kind == kind,
                    cx,
                    move |e| e.kind = kind,
                )
            })
            .collect();
        fields.push(Self::chips(theme, "When", kinds));
        match editor.kind {
            Kind::Daily => {
                let days = (0..7u8)
                    .map(|d| {
                        Self::chip(
                            theme,
                            format!("automation-day-{d}"),
                            WEEKDAYS[d as usize],
                            editor.weekdays.contains(&d),
                            cx,
                            move |e| match e.weekdays.iter().position(|x| *x == d) {
                                Some(ix) => {
                                    e.weekdays.remove(ix);
                                }
                                None => {
                                    e.weekdays.push(d);
                                    e.weekdays.sort_unstable();
                                }
                            },
                        )
                    })
                    .collect();
                fields.push(Self::chips(theme, "Days", days));
                fields.push(self.field(
                    theme,
                    "At",
                    &self.inputs.at,
                    true,
                    Some("HH:MM, this device's local time."),
                ));
            }
            Kind::Interval => fields.push(self.field(
                theme,
                "Every (minutes)",
                &self.inputs.minutes,
                true,
                Some("Counted from the last run."),
            )),
            Kind::Cron => fields.push(self.field(
                theme,
                "Cron",
                &self.inputs.cron,
                true,
                Some("minute hour day month weekday, in this device's local time."),
            )),
            Kind::Once => fields.push(self.field(
                theme,
                "At",
                &self.inputs.once,
                true,
                Some("YYYY-MM-DD HH:MM. It turns itself off after it runs."),
            )),
        }

        let state = self.state.read(cx);
        let spaces: Vec<(String, String)> = self
            .device_spaces(state)
            .into_iter()
            .map(|s| (s.id.clone(), s.display_name().to_owned()))
            .collect();
        let mut projects = vec![Self::chip(
            theme,
            "automation-space-none".into(),
            "No project",
            editor.space_id.is_none(),
            cx,
            |e| {
                e.space_id = None;
            },
        )];
        for (id, name) in spaces {
            let selected = editor.space_id.as_deref() == Some(id.as_str());
            let pick = id.clone();
            projects.push(Self::chip(
                theme,
                format!("automation-space-{id}"),
                name,
                selected,
                cx,
                move |e| e.space_id = Some(pick.clone()),
            ));
        }
        fields.push(Self::chips(theme, "Project", projects));
        if editor.space_id.is_some() {
            let on = editor.worktree;
            fields.push(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(Self::label(theme, "New worktree each run"))
                            .child(Self::hint(
                                theme,
                                "Branched from the project's HEAD, so runs never share a checkout.",
                            )),
                    )
                    .child(
                        widgets::toggle_switch(theme, on, "automation-worktree")
                            .id("automation-worktree-toggle")
                            .role(gpui::Role::Switch)
                            .aria_label("New worktree each run")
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
                                    e.worktree = !e.worktree;
                                }
                                cx.notify();
                            })),
                    )
                    .into_any_element(),
            );
        }

        let providers = self
            .harnesses
            .iter()
            .map(|h| {
                let id = h.id;
                Self::chip(
                    theme,
                    format!("automation-harness-{id:?}"),
                    h.name.clone(),
                    editor.harness == id,
                    cx,
                    move |e| {
                        if e.harness != id {
                            e.harness = id;
                            e.model = None;
                        }
                    },
                )
            })
            .collect::<Vec<_>>();
        if !providers.is_empty() {
            fields.push(Self::chips(theme, "Provider", providers));
        }
        fields.push(self.render_model_select(editor, theme, cx));
        fields.push(self.field(
            theme,
            "Precheck (optional)",
            &self.inputs.precheck,
            true,
            Some("Runs in the project's folder first: exit 0 runs the automation, anything else skips it. Run now skips it."),
        ));

        let problem = self.draft(editor, cx).err();
        let error = editor.error.clone();
        let busy = editor.busy;
        let editing = editor.id.clone();
        div()
            .mt(px(24.0))
            .p(px(16.0))
            .rounded(px(12.0))
            .bg(widgets::block_fill(theme))
            .flex()
            .flex_col()
            .gap(px(16.0))
            .on_key_down(cx.listener(|page, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    page.editor = None;
                    cx.notify();
                    cx.stop_propagation();
                }
            }))
            .child(widgets::row_title(
                theme,
                if editing.is_some() {
                    "Edit automation"
                } else {
                    "New automation"
                },
            ))
            .children(fields)
            .when_some(error.or(problem.clone()).filter(|_| !busy), |el, e| {
                el.child(
                    div()
                        .text_size(crate::typography::ui_rems(12.0))
                        .text_color(theme.danger_muted.opacity(0.9))
                        .child(SharedString::from(e)),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .when_some(editing.clone(), |el, id| {
                        let key = id.clone();
                        el.child(
                            Self::button(
                                theme,
                                "automation-delete",
                                widgets::ActionTone::Quiet,
                                "Delete",
                            )
                            .text_color(theme.danger_muted)
                            .on_click(cx.listener(
                                move |page, _, _, cx| {
                                    page.editor = None;
                                    page.call(
                                        methods::DELETE_AUTOMATION,
                                        serde_json::json!({ "id": id }),
                                        Some(key.clone()),
                                        cx,
                                    );
                                },
                            )),
                        )
                    })
                    .child(div().flex_1())
                    .child(
                        Self::button(
                            theme,
                            "automation-cancel",
                            widgets::ActionTone::Quiet,
                            "Cancel",
                        )
                        .on_click(cx.listener(|page, _, _, cx| {
                            page.editor = None;
                            cx.notify();
                        })),
                    )
                    .child({
                        let enabled = !busy && problem.is_none();
                        Self::button(
                            theme,
                            "automation-save",
                            widgets::ActionTone::Solid,
                            if busy { "Saving…" } else { "Save" },
                        )
                        .when(!enabled, |el| el.opacity(0.5))
                        .when(enabled, |el| {
                            el.on_click(cx.listener(|page, _, _, cx| page.save(cx)))
                        })
                    }),
            )
            .into_any_element()
    }

    fn render_row(
        &self,
        a: &Automation,
        runs: &[&AutomationRun],
        first: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = self.state.read(cx);
        let project = a.draft.space_id.as_deref().map(|id| {
            state
                .spaces
                .iter()
                .find(|s| s.id == id)
                .map_or("Missing project", |s| s.display_name())
                .to_owned()
        });
        let mut meta: Vec<AnyElement> = vec![
            div()
                .child(SharedString::from(describe(&a.draft.schedule)))
                .into_any_element(),
        ];
        meta.push(
            div()
                .child(SharedString::from(
                    project.unwrap_or_else(|| "No project".into()),
                ))
                .into_any_element(),
        );
        meta.push(
            div()
                .child(SharedString::from(match &a.draft.model {
                    Some(model) => format!(
                        "{} · {}",
                        self.harness_name(a.draft.harness),
                        self.model_label(a.draft.harness, model)
                    ),
                    None => self.harness_name(a.draft.harness),
                }))
                .into_any_element(),
        );
        match (a.draft.enabled, a.next_run) {
            (true, Some(next)) => meta.push(
                div()
                    .child(SharedString::from(format!("Next {}", when(next))))
                    .into_any_element(),
            ),
            (false, _) => meta.push(div().child("Off").into_any_element()),
            _ => {}
        }
        if let Some(last) = runs.first() {
            meta.push(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .child(status_dot(theme, last.status))
                    .child(SharedString::from(format!(
                        "{} {}",
                        status_label(last.status),
                        when(last.at)
                    )))
                    .into_any_element(),
            );
        }
        let id = a.id.clone();
        let busy = self.pending.contains(&a.id);
        let expanded = self.expanded.as_deref() == Some(a.id.as_str());
        let on = a.draft.enabled;
        let toggle_id = id.clone();
        let run_id = id.clone();
        let edit_id = id.clone();
        let expand_id = id.clone();
        let header = widgets::card_row(theme, first)
            .flex_nowrap()
            .child(
                div()
                    .id(SharedString::from(format!("automation-open-{id}")))
                    .flex_1()
                    .min_w_0()
                    .cursor_pointer()
                    .tab_index(0)
                    .role(gpui::Role::Button)
                    .aria_label(SharedString::from(format!("{} runs", a.draft.name)))
                    .on_click(cx.listener(move |page, _, _, cx| {
                        page.expanded = if page.expanded.as_deref() == Some(expand_id.as_str()) {
                            None
                        } else {
                            Some(expand_id.clone())
                        };
                        cx.notify();
                    }))
                    .child(widgets::row_title(theme, a.draft.name.clone()))
                    .child(widgets::meta_line(theme, meta)),
            )
            .child(
                Self::button(
                    theme,
                    format!("automation-run-{id}"),
                    widgets::ActionTone::Filled,
                    "Run now",
                )
                .when(busy, |el| el.opacity(0.5))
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
                Self::button(
                    theme,
                    format!("automation-edit-{id}"),
                    widgets::ActionTone::Quiet,
                    "Edit",
                )
                .on_click(
                    cx.listener(move |page, _, _, cx| page.open_editor(Some(edit_id.clone()), cx)),
                ),
            )
            .child(
                widgets::toggle_switch(
                    theme,
                    on,
                    SharedString::from(format!("automation-on-{id}")),
                )
                .id(SharedString::from(format!("automation-toggle-{id}")))
                .role(gpui::Role::Switch)
                .aria_label(SharedString::from(format!("Run {}", a.draft.name)))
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
        let history = expanded.then(|| {
            let rows: Vec<AnyElement> = if runs.is_empty() {
                vec![Self::hint(theme, "No runs yet.").into_any_element()]
            } else {
                runs.iter()
                    .take(RUNS_SHOWN)
                    .map(|r| self.render_run(r, theme, cx))
                    .collect()
            };
            div()
                .mx(px(16.0))
                .pb(px(12.0))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .children(rows)
        });
        div()
            .flex()
            .flex_col()
            .child(header)
            .children(history)
            .into_any_element()
    }

    fn render_run(&self, run: &AutomationRun, theme: &Theme, cx: &Context<Self>) -> AnyElement {
        let chat = run
            .chat_id
            .as_deref()
            .and_then(|id| self.state.read(cx).chats.iter().find(|c| c.id == id))
            .and_then(|c| c.title.clone());
        let trigger = match run.trigger {
            AutomationTrigger::Manual => " · run now",
            AutomationTrigger::Scheduled => "",
        };
        let detail = run
            .error
            .clone()
            .or_else(|| {
                (run.status == AutomationRunStatus::SkippedPrecheck)
                    .then(|| run.precheck_output.clone())
                    .flatten()
            })
            .or(chat);
        div()
            .flex()
            .flex_row()
            .items_start()
            .gap(px(8.0))
            .text_size(crate::typography::ui_rems(12.0))
            .text_color(theme.text_muted)
            .child(div().pt(px(5.0)).child(status_dot(theme, run.status)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(SharedString::from(format!(
                        "{} {}{trigger}",
                        status_label(run.status),
                        when(run.at)
                    )))
                    .when_some(detail.filter(|d| !d.is_empty()), |el, d| {
                        el.child(
                            div()
                                .text_color(theme.text_muted.opacity(0.75))
                                .font_family(theme.font_mono.clone())
                                .line_clamp(3)
                                .child(SharedString::from(d)),
                        )
                    }),
            )
            .into_any_element()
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

/// "Weekdays at 09:30", "Every 15 min", …
fn describe(schedule: &AutomationSchedule) -> String {
    match schedule {
        AutomationSchedule::Daily { at, weekdays } => {
            let days = match weekdays.as_slice() {
                [] => "Every day".to_owned(),
                [1, 2, 3, 4, 5] => "Weekdays".to_owned(),
                [0, 6] => "Weekends".to_owned(),
                days => days
                    .iter()
                    .filter_map(|d| WEEKDAYS.get(*d as usize))
                    .copied()
                    .collect::<Vec<_>>()
                    .join(", "),
            };
            format!("{days} at {at}")
        }
        AutomationSchedule::Interval { minutes } if minutes % 60 == 0 => {
            format!("Every {} h", minutes / 60)
        }
        AutomationSchedule::Interval { minutes } => format!("Every {minutes} min"),
        AutomationSchedule::Cron { line } => line.clone(),
        AutomationSchedule::Once { run_at } => format!("Once, {}", when(*run_at)),
    }
}

/// "today 09:30", "Thu 09:30", "Dec 24 09:30".
fn when(t: DateTime<Utc>) -> String {
    let t = t.with_timezone(&Local);
    let today = Local::now().date_naive();
    let days = (t.date_naive() - today).num_days();
    if days == 0 {
        t.format("today %H:%M").to_string()
    } else if days == -1 {
        t.format("yesterday %H:%M").to_string()
    } else if days.abs() < 7 {
        t.format("%a %H:%M").to_string()
    } else {
        t.format("%b %-d %H:%M").to_string()
    }
}

fn status_label(status: AutomationRunStatus) -> &'static str {
    match status {
        AutomationRunStatus::Started => "Ran",
        AutomationRunStatus::SkippedPrecheck => "Skipped by precheck",
        AutomationRunStatus::SkippedMissed => "Missed",
        AutomationRunStatus::Failed => "Failed",
    }
}

fn status_dot(theme: &Theme, status: AutomationRunStatus) -> gpui::Div {
    let color = match status {
        AutomationRunStatus::Started => theme.success,
        AutomationRunStatus::Failed => theme.danger_muted,
        _ => theme.text_muted.opacity(0.5),
    };
    div().flex_none().size(px(6.0)).rounded_full().bg(color)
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
        .on_click(cx.listener(|page, _, _, cx| page.open_editor(None, cx)));
        let mut column = widgets::page_column()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(widgets::page_header(&theme, "Automations", None))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(new_button)
                            .child(switcher),
                    ),
            )
            .child(widgets::page_subtitle(
                &theme,
                "Prompts this device runs on a schedule, each run a new chat. They run while its \
                 engine does: keep Commutator running after you quit, or use a server.",
            ));
        let editor = self.editor.take();
        if let Some(editor) = editor.as_ref() {
            column = column.child(self.render_editor(editor, &theme, cx));
        }
        match &self.snapshot {
            Loadable::Idle | Loadable::Loading => {
                column = column.child(
                    widgets::section_card(&theme)
                        .h(px(160.0))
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
            Loadable::Ready(snapshot) => {
                let snapshot = snapshot.clone();
                let mut rows: Vec<AnyElement> = Vec::new();
                for (ix, a) in snapshot.automations.iter().enumerate() {
                    let runs: Vec<&AutomationRun> = snapshot
                        .runs
                        .iter()
                        .filter(|r| r.automation_id == a.id)
                        .collect();
                    rows.push(self.render_row(a, &runs, ix == 0, &theme, cx));
                }
                if rows.is_empty() && editor.is_none() {
                    column = column.child(
                        widgets::section_card(&theme)
                            .p(px(16.0))
                            .child(Self::hint(&theme, "No automations on this device yet.")),
                    );
                } else if !rows.is_empty() {
                    column = column.child(widgets::section_card(&theme).children(rows));
                }
            }
        }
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
    }
}
