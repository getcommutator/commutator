//! Phone Home Screen widgets an agent makes (`set_phone_widget`, Labs):
//! a title and a fixed vocabulary of elements that the phones' native
//! widgets draw (WidgetKit on iOS, Glance on Android). A widget never runs
//! code, so a new element type needs a renderer on both phones first; the
//! phones skip types they don't know.
//!
//! Interactive elements (step 2): a checkable list and a counter change on
//! the phone at once and reach the engine later as absolute values
//! ([`PhoneWidgetEdits`]), each applied only while its element still has the
//! label (or item text) it was tapped on. A button's action is resolved by
//! the engine from the widget it keeps ([`PhoneWidgetTap`]), so a phone names
//! only which button: a prompt goes to the chat that set the widget.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

pub const PHONE_WIDGET_MAX_TITLE_CHARS: usize = 60;
pub const PHONE_WIDGET_MAX_TEXT_CHARS: usize = 200;
pub const PHONE_WIDGET_MAX_ELEMENTS: usize = 12;
pub const PHONE_WIDGET_MAX_LIST_ITEMS: usize = 8;
pub const PHONE_WIDGET_MAX_ROW_ITEMS: usize = 4;
pub const PHONE_WIDGET_MAX_LABEL_CHARS: usize = 40;
pub const PHONE_WIDGET_MAX_PROMPT_CHARS: usize = 2000;
pub const PHONE_WIDGET_MAX_URL_CHARS: usize = 2000;
/// A counter's bound: phones keep it in a 64-bit integer, JSON in a double.
pub const PHONE_WIDGET_MAX_COUNTER: i64 = 1_000_000_000_000_000;
/// Per device: enough for any Home Screen, and a looping agent stops here.
pub const PHONE_WIDGET_MAX_PER_DEVICE: usize = 50;

/// A saved widget, as phones get it (`WatchPhoneWidgets`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PhoneWidget {
    pub id: String,
    pub title: String,
    pub elements: Vec<PhoneWidgetElement>,
    /// The chat that last set it: tapping the widget opens it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<String>,
    /// The device whose engine keeps it.
    pub device_id: String,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PhoneWidgetTextStyle {
    Title,
    Body,
    Caption,
    /// A large number or short value.
    Metric,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PhoneWidgetTone {
    Primary,
    Secondary,
    Accent,
    Success,
    Warning,
    Danger,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PhoneWidgetListItem {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Draws a checkbox, checked or not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase", deny_unknown_fields)]
pub enum PhoneWidgetElement {
    Text {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        style: Option<PhoneWidgetTextStyle>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tone: Option<PhoneWidgetTone>,
    },
    Gauge {
        label: String,
        /// Fill, 0 to 1.
        value: f64,
        /// Shown instead of a percent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value_text: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tone: Option<PhoneWidgetTone>,
    },
    List {
        items: Vec<PhoneWidgetListItem>,
        /// Items with `done` check on and off on the phone.
        #[serde(default, skip_serializing_if = "is_false")]
        toggleable: bool,
    },
    /// Side by side, equal widths: text, gauges and buttons.
    Row {
        items: Vec<PhoneWidgetElement>,
    },
    Button {
        label: String,
        action: PhoneWidgetAction,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tone: Option<PhoneWidgetTone>,
    },
    /// A number the person steps with − and +.
    Counter {
        label: String,
        value: i64,
        /// Per tap; 1 when unset.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        step: Option<i64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tone: Option<PhoneWidgetTone>,
    },
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// What a button does.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase", deny_unknown_fields)]
pub enum PhoneWidgetAction {
    /// Opens an https link.
    Url { url: String },
    /// Sends `text` to the chat that set the widget.
    Prompt { text: String },
    /// Runs one of the engine's scheduled tasks (Automations) now.
    RunTask { task_id: String },
}

impl PhoneWidget {
    /// The button at `element` (or item `item` of the row there), if its
    /// label is still `label`.
    pub fn button(&self, element: usize, item: Option<usize>, label: &str) -> Option<&PhoneWidgetAction> {
        let at = self.elements.get(element)?;
        let at = match (at, item) {
            (PhoneWidgetElement::Row { items }, Some(i)) => items.get(i)?,
            (_, None) => at,
            _ => return None,
        };
        match at {
            PhoneWidgetElement::Button { label: l, action, .. } if l == label => Some(action),
            _ => None,
        }
    }

    /// Bakes in the phone's checks and counts whose element still has the
    /// label or item text they were made on; how many applied.
    pub fn apply_edits(&mut self, edits: &PhoneWidgetEdits) -> usize {
        let mut applied = 0;
        for edit in &edits.items {
            if let Some(PhoneWidgetElement::List { items, toggleable: true }) = self.elements.get_mut(edit.element)
                && let Some(item) = items.get_mut(edit.item)
                && item.text == edit.text
            {
                item.done = Some(edit.done);
                applied += 1;
            }
        }
        for edit in &edits.counters {
            if let Some(PhoneWidgetElement::Counter { label, value, .. }) = self.elements.get_mut(edit.element)
                && *label == edit.label
            {
                *value = edit.value.clamp(-PHONE_WIDGET_MAX_COUNTER, PHONE_WIDGET_MAX_COUNTER);
                applied += 1;
            }
        }
        applied
    }
}

/// `ApplyPhoneWidgetEdits`: a phone's taps on one widget, as absolute values.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PhoneWidgetEdits {
    pub id: String,
    #[serde(default)]
    pub items: Vec<PhoneWidgetItemEdit>,
    #[serde(default)]
    pub counters: Vec<PhoneWidgetCounterEdit>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PhoneWidgetItemEdit {
    /// Index of a top-level toggleable list.
    pub element: usize,
    pub item: usize,
    /// The item's text when tapped.
    pub text: String,
    pub done: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PhoneWidgetCounterEdit {
    /// Index of a top-level counter.
    pub element: usize,
    /// The counter's label when tapped.
    pub label: String,
    pub value: i64,
}

/// `TapPhoneWidget`: a button tapped on the phone (prompt and task buttons;
/// links open on the phone).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PhoneWidgetTap {
    pub id: String,
    pub element: usize,
    /// In a row: the button's place in it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<usize>,
    /// The button's label when tapped.
    pub label: String,
}

/// What an agent may save: the reason it may not, for the agent to fix.
pub fn check_phone_widget(title: &str, elements: &[PhoneWidgetElement]) -> Result<(), String> {
    fn text(what: &str, value: &str, max: usize) -> Result<(), String> {
        let chars = value.trim().chars().count();
        if chars == 0 {
            return Err(format!("{what} is empty"));
        }
        if chars > max {
            return Err(format!("{what} is longer than {max} characters"));
        }
        Ok(())
    }
    fn element(at: &str, this: &PhoneWidgetElement, in_row: bool) -> Result<(), String> {
        match this {
            PhoneWidgetElement::Text { text: value, .. } => {
                text(&format!("{at}.text"), value, PHONE_WIDGET_MAX_TEXT_CHARS)
            }
            PhoneWidgetElement::Gauge { label, value, value_text, .. } => {
                text(&format!("{at}.label"), label, PHONE_WIDGET_MAX_TEXT_CHARS)?;
                if !(0.0..=1.0).contains(value) {
                    return Err(format!("{at}.value must be from 0 to 1"));
                }
                match value_text {
                    Some(value) => text(&format!("{at}.valueText"), value, PHONE_WIDGET_MAX_TEXT_CHARS),
                    None => Ok(()),
                }
            }
            PhoneWidgetElement::List { .. } | PhoneWidgetElement::Row { .. } | PhoneWidgetElement::Counter { .. }
                if in_row =>
            {
                Err(format!("{at}: a row holds only text, gauges and buttons"))
            }
            PhoneWidgetElement::Button { label, action, .. } => {
                text(&format!("{at}.label"), label, PHONE_WIDGET_MAX_LABEL_CHARS)?;
                match action {
                    PhoneWidgetAction::Url { url } => {
                        if !url.starts_with("https://") || url.len() <= "https://".len() || url.chars().any(char::is_whitespace) {
                            return Err(format!("{at}.action.url: an https:// link"));
                        }
                        if url.len() > PHONE_WIDGET_MAX_URL_CHARS {
                            return Err(format!("{at}.action.url is longer than {PHONE_WIDGET_MAX_URL_CHARS} characters"));
                        }
                        Ok(())
                    }
                    PhoneWidgetAction::Prompt { text: prompt } => {
                        text(&format!("{at}.action.text"), prompt, PHONE_WIDGET_MAX_PROMPT_CHARS)
                    }
                    PhoneWidgetAction::RunTask { task_id } => text(&format!("{at}.action.taskId"), task_id, 200),
                }
            }
            PhoneWidgetElement::Counter { label, value, step, .. } => {
                text(&format!("{at}.label"), label, PHONE_WIDGET_MAX_LABEL_CHARS)?;
                if value.abs() > PHONE_WIDGET_MAX_COUNTER {
                    return Err(format!("{at}.value is beyond ±{PHONE_WIDGET_MAX_COUNTER}"));
                }
                match step {
                    Some(step) if *step == 0 || step.abs() > PHONE_WIDGET_MAX_COUNTER => {
                        Err(format!("{at}.step: not 0, within ±{PHONE_WIDGET_MAX_COUNTER}"))
                    }
                    _ => Ok(()),
                }
            }
            PhoneWidgetElement::List { items, .. } => {
                if items.is_empty() || items.len() > PHONE_WIDGET_MAX_LIST_ITEMS {
                    return Err(format!("{at}.items: 1 to {PHONE_WIDGET_MAX_LIST_ITEMS} items"));
                }
                items.iter().enumerate().try_for_each(|(i, item)| {
                    text(&format!("{at}.items[{i}].text"), &item.text, PHONE_WIDGET_MAX_TEXT_CHARS)?;
                    match &item.detail {
                        Some(detail) => text(&format!("{at}.items[{i}].detail"), detail, PHONE_WIDGET_MAX_TEXT_CHARS),
                        None => Ok(()),
                    }
                })
            }
            PhoneWidgetElement::Row { items } => {
                if items.is_empty() || items.len() > PHONE_WIDGET_MAX_ROW_ITEMS {
                    return Err(format!("{at}.items: 1 to {PHONE_WIDGET_MAX_ROW_ITEMS} items"));
                }
                items
                    .iter()
                    .enumerate()
                    .try_for_each(|(i, item)| element(&format!("{at}.items[{i}]"), item, true))
            }
        }
    }
    text("title", title, PHONE_WIDGET_MAX_TITLE_CHARS)?;
    if elements.is_empty() || elements.len() > PHONE_WIDGET_MAX_ELEMENTS {
        return Err(format!("elements: 1 to {PHONE_WIDGET_MAX_ELEMENTS}"));
    }
    elements
        .iter()
        .enumerate()
        .try_for_each(|(i, e)| element(&format!("elements[{i}]"), e, false))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn elements(value: serde_json::Value) -> Vec<PhoneWidgetElement> {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn checks_what_phones_can_draw() {
        let ok = elements(json!([
            {"type": "text", "text": "PRs", "style": "metric", "tone": "success"},
            {"type": "gauge", "label": "CI", "value": 0.5, "valueText": "3/6"},
            {"type": "list", "items": [{"text": "a", "done": true}]},
            {"type": "row", "items": [{"type": "text", "text": "x"}, {"type": "gauge", "label": "y", "value": 1}]}
        ]));
        assert_eq!(check_phone_widget("Mine", &ok), Ok(()));
        assert!(check_phone_widget(" ", &ok).is_err());
        assert!(check_phone_widget("Mine", &[]).is_err());
        let over = elements(json!([{"type": "gauge", "label": "x", "value": 1.5}]));
        assert!(check_phone_widget("Mine", &over).unwrap_err().contains("0 to 1"));
        let nested = elements(json!([{"type": "row", "items": [{"type": "list", "items": [{"text": "a"}]}]}]));
        assert!(check_phone_widget("Mine", &nested).unwrap_err().contains("only text, gauges and buttons"));
        let buttons = elements(json!([
            {"type": "button", "label": "Docs", "action": {"type": "url", "url": "https://example.com"}},
            {"type": "row", "items": [{"type": "button", "label": "Go", "action": {"type": "prompt", "text": "Ship it"}}]},
            {"type": "button", "label": "Run", "action": {"type": "runTask", "taskId": "t1"}},
            {"type": "counter", "label": "Cups", "value": 2, "step": 1},
            {"type": "list", "toggleable": true, "items": [{"text": "a", "done": false}]}
        ]));
        assert_eq!(check_phone_widget("Mine", &buttons), Ok(()));
        for url in ["http://example.com", "javascript:alert(1)", "commutator://chat/x", "https://"] {
            let link = elements(json!([{"type": "button", "label": "L", "action": {"type": "url", "url": url}}]));
            assert!(check_phone_widget("Mine", &link).unwrap_err().contains("https"), "{url}");
        }
        let counter_in_row = elements(json!([{"type": "row", "items": [{"type": "counter", "label": "c", "value": 0}]}]));
        assert!(check_phone_widget("Mine", &counter_in_row).is_err());
        let zero_step = elements(json!([{"type": "counter", "label": "c", "value": 0, "step": 0}]));
        assert!(check_phone_widget("Mine", &zero_step).is_err());
        // A typo is the agent's to fix, not silently dropped.
        assert!(serde_json::from_value::<Vec<PhoneWidgetElement>>(json!([{"type": "text", "txt": "a"}])).is_err());
    }

    fn widget(value: serde_json::Value) -> PhoneWidget {
        PhoneWidget {
            id: "w".into(),
            title: "W".into(),
            elements: elements(value),
            chat_id: Some("c".into()),
            device_id: "d".into(),
            updated_at: Utc::now(),
        }
    }

    #[test]
    fn edits_apply_only_to_the_element_they_were_made_on() {
        let mut w = widget(json!([
            {"type": "list", "toggleable": true, "items": [{"text": "a", "done": false}, {"text": "b"}]},
            {"type": "counter", "label": "Cups", "value": 2},
            {"type": "list", "items": [{"text": "a", "done": false}]}
        ]));
        let edits = PhoneWidgetEdits {
            id: "w".into(),
            items: vec![
                PhoneWidgetItemEdit { element: 0, item: 0, text: "a".into(), done: true },
                // Renamed by the agent since the tap.
                PhoneWidgetItemEdit { element: 0, item: 1, text: "old".into(), done: true },
                // Not toggleable.
                PhoneWidgetItemEdit { element: 2, item: 0, text: "a".into(), done: true },
                PhoneWidgetItemEdit { element: 9, item: 0, text: "a".into(), done: true },
            ],
            counters: vec![
                PhoneWidgetCounterEdit { element: 1, label: "Cups".into(), value: 5 },
                PhoneWidgetCounterEdit { element: 0, label: "Cups".into(), value: 7 },
            ],
        };
        assert_eq!(w.apply_edits(&edits), 2);
        let after = serde_json::to_value(&w.elements).unwrap();
        assert_eq!(after[0]["items"][0]["done"], json!(true));
        assert!(after[0]["items"][1].get("done").is_none());
        assert_eq!(after[1]["value"], json!(5));
        assert_eq!(after[2]["items"][0]["done"], json!(false));
    }

    #[test]
    fn a_tap_finds_its_button_by_place_and_label() {
        let w = widget(json!([
            {"type": "button", "label": "Go", "action": {"type": "prompt", "text": "Ship it"}},
            {"type": "row", "items": [{"type": "text", "text": "x"}, {"type": "button", "label": "Run", "action": {"type": "runTask", "taskId": "t1"}}]}
        ]));
        assert_eq!(w.button(0, None, "Go"), Some(&PhoneWidgetAction::Prompt { text: "Ship it".into() }));
        assert_eq!(w.button(1, Some(1), "Run"), Some(&PhoneWidgetAction::RunTask { task_id: "t1".into() }));
        assert_eq!(w.button(0, None, "Stop"), None);
        assert_eq!(w.button(1, Some(0), "x"), None);
        assert_eq!(w.button(1, None, "Run"), None);
        assert_eq!(w.button(5, None, "Go"), None);
    }
}
