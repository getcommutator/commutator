//! Phone Home Screen widgets an agent makes (`set_phone_widget`, Labs):
//! a title and a fixed vocabulary of elements that the phones' native
//! widgets draw (WidgetKit on iOS, Glance on Android). A widget never runs
//! code, so a new element type needs a renderer on both phones first; the
//! phones skip types they don't know.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

pub const PHONE_WIDGET_MAX_TITLE_CHARS: usize = 60;
pub const PHONE_WIDGET_MAX_TEXT_CHARS: usize = 200;
pub const PHONE_WIDGET_MAX_ELEMENTS: usize = 12;
pub const PHONE_WIDGET_MAX_LIST_ITEMS: usize = 8;
pub const PHONE_WIDGET_MAX_ROW_ITEMS: usize = 4;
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
    },
    /// Side by side, equal widths: text and gauges only.
    Row {
        items: Vec<PhoneWidgetElement>,
    },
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
            PhoneWidgetElement::List { .. } | PhoneWidgetElement::Row { .. } if in_row => {
                Err(format!("{at}: a row holds only text and gauges"))
            }
            PhoneWidgetElement::List { items } => {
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
        assert!(check_phone_widget("Mine", &nested).unwrap_err().contains("only text and gauges"));
        // A typo is the agent's to fix, not silently dropped.
        assert!(serde_json::from_value::<Vec<PhoneWidgetElement>>(json!([{"type": "text", "txt": "a"}])).is_err());
    }
}
